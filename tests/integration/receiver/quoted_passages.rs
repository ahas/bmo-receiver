//! The part of an answered message a reply quotes, as a chat service hands it over in its context's
//! `quotedPassage` (`docs/api.md`, 「Messages」): kept beside the number of the message it answers, served with it,
//! none on a reply to the whole message, and left as it was by an edit.

use std::sync::Arc;

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::integration::common::Scratch;
use crate::integration::common::queue::{Front, get, put, stood_on};
use crate::integration::common::units::{OWNER, StandInChat};

const ROOM: i64 = -812;

fn handover(words: &str, answers: Option<i64>, passage: Option<&str>, origin: &str) -> Value {
  let mut handed = json!({
    "origin": origin,
    "senderId": OWNER,
    "senderName": "someone",
    "sentAt": 1_000,
    "text": words,
    "replyToMessageId": answers,
    "via": "road-a",
    "album": null,
    "mode": "bot-account",
  });

  if let Some(passage) = passage {
    handed["context"] = json!({ "quotedPassage": passage });
  }

  handed
}

async fn bench() -> (Scratch, Front, Front) {
  let scratch = Scratch::new().await;
  let chat = Arc::new(StandInChat::new("road-a").holding(&[ROOM]));
  let handovers = stood_on(&scratch, OWNER, vec![chat.clone()]).await.handovers();
  let console = stood_on(&scratch, OWNER, vec![chat]).await;

  (scratch, handovers, console)
}

fn path(message: i64) -> String {
  format!("/chat/rooms/{ROOM}/messages/{message}")
}

async fn shown(console: &Front, message: i64) -> Value {
  let (status, read) = get(console, &format!("/rooms/{ROOM}/messages/{message}")).await;

  assert_eq!(status, StatusCode::OK, "{read}");
  read
}

#[tokio::test]
async fn a_quoted_part_is_kept_and_served_with_the_number_of_the_message_it_was_taken_from() {
  let (scratch, handovers, console) = bench().await;

  assert_eq!(
    put(&handovers, &path(2), handover("which part", Some(1), Some("the chosen part"), "live"))
      .await
      .0,
    StatusCode::CREATED
  );

  let quoting = shown(&console, 2).await;

  assert_eq!(quoting["replyToMessageId"], 1);
  assert_eq!(quoting["quotedPassage"], "the chosen part");
  assert_eq!(
    scratch
      .texts(&format!(
        r#"SELECT "quoted_passage" FROM "messages" WHERE "chat_id" = {ROOM} AND "message_id" = 2"#
      ))
      .await,
    ["the chosen part"]
  );
}

#[tokio::test]
async fn a_reply_to_the_whole_message_keeps_no_quoted_part() {
  let (scratch, handovers, console) = bench().await;

  assert_eq!(
    put(&handovers, &path(3), handover("the whole of it", Some(1), None, "live")).await.0,
    StatusCode::CREATED
  );

  let replying = shown(&console, 3).await;

  assert_eq!(replying["replyToMessageId"], 1);
  assert_eq!(replying["quotedPassage"], Value::Null);
  assert_eq!(
    scratch
      .count(
        r#"SELECT count(*) FROM "messages" WHERE "chat_id" = $1 AND "quoted_passage" IS NOT NULL"#,
        vec![ROOM.into()]
      )
      .await,
    0
  );
}

#[tokio::test]
async fn a_message_handed_over_again_is_kept_with_the_part_it_quotes_now_and_an_edit_leaves_it() {
  let (_scratch, handovers, console) = bench().await;

  put(&handovers, &path(4), handover("which part", Some(1), Some("first part"), "live")).await;
  put(&handovers, &path(4), handover("which part", Some(1), Some("another part"), "history")).await;
  assert_eq!(shown(&console, 4).await["quotedPassage"], "another part");

  put(&handovers, &path(4), handover("which part, edited", Some(1), None, "edit")).await;

  let edited = shown(&console, 4).await;

  assert_eq!(edited["text"], "which part, edited");
  assert_eq!(edited["quotedPassage"], "another part");
}
