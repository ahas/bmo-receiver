//! When each word of a spoken message is said (docs/messages.md, 「When each word is said」): asked of the voice
//! engine once for the words a message stands with, let go with them, and filled in for a talk once none stands.

use axum::http::StatusCode;
use futures_util::{pin_mut, poll};
use serde_json::{Value, json};

use bmo_receiver::chat::live::{self, Part};
use bmo_receiver::chat::talk_review::{self, due};
use bmo_receiver::chat::word_times as quiet_pass;
use bmo_receiver::now_ms;
use bmo_receiver::receiver::{Inbound, platform, rows, word_times};
use bmo_receiver::roads::record::{self, Act};
use receiver_policy::roads::ROADS;
use receiver_policy::talk_review::TALK_REVIEW;

use crate::integration::common::Scratch;
use crate::integration::common::helpers::{said_in, until};
use crate::integration::common::queue::{Front, get, stood};
use crate::integration::common::units::{
  AGENT, Aligning, OWNER, OWNERS_ACCOUNT, StandInVoice, stand_in_marks,
};
use crate::integration::talk_lanes::{HELD, ROOM, answering, talking};

// A person's voice note: its words and the recording it came with.
async fn spoken(scratch: &Scratch, data: &std::path::Path, id: i64, heard: &str) {
  let sound = data.join(format!("note-{id}.wav"));

  std::fs::write(&sound, b"RIFF-sound").unwrap();

  let message = Inbound {
    sent_at: now_ms(),
    transcript: Some(heard.to_owned()),
    ..said_in(ROOM, id, "a note")
  };

  rows::save_message(scratch.db(), &message, None, None).await.unwrap();
  scratch
    .run(
      r#"INSERT INTO "collected_items" ("chat_id", "message_id", "sender_name", "kind", "source", "stored_path", "collected_at")
         VALUES ($1, $2, 'tester', 'audio', 'a road', $3, 1)"#,
      vec![ROOM.into(), id.into(), sound.display().to_string().into()],
    )
    .await;
}

async fn asked(front: &Front, id: i64) -> (StatusCode, Value) {
  get(front, &format!("/rooms/{ROOM}/messages/{id}/word-times")).await
}

fn timed(text: &str) -> (StatusCode, Value) {
  (StatusCode::OK, json!({ "marks": stand_in_marks(text) }))
}

fn untimed() -> (StatusCode, Value) {
  (StatusCode::OK, json!({ "marks": null }))
}

async fn kept(scratch: &Scratch) -> Vec<String> {
  scratch
    .texts(r#"SELECT "message_id"::text FROM "spoken_word_times" ORDER BY "message_id""#)
    .await
}

fn goes(voice: &StandInVoice, how: Aligning) {
  *voice.alignment.lock().unwrap() = how;
}

#[tokio::test]
async fn a_messages_words_are_timed_once_and_again_when_they_change() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let voice = front.standing.voice.clone();

  spoken(&scratch, front.data.path(), 1, "the backup finished").await;

  assert_eq!(asked(&front, 1).await, timed("the backup finished"));
  assert_eq!(asked(&front, 1).await, timed("the backup finished"));
  assert_eq!(voice.aligned(), ["the backup finished"]);

  rows::set_voice(scratch.db(), ROOM, 1, Some("the backup failed"), None, "heard")
    .await
    .unwrap();

  assert_eq!(asked(&front, 1).await, timed("the backup failed"));
  assert_eq!(voice.aligned().len(), 2);
  assert_eq!(asked(&front, 9).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn an_engine_that_is_away_is_asked_again_and_a_sound_that_gives_no_times_is_not() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let voice = front.standing.voice.clone();

  spoken(&scratch, front.data.path(), 1, "one two").await;
  spoken(&scratch, front.data.path(), 2, "three four").await;
  goes(&voice, Aligning::Away);

  assert_eq!(asked(&front, 1).await.0, StatusCode::BAD_GATEWAY);
  assert_eq!(kept(&scratch).await, [""; 0]);

  goes(&voice, Aligning::Unreadable);

  assert_eq!(asked(&front, 2).await, untimed());
  assert_eq!(asked(&front, 2).await, untimed());

  goes(&voice, Aligning::Timed);

  assert_eq!(asked(&front, 1).await, timed("one two"));
  assert_eq!(voice.aligned(), ["one two", "three four", "one two"]);
}

#[tokio::test]
async fn askers_at_once_share_one_call_and_a_message_deleted_meanwhile_gives_and_keeps_nothing() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let voice = front.standing.voice.clone();
  let receiver = front.receiver();

  spoken(&scratch, front.data.path(), 1, "one two").await;

  let held = voice.aligning.write().await;
  let (first, second) = (word_times::of(&receiver, ROOM, 1), word_times::of(&receiver, ROOM, 1));
  pin_mut!(first, second);

  assert!(poll!(&mut first).is_pending() && poll!(&mut second).is_pending());

  until("the engine asked", || !voice.aligned().is_empty()).await;
  platform::deleted(scratch.db(), ROOM, &[1]).await.unwrap();
  drop(held);

  assert_eq!((first.await.unwrap(), second.await.unwrap()), (None, None));
  assert_eq!(asked(&front, 1).await, untimed());
  assert_eq!(voice.aligned().len(), 1);
  assert_eq!(kept(&scratch).await, [""; 0]);
}

#[tokio::test]
async fn an_edit_and_a_delete_let_the_times_go() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let db = scratch.db();
  let resends = front.data.path().join("resends");

  for id in 1..=4 {
    spoken(&scratch, front.data.path(), id, "one two").await;
    asked(&front, id).await;
  }

  record::act(db, ROOM, 1, Act::Edit { text: "reworded" }).await.unwrap();
  record::act(db, ROOM, 2, Act::Delete { resends: &resends }).await.unwrap();
  platform::deleted(db, ROOM, &[3]).await.unwrap();
  rows::update_message_text(db, ROOM, 4, "reworded").await.unwrap();

  assert_eq!(kept(&scratch).await, [""; 0]);
}

#[tokio::test]
async fn a_talks_lines_are_timed_once_no_talk_stands_and_no_further_while_a_new_one_does() {
  let talk = talking(answering(), json!({}), HELD, HELD).await;
  let receiver = talk.front.receiver();
  let voice = talk.front.standing.voice.clone();
  let data = talk.front.data.path();
  let db = talk.scratch.db();
  let later = || now_ms() + TALK_REVIEW.after_ms + 1_000;

  spoken(&talk.scratch, data, 1, "typed before the talk").await;
  talk_review::opened(db, "a-talk", ROOM, AGENT, OWNERS_ACCOUNT).await;

  spoken(&talk.scratch, data, 2, "a question").await;

  let part = Part {
    talk: "a-talk".into(),
    ..Default::default()
  };

  live::keep_part(db, ROOM, 2, &part).await.unwrap();
  // The agent's line: no transcript, its words behind the voice mark.
  spoken(&talk.scratch, data, 3, "").await;

  let line = format!("{} an answer", ROADS.marks.voice);

  rows::update_message_text(db, ROOM, 3, &line).await.unwrap();
  live::keep_said(db, ROOM, 3, now_ms(), &json!({})).await.unwrap();

  spoken(&talk.scratch, data, 4, "written after the talk").await;
  goes(&voice, Aligning::Away);

  assert!(quiet_pass::pass(&receiver, later()).await.is_err());

  goes(&voice, Aligning::Timed);

  let held = voice.aligning.write().await;
  let passing = tokio::spawn({
    let (receiver, now) = (receiver.clone(), later());

    async move { quiet_pass::pass(&receiver, now).await }
  });

  until("the first line asked", || voice.aligned().len() == 2).await;
  talk.open().await;
  assert!(!due::quiet(&receiver, later()));
  drop(held);
  passing.await.unwrap().unwrap();

  assert_eq!(kept(&talk.scratch).await, ["2"]);

  talk.close().await;
  until("no talk standing", || due::quiet(&receiver, later())).await;
  quiet_pass::pass(&receiver, later()).await.unwrap();

  assert_eq!(kept(&talk.scratch).await, ["2", "3"]);
  assert_eq!(voice.aligned(), ["a question", "a question", "an answer"]);
}
