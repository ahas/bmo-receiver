//! The file, voice and fixed-line kinds of a send asked of the receiver (docs/api.md, 「Sends」;
//! docs/chat-mcp.md, 「Its entries」): a file or several as one album read off this machine with no caption, a
//! voice note said with its words, and no fixed line asked of a send at all.

use std::sync::Arc;

use axum::{
  Router,
  body::{Body, to_bytes},
  extract::Request,
  http::StatusCode,
};
use bmo_chat_client::{AlbumItem, ChatCapability, ChatSend, ErrorCode, FileItem};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

use crate::integration::common::Scratch;
use crate::integration::common::helpers::keeping_no_files;
use crate::integration::common::units::{
  ADDRESS, AGENT, OWNER, SENDER, StandInChat, StandInGate, StandInWeb, registration, standing,
};
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::routes::routes;
use bmo_receiver::verbs::messages::{SendFile, files_album};
use bmo_receiver::verbs::room_files::Asking;
use room_calls::reach::Reach;

const TOKEN: &str = "the-token";
// The account keeping the machine whole, which the web unit names its administrator.
const KEEPER: i64 = 1;
const ROOM: i64 = -100;

// The head of an OGG container, which is what a voice note is read as.
const OGG: &[u8] = &[0x4f, 0x67, 0x67, 0x53, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4];

// A receiver over a scratch database and a data root of the test's own, reaching one road that holds the room
// and declares the verbs given beside the three every road carries.
async fn stood(
  cans: &[ChatCapability],
) -> (Scratch, Router, Arc<StandInChat>, Arc<StandInWeb>, Arc<StandInGate>, TempDir) {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let road = Arc::new(StandInChat::new("road-a").holding(&[ROOM]).owners(OWNER).canning(cans));
  let standing = standing(scratch.db(), DataRoot::new(data.path()), [road.clone()].to_vec());
  let mut agent = registration(AGENT, SENDER, [ADDRESS].to_vec(), None);

  // The files these sends name stand wherever the test wrote them, so the agent acts as the account that keeps
  // the machine whole (docs/room-files.md, 「Tools that take a path」).
  agent.row.insert("role".to_owned(), serde_json::json!("chat"));
  agent.row.insert("ownerAccount".to_owned(), serde_json::json!(KEEPER));
  standing.agency.registering([agent].to_vec());
  standing.web.admin(KEEPER.to_string());
  standing.web.admin(KEEPER.to_string());

  let port = routes(standing.receiver.clone(), TOKEN);
  let web = standing.web.clone();
  let gate = standing.gate.clone();

  (scratch, port, road, web, gate, data)
}

async fn asked(port: &Router, body: Value) -> (StatusCode, Value) {
  let request = Request::post("/sends")
    .header("authorization", format!("Bearer {TOKEN}"))
    .body(Body::from(body.to_string()))
    .unwrap();
  let answer = port.clone().oneshot(request).await.unwrap();
  let status = answer.status();
  let written = to_bytes(answer.into_body(), usize::MAX).await.unwrap();

  (status, serde_json::from_slice(&written).unwrap_or(Value::Null))
}

// Where each kept line's file stands, `-` where it says nothing.
async fn file_states(scratch: &Scratch) -> Vec<String> {
  scratch.texts(r#"SELECT COALESCE("file_state", '-') FROM "messages""#).await
}

fn send(tool: &str, input: Value) -> Value {
  json!({
    "asker": { "room": ROOM, "agentName": AGENT, "by": format!("chat:{ROOM}") },
    "tool": tool,
    "input": input,
  })
}

#[tokio::test]
async fn a_file_goes_as_a_document_and_several_go_as_one_album() {
  let (scratch, port, road, _web, _gate, data) =
    stood(&[ChatCapability::Document, ChatCapability::Album]).await;

  std::fs::write(data.path().join("report.txt"), b"#1337 inspection notes\n").unwrap();
  std::fs::write(data.path().join("notes.txt"), b"the notes\n").unwrap();

  let (status, answer) = asked(
    &port,
    send(
      "file",
      json!({ "files": [{ "path": data.path().join("report.txt").to_string_lossy() }] }),
    ),
  )
  .await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert_eq!(answer["refusal"], Value::Null, "{answer:?}");
  assert_eq!(
    road.sent().iter().map(|held| held.send.clone()).collect::<Vec<ChatSend>>(),
    [ChatSend::Document {
      bytes: b"#1337 inspection notes\n".to_vec().into(),
      file_name: "report.txt".to_owned(),
    }]
    .to_vec(),
  );

  let (status, answer) = asked(
    &port,
    send(
      "file",
      json!({
        "files": [
          { "path": data.path().join("report.txt").to_string_lossy() },
          { "path": data.path().join("notes.txt").to_string_lossy() },
        ],
      }),
    ),
  )
  .await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert_eq!(answer["refusal"], Value::Null, "{answer:?}");
  assert_eq!(
    road.sent().iter().map(|held| held.send.clone()).collect::<Vec<ChatSend>>(),
    [
      ChatSend::Document {
        bytes: b"#1337 inspection notes\n".to_vec().into(),
        file_name: "report.txt".to_owned(),
      },
      ChatSend::Album {
        items: [
          AlbumItem::File(FileItem {
            name: "report.txt".to_owned(),
            mime: "text/plain".to_owned(),
            bytes: b"#1337 inspection notes\n".to_vec().into(),
          }),
          AlbumItem::File(FileItem {
            name: "notes.txt".to_owned(),
            mime: "text/plain".to_owned(),
            bytes: b"the notes\n".to_vec().into(),
          }),
        ]
        .to_vec(),
        caption: None,
      },
    ]
    .to_vec(),
  );
  assert_eq!(
    road.streamed(),
    ["report.txt", "report.txt", "notes.txt"].map(|name| data.path().join(name)),
    "each file is handed over from the disk it stands on, never read whole first"
  );
  assert_eq!(file_states(&scratch).await, ["-", "-"], "no line waits on once its files are kept");
}

#[tokio::test]
async fn a_picture_among_files_or_with_a_caption_goes_untyped_under_its_own_name_and_bytes() {
  let (_scratch, port, road, _web, _gate, data) =
    stood(&[ChatCapability::Document, ChatCapability::Album]).await;
  let held = [("scan.bmp", b"BM a bitmap".to_vec()), ("shot.png", b"a portable picture".to_vec())];

  for (name, bytes) in &held {
    std::fs::write(data.path().join(name), bytes).unwrap();
  }

  let paths = held.iter().map(|(name, _)| data.path().join(name).to_string_lossy().into_owned());
  let paths: Vec<String> = paths.collect();
  let (status, answer) =
    asked(&port, send("file", json!({ "files": [{ "path": paths[0] }, { "path": paths[1] }] }))).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert_eq!(answer["refusal"], Value::Null, "{answer:?}");

  // A captioned send goes with the round's words, so its album is read where it is built.
  let alone = [SendFile {
    path: paths[0].clone(),
    name: None,
  }];
  let captioned = files_album(
    &Reach::whole_machine(),
    &DataRoot::new(data.path()),
    ROOM,
    &alone,
    Some("the scan".to_owned()),
    &Asking::Round,
    None,
  )
  .await
  .unwrap();

  let untyped = |(name, bytes): &(&str, Vec<u8>)| {
    AlbumItem::File(FileItem {
      name: (*name).to_owned(),
      mime: "application/octet-stream".to_owned(),
      bytes: bytes.clone().into(),
    })
  };
  let [sent] = &road.sent()[..] else { panic!("one album went") };

  assert_eq!(
    sent.send,
    ChatSend::Album {
      items: held.iter().map(untyped).collect(),
      caption: None,
    }
  );

  let ChatSend::Album { items, .. } = captioned else {
    panic!("an album, not {captioned:?}")
  };
  let mut read = Vec::new();

  for item in &items {
    let AlbumItem::File(file) = item else { panic!("a file, not {item:?}") };

    read.push((file.name.as_str(), file.mime.as_str(), file.bytes.read().await.unwrap()));
  }

  assert_eq!(read, [("scan.bmp", "application/octet-stream", held[0].1.clone())]);
}

#[tokio::test]
async fn a_sent_file_that_could_not_be_kept_leaves_its_line_saying_so() {
  let (scratch, port, _road, _web, _gate, data) = stood(&[ChatCapability::Document]).await;
  let file = data.path().join("report.txt");

  std::fs::write(&file, b"notes\n").unwrap();
  keeping_no_files(&scratch).await;

  let (status, answer) =
    asked(&port, send("file", json!({ "files": [{ "path": file.to_string_lossy() }] }))).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert_eq!(file_states(&scratch).await, ["failed"]);
  assert!(answer["lines"].to_string().contains("sent report.txt"), "{answer:?}");

  let refusal = answer["refusal"].as_str().unwrap_or_default();

  assert!(
    refusal.contains("did not arrive whole") && refusal.contains("report.txt was not kept"),
    "{answer:?}"
  );
}

#[tokio::test]
async fn a_voice_note_with_its_words_is_said_and_never_refused_for_them() {
  let (_scratch, port, _road, _web, _gate, data) = stood(&[ChatCapability::Voice]).await;

  std::fs::write(data.path().join("note.ogg"), OGG).unwrap();

  let (status, answer) = asked(
    &port,
    send(
      "voice",
      json!({
        "path": data.path().join("note.ogg").to_string_lossy(),
        "caption": "the news",
        "transcript": "the whole of the news",
      }),
    ),
  )
  .await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert_eq!(answer["lines"], json!(["Said to chat -100 as message 1."]), "{answer:?}");
  assert!(answer.get("refusal").is_none(), "{answer:?}");
}

#[tokio::test]
async fn a_fixed_line_is_no_send_an_agent_may_ask() {
  let (_scratch, port, road, _web, _gate, _data) = stood(&[]).await;

  let (status, answer) = asked(
    &port,
    send(
      "fixed_line",
      json!({ "code": "draw", "fields": { "label": "the word chain", "result": "apple" } }),
    ),
  )
  .await;

  assert_eq!(status, StatusCode::BAD_REQUEST, "{answer:?}");
  assert!(road.sent().is_empty(), "nothing was said");
}

#[tokio::test]
async fn a_file_its_service_may_have_taken_is_said_to_be_so_and_one_it_turned_down_is_not() {
  let (scratch, port, road, _web, _gate, data) =
    stood(&[ChatCapability::Document, ChatCapability::Album]).await;
  let file = data.path().join("report.txt");
  let asking = || send("file", json!({ "files": [{ "path": file.to_string_lossy() }] }));
  let may_have_gone = "did not say whether the files went";

  std::fs::write(&file, b"notes\n").unwrap();
  road.cutting_sends(1);

  let (_, answer) = asked(&port, asking()).await;

  assert!(answer["refusal"].as_str().is_some_and(|why| why.contains(may_have_gone)), "{answer:?}");
  assert_eq!(file_states(&scratch).await, Vec::<String>::new(), "no line is kept of it");

  road.cutting_sends(1);

  let (_, answer) =
    asked(&port, send("photo", json!({ "pictures": [{ "url": "https://example.com/a.png" }] }))).await;

  assert!(answer["refusal"].as_str().is_some_and(|why| why.contains(may_have_gone)), "{answer:?}");

  road.refusing_sends(400, Some(ErrorCode::BadRequest));

  let (_, answer) = asked(&port, asking()).await;

  assert!(answer["refusal"].as_str().is_some_and(|why| !why.contains(may_have_gone)), "{answer:?}");
}
