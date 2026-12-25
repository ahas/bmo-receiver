//! The tool host's port tried against a stand-in on a Unix socket (`docs/boundary-api.md`, 「The tool host」): the
//! catalogue's changes read off its event stream with the issuer token, a cursor the host holds no event after
//! answered `410 gone`, the tool sessions read page by page, and the listening tool heard through a session that
//! names the slot its call is of.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use futures_util::StreamExt;
use receiver_ports::hearing::{Heard, Hearing, HttpHearing};
use receiver_ports::tool_host::{HttpToolHost, ToolHost};
use serde_json::{Value, json};

const ISSUER: &str = "issuer-token-a";

fn issued(headers: &HeaderMap) -> bool {
  headers.get("authorization").and_then(|value| value.to_str().ok()) == Some(&format!("Bearer {ISSUER}"))
}

async fn events(
  headers: HeaderMap,
  Query(query): Query<Vec<(String, String)>>,
) -> axum::response::Response {
  if !issued(&headers) {
    return (
      StatusCode::FORBIDDEN,
      axum::Json(json!({ "code": "forbidden", "error": "Not the issuer." })),
    )
      .into_response();
  }

  if query.iter().any(|(name, value)| name == "after" && value == "5") {
    return (
      StatusCode::GONE,
      axum::Json(json!({ "code": "gone", "error": "No event after 5 is held." })),
    )
      .into_response();
  }

  let event = json!({
    "id": 5, "kind": "tool.placed", "at": 1,
    "data": { "tool": "sample", "namespaces": ["bmo"], "replaced": true,
              "entries": [{ "tool": "bmo/sample", "reachedBy": "call", "summary": "Samples a thing." }] },
  });

  (
    [("content-type", "text/event-stream")],
    format!(": ping\n\nid: 5\nevent: tool.placed\ndata: {event}\n\n"),
  )
    .into_response()
}

async fn sessions(
  headers: HeaderMap,
  Query(query): Query<Vec<(String, String)>>,
) -> axum::response::Response {
  if !issued(&headers) {
    return StatusCode::FORBIDDEN.into_response();
  }

  let page = if query.iter().any(|(name, value)| name == "after" && value == "1") {
    json!({ "items": [{ "holderName": "agent-b", "namespaces": ["web"], "createdAt": 2, "labels": {} }], "more": false })
  } else {
    json!({ "items": [{ "holderName": "agent-a", "namespaces": ["bmo", "web"], "createdAt": 1, "labels": {} }], "more": true })
  };

  axum::Json(page).into_response()
}

#[tokio::test]
async fn the_catalogues_changes_and_the_sessions_are_read_on_the_socket_with_the_issuer_token() {
  let dir = tempfile::tempdir().unwrap();
  let socket = dir.path().join("host.sock");
  let token = dir.path().join("issuer-token");

  std::fs::write(&token, format!("{ISSUER}\n")).unwrap();

  let listener = tokio::net::UnixListener::bind(&socket).unwrap();
  let app = axum::Router::new().route("/events", get(events)).route("/tool-sessions", get(sessions));

  tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

  let host = HttpToolHost::new(socket, token, None, Duration::from_secs(5));
  let read: Vec<_> = host.events(None).await.unwrap().collect().await;

  assert_eq!(read.len(), 1, "{read:?}");

  let event = read[0].as_ref().unwrap();

  assert_eq!(
    (event.id, event.kind.as_str(), event.data.tool.as_str(), event.data.replaced),
    (5, "tool.placed", "sample", true)
  );
  assert_eq!(event.data.entries[0].reached_by, "call");

  let gone = host.events(Some(5)).await.err().unwrap();

  assert_eq!(gone.status(), Some(410));
  assert_eq!(gone.code(), Some("gone"));

  let standing = host.sessions().await.unwrap();

  assert_eq!(
    standing.iter().map(|session| session.holder_name.as_str()).collect::<Vec<_>>(),
    ["agent-a", "agent-b"]
  );
}

// A host that takes the bearers named alone, every bearer a call carried kept in order.
async fn taking(socket: &std::path::Path, bearers: &'static [&'static str]) -> Arc<Mutex<Vec<String>>> {
  let carried: Arc<Mutex<Vec<String>>> = Arc::default();
  let heard = carried.clone();
  let answered = move |headers: HeaderMap| {
    let heard = heard.clone();

    async move {
      let bearer = headers.get("authorization").and_then(|value| value.to_str().ok()).unwrap_or_default();
      let bearer = bearer.strip_prefix("Bearer ").unwrap_or_default().to_owned();
      let status = if bearers.contains(&bearer.as_str()) { StatusCode::OK } else { StatusCode::FORBIDDEN };

      heard.lock().unwrap().push(bearer);

      (status, axum::Json(json!({ "items": [], "more": false })))
    }
  };
  let listener = tokio::net::UnixListener::bind(socket).unwrap();
  let app = axum::Router::new().route("/tool-sessions", get(answered));

  tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

  carried
}

#[tokio::test]
async fn the_host_is_called_under_the_receivers_key_and_once_more_under_the_issuer_token_where_refused() {
  for (bearers, expected) in [
    (&["receivers-key"] as &[&str], vec!["receivers-key"]),
    (&[ISSUER], vec!["receivers-key", ISSUER]),
  ] {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("host.sock");
    let token = dir.path().join("issuer-token");

    std::fs::write(&token, ISSUER).unwrap();

    let carried = taking(&socket, bearers).await;
    let key = Some("receivers-key".to_owned());

    HttpToolHost::new(socket, token, key, Duration::from_secs(5)).sessions().await.unwrap();

    assert_eq!(*carried.lock().unwrap(), expected);
  }
}

fn session_issued(headers: &HeaderMap) -> bool {
  headers.get("authorization").and_then(|value| value.to_str().ok()) == Some("Bearer session-a")
}

/// The record the host was handed for a session.
#[derive(Clone, Default)]
struct Issued(Arc<Mutex<Value>>);

impl Issued {
  fn record(&self) -> Value {
    self.0.lock().unwrap().clone()
  }
}

async fn issue_session(
  State(held): State<Issued>,
  headers: HeaderMap,
  body: axum::Json<Value>,
) -> axum::response::Response {
  if !issued(&headers) {
    return StatusCode::FORBIDDEN.into_response();
  }

  let mut body = body.0.clone();
  body["askedWith"] = json!(headers.get("authorization").and_then(|value| value.to_str().ok()));
  *held.0.lock().unwrap() = body;

  axum::Json(json!({ "token": "session-a", "expiresAt": null, "createdAt": 1 })).into_response()
}

async fn transcribe_call(headers: HeaderMap, body: axum::Json<Value>) -> axum::response::Response {
  if !session_issued(&headers) {
    return StatusCode::FORBIDDEN.into_response();
  }

  assert_eq!(body.0, json!({ "slot": "receiver/hearing", "input": { "path": "/tmp/voice.oga" } }));

  axum::Json(json!({
    "namespace": "unit-a",
    "name": "hear",
    "result": {
      "isError": false,
      "content": [{ "type": "text", "text": "{\"transcript\":\"hello\",\"language\":\"ko\",\"duration\":2.5}" }],
      "structuredContent": { "transcript": "hello", "language": "ko", "device": "cpu", "duration": 2.5 }
    },
    "spentMs": 2
  }))
  .into_response()
}

async fn unfilled_call() -> axum::response::Response {
  (
    StatusCode::NOT_FOUND,
    axum::Json(json!({ "code": "unfilled", "error": "No placed tool fills receiver/hearing." })),
  )
    .into_response()
}

// The host of the listening tool: it issues a session under whatever record it is handed and answers calls by `calls`.
async fn hearing_host(
  socket: &std::path::Path,
  calls: axum::routing::MethodRouter<Issued>,
) -> (Arc<Issued>, tokio::task::JoinHandle<()>) {
  let listener = tokio::net::UnixListener::bind(socket).unwrap();
  let issued = Arc::new(Issued::default());
  let app = axum::Router::new()
    .route("/tool-sessions", post(issue_session))
    .route("/tool-calls", calls)
    .with_state((*issued).clone());

  (issued, tokio::spawn(async move { axum::serve(listener, app).await.unwrap() }))
}

#[tokio::test]
async fn a_recording_is_heard_through_a_tool_session_the_receiver_issues_itself() {
  let dir = tempfile::tempdir().unwrap();
  let socket = dir.path().join("host.sock");
  let token = dir.path().join("issuer-token");

  std::fs::write(&token, ISSUER).unwrap();

  let (issued, _served) = hearing_host(&socket, post(transcribe_call)).await;

  let hearing = HttpHearing::new(socket, token, dir.path().to_path_buf(), Some("refused-key".to_owned()));
  let heard = hearing.transcribe(std::path::Path::new("/tmp/voice.oga")).await.unwrap();

  assert_eq!(
    heard,
    Heard {
      transcript: "hello".to_owned(),
      language: "ko".to_owned(),
      seconds: Some(2.5),
    }
  );

  let record = issued.record();

  assert_eq!(
    record["askedWith"],
    format!("Bearer {ISSUER}"),
    "a host that refuses the key is asked once more with the issuer token"
  );
  assert_eq!(
    record["slots"],
    json!(["receiver/hearing"]),
    "the session names the slot its call names"
  );
  assert!(record.get("namespaces").is_none(), "{record}");
  assert_eq!(
    record["capabilities"]
      .as_array()
      .unwrap()
      .iter()
      .filter_map(Value::as_str)
      .collect::<Vec<_>>(),
    ["room.tools"],
    "and it holds the capability the listening tool asks for"
  );
}

#[tokio::test]
async fn a_recording_nothing_fills_the_slot_for_is_answered_not_found() {
  let dir = tempfile::tempdir().unwrap();
  let socket = dir.path().join("host.sock");
  let token = dir.path().join("issuer-token");

  std::fs::write(&token, ISSUER).unwrap();

  let (_issued, _served) = hearing_host(&socket, post(unfilled_call)).await;
  let hearing = HttpHearing::new(socket, token, dir.path().to_path_buf(), None);
  let why = hearing.transcribe(std::path::Path::new("/tmp/voice.oga")).await.unwrap_err();

  assert_eq!((why.status(), why.code()), (Some(404), Some("unfilled")));
}

#[tokio::test]
async fn a_stream_that_says_nothing_past_its_bound_ends_as_dropped() {
  let dir = tempfile::tempdir().unwrap();
  let socket = dir.path().join("host.sock");
  let token = dir.path().join("issuer-token");

  std::fs::write(&token, ISSUER).unwrap();

  let listener = tokio::net::UnixListener::bind(&socket).unwrap();
  let app = axum::Router::new().route(
    "/events",
    get(|| async {
      let silent = futures_util::stream::pending::<Result<String, std::io::Error>>();

      ([("content-type", "text/event-stream")], axum::body::Body::from_stream(silent)).into_response()
    }),
  );

  tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

  let host = HttpToolHost::new(socket, token, None, Duration::from_millis(200));
  let read: Vec<_> =
    tokio::time::timeout(Duration::from_secs(5), host.events(None).await.unwrap().collect())
      .await
      .expect("the silent stream ends");

  assert_eq!(read.len(), 1);
  assert!(read[0].is_err(), "{read:?}");
}
