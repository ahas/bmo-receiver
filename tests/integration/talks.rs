//! The console talks the receiver answers (docs/api.md, 「Talks」, `POST /talks`): the topic, the
//! messages said so far and what is said now, handed on with the room and speaker the topic names and answered with
//! what the agent said, one message at a time per talk, and refused with why a message came back with nothing. A taker
//! of the test's own stands in for the conversations.

use std::sync::{Arc, Mutex};

use axum::{
  Router,
  body::{Body, to_bytes},
  extract::Request,
  http::StatusCode,
  response::Response,
};
use serde_json::{Value, json};
use tempfile::tempdir;
use tower::ServiceExt;

use crate::integration::common::Scratch;
use crate::integration::common::units::{ADDRESS, AGENT, SENDER, registration, standing};
use bmo_receiver::accounts;
use bmo_receiver::chat::conversation::{BoxFuture, Talking};
use bmo_receiver::chat::talk::{TalkFailure, TalkRequest, TalkRoom};
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::receiver::Receiver;
use bmo_receiver::routes::routes;

const TOKEN: &str = "the-token";

/// The messages asked, and the answers handed back one at a time.
struct Taker {
  asked: Mutex<Vec<TalkRequest>>,
  answers: Mutex<Vec<Result<Option<String>, TalkFailure>>>,
}

impl Talking for Taker {
  fn talk<'a>(&'a self, request: &'a TalkRequest) -> BoxFuture<'a, Result<Option<String>, TalkFailure>> {
    self.asked.lock().unwrap().push(request.clone());
    let answer = self.answers.lock().unwrap().remove(0);

    Box::pin(async { answer })
  }
}

// A taker that stands still until the test hands it an answer, so a second word can be asked while the first is
// being answered.
struct Waiting {
  asked: Mutex<Vec<TalkRequest>>,
  answers: tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<Result<Option<String>, TalkFailure>>>,
}

impl Talking for Waiting {
  fn talk<'a>(&'a self, request: &'a TalkRequest) -> BoxFuture<'a, Result<Option<String>, TalkFailure>> {
    self.asked.lock().unwrap().push(request.clone());

    Box::pin(async {
      self
        .answers
        .lock()
        .await
        .recv()
        .await
        .unwrap_or(Err(TalkFailure::Other("no answer".into())))
    })
  }
}

async fn stood(answers: Vec<Result<Option<String>, TalkFailure>>) -> (Router, Arc<Taker>) {
  let (port, taker, ..) = stood_on(answers).await;

  (port, taker)
}

// The receiver and its database too, for a test whose talk reads the record: the database goes when its handle does.
async fn stood_on(
  answers: Vec<Result<Option<String>, TalkFailure>>,
) -> (Router, Arc<Taker>, Receiver, Scratch) {
  let scratch = Scratch::new().await;
  let data = tempdir().unwrap();
  let standing = standing(scratch.db(), DataRoot::new(data.path()), vec![]);

  standing
    .agency
    .registering([registration(AGENT, SENDER, [ADDRESS].to_vec(), None)].to_vec());

  let taker = Arc::new(Taker {
    asked: Mutex::default(),
    answers: Mutex::new(answers.clone()),
  });
  let port = routes(standing.receiver.clone(), TOKEN);

  let receiver = standing.receiver.clone();

  standing.receiver.hold_talks(taker.clone());

  (port, taker, receiver, scratch)
}

fn post(path: &str, token: &str, body: &Value) -> Request {
  Request::post(path)
    .header("authorization", format!("Bearer {token}"))
    .header("content-type", "application/json")
    .body(Body::from(body.to_string()))
    .unwrap()
}

async fn asked(port: Router, path: &str, token: &str, body: &Value) -> (StatusCode, Value) {
  let answer = port.clone().oneshot(post(path, token, body)).await.unwrap();
  let status = answer.status();
  let written = to_bytes(answer.into_body(), usize::MAX).await.unwrap();

  (status, serde_json::from_slice(&written).unwrap_or(Value::Null))
}

fn head(request: &TalkRequest) -> Vec<String> {
  request.head.clone()
}

#[tokio::test]
async fn an_item_talk_is_answered_and_its_head_names_the_item() {
  let (port, taker) = stood([Ok(Some("Nobody has touched it yet.".into()))].to_vec()).await;
  let body = json!({
    "topic": {
      "kind": "item", "id": 900, "title": "Talk about items", "done": false, "merged_into": null,
      "held": false, "hold": null, "stopping": false, "approved": true, "status": "waiting",
    },
    "messages": [],
    "said": "  Where is it?  ",
  });

  assert_eq!(
    asked(port.clone(), "/talks", TOKEN, &body).await,
    (StatusCode::OK, json!({ "answer": "Nobody has touched it yet." }))
  );

  let asked_message = taker.asked.lock().unwrap();

  assert_eq!(head(&asked_message[0]), ["[talk][item:900]", "item: Talk about items (waiting)"]);
  assert_eq!(asked_message[0].said, "Where is it?");
  assert!(asked_message[0].messages.is_empty());
  assert_eq!(asked_message[0].room, None);
}

fn item_talk_in_a_room(account: Option<i64>) -> Value {
  json!({
    "topic": {
      "kind": "item", "id": 900, "title": "x", "done": false, "merged_into": null, "held": false,
      "hold": null, "stopping": false, "approved": true, "status": "waiting",
      "roomId": -77, "account": account,
    },
    "messages": [],
    "said": "Where is it?",
  })
}

#[tokio::test]
async fn an_item_talk_in_a_room_is_handed_on_as_the_accounts_own_sender() {
  let (port, taker, receiver, _scratch) = stood_on([Ok(None)].to_vec()).await;
  let account = 4242;

  let (status, answer) = asked(port, "/talks", TOKEN, &item_talk_in_a_room(Some(account))).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  let speaker = accounts::speaker(&receiver, account).await.unwrap();
  let asked_message = taker.asked.lock().unwrap();

  assert_ne!(speaker, receiver.owner_id());
  assert_eq!(asked_message[0].room, Some(TalkRoom { room: -77, speaker }));
  assert_eq!(asked_message[0].head[0], format!("[talk][item:900][user:{speaker}]"));
}

#[tokio::test]
async fn an_item_talk_that_names_a_room_and_no_account_is_refused() {
  let (port, taker) = stood(vec![]).await;

  let (status, answer) = asked(port, "/talks", TOKEN, &item_talk_in_a_room(None)).await;

  assert_eq!((status, answer["code"].as_str()), (StatusCode::BAD_REQUEST, Some("bad-request")));
  assert!(taker.asked.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_next_message_is_handed_the_messages_before_it() {
  let (port, taker) = stood([Ok(Some("one".into())), Ok(Some("two".into()))].to_vec()).await;
  let body = json!({
    "topic": { "kind": "item", "id": 900, "title": "x", "done": false, "merged_into": null, "held": false,
      "hold": null, "stopping": false, "approved": true, "status": "waiting" },
    "messages": [{ "owner": true, "text": "first" }, { "owner": false, "text": "second" }],
    "said": "third",
  });

  asked(port.clone(), "/talks", TOKEN, &body).await;

  assert_eq!(taker.asked.lock().unwrap()[0].messages.len(), 2);
}

#[tokio::test]
async fn a_document_talk_keeps_what_he_was_looking_at_and_hands_the_passage_on() {
  let (port, taker) = stood([Ok(None)].to_vec()).await;
  let body = json!({
    "topic": {
      "kind": "document", "document": "docs/wake.md", "label": "docs", "writer": "the jobs",
      "file": "/repo/docs/wake.md", "version": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      "heading": "The window", "passage": "A room that woke BMO keeps a window.", "translated": true,
    },
    "messages": [],
    "said": "Why three minutes?",
  });

  let (status, answer) = asked(port.clone(), "/talks", TOKEN, &body).await;

  assert_eq!(status, StatusCode::OK);
  assert_eq!(answer, json!({ "answer": null }));

  let written = head(&taker.asked.lock().unwrap()[0]).join("\n");

  assert!(written.contains("docs/wake.md") && written.contains("A room that woke BMO keeps a window."));
  assert!(written.contains("The window"));
}

#[tokio::test]
async fn a_talk_that_came_back_with_nothing_is_refused_with_its_code() {
  let (port, _taker) = stood([Err(TalkFailure::Resting), Ok(None)].to_vec()).await;
  let body = json!({
    "topic": { "kind": "item", "id": 900, "title": "x", "done": false, "merged_into": null, "held": false,
      "hold": null, "stopping": false, "approved": true, "status": "waiting" },
    "messages": [],
    "said": "Where is it?",
  });

  assert_eq!(
    asked(port.clone(), "/talks", TOKEN, &body).await,
    (
      StatusCode::CONFLICT,
      json!({ "code": "resting", "error": "the agent is resting, so these words were not answered" })
    )
  );
}

#[tokio::test]
async fn a_second_word_while_the_first_is_unanswered_is_refused() {
  let scratch = Scratch::new().await;
  let data = tempdir().unwrap();
  let standing = standing(scratch.db(), DataRoot::new(data.path()), vec![]);

  standing
    .agency
    .registering([registration(AGENT, SENDER, [ADDRESS].to_vec(), None)].to_vec());

  let (handed, answers) = tokio::sync::mpsc::unbounded_channel();
  let taker = Arc::new(Waiting {
    asked: Mutex::default(),
    answers: tokio::sync::Mutex::new(answers),
  });

  let port = routes(standing.receiver.clone(), TOKEN);

  standing.receiver.hold_talks(taker.clone());

  let body = json!({
    "topic": { "kind": "item", "id": 900, "title": "x", "done": false, "merged_into": null, "held": false,
      "hold": null, "stopping": false, "approved": true, "status": "waiting" },
    "messages": [],
    "said": "Where is it?",
  });
  let first = tokio::spawn(holding_on(port.clone(), body.clone()));

  while taker.asked.lock().unwrap().is_empty() {
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
  }

  let (status, _) = asked(port.clone(), "/talks", TOKEN, &body).await;

  assert_eq!(status, StatusCode::CONFLICT);

  handed.send(Ok(Some("there.".into()))).unwrap();
  first.await.unwrap();
}

// One talk asked of the receiver and held until its answer is handed over.
async fn holding_on(port: Router, body: Value) -> Response {
  port.oneshot(post("/talks", TOKEN, &body)).await.unwrap()
}

#[tokio::test]
async fn a_talk_with_nothing_said_or_no_conversations_standing_is_refused() {
  let (port, _taker) = stood(vec![]).await;

  assert_eq!(
    asked(port.clone(), "/talks", TOKEN, &json!({ "said": "   " })).await.0,
    StatusCode::BAD_REQUEST
  );
  assert_eq!(
    asked(port.clone(), "/talks", "wrong", &json!({ "said": "x" })).await.0,
    StatusCode::FORBIDDEN
  );
  assert_eq!(
    asked(port.clone(), "/talks", TOKEN, &json!({ "topic": { "kind": "other" }, "said": "x" }))
      .await
      .0,
    StatusCode::BAD_REQUEST
  );
}
