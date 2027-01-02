//! A live voice talk (docs/messages.md, 「The live talk」): a part kept as the person's voice message and handed to
//! the room's agents with no answer waited on, who spoke it, and a voice claimed by its speaker.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use axum::body::Body;
use axum::body::BodyDataStream;
use axum::http::{Method, Request, StatusCode};
use axum::response::Response;
use futures_util::{FutureExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc::{self, unbounded_channel};
use tokio::time::Instant;
use tower::ServiceExt;

use bmo_receiver::chat::talk_report::{self, Sending};
use bmo_receiver::chat::{live, talk_lane};
use bmo_receiver::config::Sound;
use bmo_receiver::now_ms;
use bmo_receiver::receiver::rows;
use bmo_receiver::receiver::speech::KeptLine;
use bmo_receiver::roads::providers::{self, Carried};
use bmo_receiver::sound_udp::{Limits, SoundUdp};
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::roads::ROADS;
use receiver_ports::speech::{NewBriefing, PieceWait, SpeechEngine};
use room_calls::sends::Asker;
use sea_orm::{ConnectionTrait, TransactionTrait};

use crate::integration::common::helpers::{blocked, traces, until};
use crate::integration::common::peer::{LOOPBACK, Offering, Peer, sounds};
use crate::integration::common::queue::{Front, TOKEN, front_of, get, post, put, remove, stood_on};
use crate::integration::common::units::{
  AGENT, OWNERS_ACCOUNT, StandInChat, endless_wav, registration, stand_in_marks,
};
use crate::integration::common::{Scratch, kept_private_to};

const ROOM: i64 = -600;
const OTHER: i64 = -601;

// A front whose `ROOM` is the default answerer's own room.
async fn front() -> (Scratch, Front) {
  let scratch = Scratch::new().await;
  let front = stood_on(&scratch, 0, vec![Arc::new(StandInChat::new("road-a").holding(&[OTHER]))]).await;

  for (sql, values) in [
    (
      r#"INSERT INTO "provider_users" ("provider", "user_id", "sender_id") VALUES ('record', $1, -91) ON CONFLICT DO NOTHING"#,
      vec![AGENT.into()],
    ),
    (
      r#"INSERT INTO "provider_rooms" ("provider", "room_id", "chat_id", "title") VALUES ('record', $2, $1, 'own')"#,
      vec![ROOM.into(), AGENT.into()],
    ),
  ] {
    scratch.run(sql, values).await;
  }

  for room in [ROOM, OTHER] {
    rows::allow_chat(scratch.db(), room).await.unwrap();
    scratch
      .run(
        r#"INSERT INTO "chat_titles" ("chat_id", "title") VALUES ($1, 'a room')"#,
        vec![room.into()],
      )
      .await;
  }

  front
    .standing
    .agency
    .registering(vec![registration(AGENT, "Agent A", vec![AGENT], None)]);

  (scratch, front)
}

async fn deleted(front: &Front, room: i64, account: i64, since: i64) -> StatusCode {
  let_go(front, room, json!({ "account": account, "since": since })).await
}

// The talk in `ROOM` let go because its connection was lost.
async fn lost(front: &Front) -> StatusCode {
  let_go(front, ROOM, json!({ "account": OWNERS_ACCOUNT, "since": 0, "lost": true })).await
}

async fn let_go(front: &Front, room: i64, body: Value) -> StatusCode {
  let request = Request::builder()
    .method(Method::DELETE)
    .uri(format!("/rooms/{room}/live-talks"))
    .header("authorization", format!("Bearer {TOKEN}"))
    .header("content-type", "application/json")
    .body(Body::from(body.to_string()))
    .unwrap();

  front.routes.clone().oneshot(request).await.unwrap().status()
}

async fn opened(front: &Front, room: i64) -> (StatusCode, Value) {
  let body = json!({ "account": OWNERS_ACCOUNT, "name": "Someone", "since": 0 });

  post(front, &format!("/rooms/{room}/live-talks"), body).await
}

// A voice as the engine tells it, sure of and done with a recognised one and an unrecognised one.
fn speaker(key: Option<&str>, unknown: Option<i64>, number: i64, utterance: u64) -> Value {
  json!({
    "key": key, "unknown": unknown, "number": number, "voices": 1, "utterance": utterance,
    "settled": true, "sure": key.is_some(),
  })
}

// The hearing numbers no two parts or sounds alike.
fn numbered() -> i64 {
  static NEXT: AtomicI64 = AtomicI64::new(1);

  NEXT.fetch_add(1, Ordering::Relaxed)
}

fn said(text: &str, speaker: Option<Value>) -> Value {
  json!({ "type": "part", "id": numbered(), "text": text, "from": 0, "to": 33_600, "more": false, "timings": {}, "speaker": speaker })
}

// A part posted to a talk of the room with these further form fields.
async fn sent(
  front: &Front,
  room: i64,
  talk: &str,
  heard: &Value,
  fields: &[(&str, &str)],
) -> (StatusCode, Value) {
  let heard = heard.to_string();
  let mut all = vec![("part", heard.as_str())];

  all.extend_from_slice(fields);
  posted(front, room, "live-parts", talk, &all).await
}

// A recording posted to a talk of the room with these form fields.
async fn posted(
  front: &Front,
  room: i64,
  route: &str,
  talk: &str,
  fields: &[(&str, &str)],
) -> (StatusCode, Value) {
  let part = |name: &str, value: &str| {
    format!("--line\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
  };
  let fields: String = fields.iter().map(|(name, value)| part(name, value)).collect();
  let body = format!(
    "{}{fields}--line\r\ncontent-disposition: form-data; name=\"file\"; filename=\"part.wav\"\r\n\
     content-type: audio/wav\r\n\r\nRIFF-sound\r\n--line--\r\n",
    part("talk", talk),
  );
  let request = Request::post(format!("/rooms/{room}/{route}"))
    .header("authorization", format!("Bearer {TOKEN}"))
    .header("content-type", "multipart/form-data; boundary=line")
    .body(Body::from(body))
    .unwrap();
  let answer = front.routes.clone().oneshot(request).await.unwrap();
  let status = answer.status();
  let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX).await.unwrap();

  (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

// One part kept in the room's talk, its message's number.
async fn part(front: &Front, room: i64, heard: Value) -> i64 {
  assert_eq!(opened(front, room).await.0, StatusCode::OK);

  let (status, answer) = sent(front, room, &format!("{room}-0"), &heard, &[]).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  answer["messageId"].as_i64().expect("a kept part")
}

async fn claim_as(front: &Front, agent: &str, message: i64, name: Option<&str>) -> (StatusCode, Value) {
  let asker = Asker {
    room: Some(ROOM),
    agent_name: Some(agent.to_owned()),
    by: Some(format!("chat:{ROOM}")),
    ..Asker::default()
  };

  put(
    front,
    &format!("/rooms/{ROOM}/live-parts/{message}/claim"),
    json!({ "asker": asker, "name": name }),
  )
  .await
}

async fn claim(front: &Front, message: i64, name: Option<&str>) -> (StatusCode, Value) {
  claim_as(front, AGENT, message, name).await
}

// The room's standing lines in order: their words or what was heard, and the kind each stands under.
async fn lines(scratch: &Scratch) -> Vec<String> {
  scratch
    .texts(
      r#"SELECT concat_ws('|', COALESCE("transcript", "text"), "kind") FROM "messages"
         WHERE "chat_id" = -600 AND "deleted_at" IS NULL ORDER BY "sent_at", "message_id""#,
    )
    .await
}

async fn session_line(front: &Front, message: i64) -> String {
  let message = rows::message(front.receiver().db(), ROOM, message, "record").await.unwrap().unwrap();
  let receiver = front.receiver();
  let lines = bmo_receiver::chat::shape::Reading {
    receiver: &receiver,
  }
  .lines(&[message])
  .await
  .unwrap();

  lines[0].clone()
}

// An account other than the sender's, shown as `Mina`.
async fn another_account(scratch: &Scratch) {
  scratch
    .run(
      r#"INSERT INTO "provider_users" ("provider", "user_id", "sender_id") VALUES ('record', 'account:7', 777)"#,
      vec![],
    )
    .await;
  scratch
    .run(
      r#"INSERT INTO "people_names" ("sender_id", "name", "named_at") VALUES (777, 'Mina', 0)"#,
      vec![],
    )
    .await;
}

async fn shown(scratch: &Scratch) -> Vec<String> {
  scratch
    .texts(
      r#"SELECT concat_ws('|', "sender_id", "sender_name", COALESCE("heard_speaker", '-'), COALESCE("heard_unknown"::text, '-'))
         FROM "messages" WHERE "chat_id" = -600 AND "transcript" IS NOT NULL"#,
    )
    .await
}

fn learned(front: &Front) -> Vec<(String, Vec<u64>, bool)> {
  front
    .standing
    .voice
    .learnings
    .lock()
    .unwrap()
    .iter()
    .map(|(key, talk, numbers, consent)| {
      assert_eq!(talk, &format!("{ROOM}-0"));

      (key.clone(), numbers.clone(), consent.is_some())
    })
    .collect()
}

async fn links(scratch: &Scratch) -> Vec<String> {
  scratch
    .texts(
      r#"SELECT concat_ws('|', "print_key", "account", "agent") FROM "voice_links" ORDER BY "print_key""#,
    )
    .await
}

#[tokio::test]
async fn a_part_that_may_be_in_another_language_is_marked_keeps_its_words_and_wakes_as_any_other() {
  let (scratch, front) = front().await;
  let mut unclear = said("la porte du jardin", None);

  unclear["languageClear"] = json!(false);

  let marked = part(&front, ROOM, unclear).await;
  let plain = part(&front, ROOM, said("what time is it", None)).await;

  assert_eq!(lines(&scratch).await, ["la porte du jardin|live", "what time is it|live"]);
  assert_eq!(front.standing.waking.woken().len(), 2);

  let line = session_line(&front, marked).await;

  assert!(line.contains("[live][other-language:unsure][time:"), "{line}");
  assert!(line.ends_with(": la porte du jardin"), "{line}");

  let line = session_line(&front, plain).await;

  assert!(!line.contains("[other-language"), "{line}");
}

#[tokio::test]
async fn a_part_is_kept_as_said_and_wakes_the_room_and_its_line_says_how_it_was_said() {
  let (scratch, front) = front().await;
  let first = part(&front, ROOM, said("what time is it", None)).await;
  let mut heard = said("and the date", None);

  heard["more"] = json!(true);
  heard["afterMs"] = json!(700);

  let cut = json!({ "messageId": 4, "seconds": 1.25 }).to_string();
  let (status, answer) = sent(&front, ROOM, &format!("{ROOM}-0"), &heard, &[("cut", &cut)]).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  assert_eq!(lines(&scratch).await, ["what time is it|live", "and the date|live"]);
  assert_eq!(front.standing.waking.woken().len(), 2);
  assert!(front.standing.hearing.asked.lock().unwrap().is_empty(), "a part is not heard again");

  let line = session_line(&front, first).await;

  assert!(line.starts_with(&format!("[chat:{ROOM}][voice][user:")), "{line}");
  assert!(line.contains("[audio:2.1s][live][time:"), "{line}");

  let line = session_line(&front, answer["messageId"].as_i64().unwrap()).await;

  assert!(line.contains("[audio:2.1s][live][after:0.7s][more][time:"), "{line}");
  assert!(
    line.ends_with(": and the date\ncut: he spoke over your message 4 after 1.2s of it"),
    "{line}"
  );
}

// A sound of these names posted to the room's talk, its message's number.
async fn heard_sound(front: &Front, names: &[&str]) -> i64 {
  let labels: Vec<Value> =
    names.iter().map(|name| json!({ "name": name, "code": "dog", "score": 0.5 })).collect();
  let sound =
    json!({ "type": "sound", "id": numbered(), "from": 0, "to": 16_000, "sounds": labels }).to_string();
  let talk = format!("{ROOM}-0");
  let (status, answer) = posted(front, ROOM, "live-sounds", &talk, &[("sound", &sound)]).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  answer["messageId"].as_i64().expect("a kept sound")
}

#[tokio::test]
async fn a_sound_soon_after_a_part_wakes_the_room_and_is_never_transcribed() {
  let (scratch, front) = front().await;

  part(&front, ROOM, said("listen to this", None)).await;

  let sound = heard_sound(&front, &["Dog", "Bark"]).await;

  assert_eq!(front.standing.waking.woken().len(), 2);
  assert!(front.standing.hearing.asked.lock().unwrap().is_empty(), "a sound is not heard as words");
  assert_eq!(lines(&scratch).await, ["listen to this|live", "sound: Dog, Bark|live-sound"]);

  let line = session_line(&front, sound).await;

  assert!(line.ends_with(": sound: Dog, Bark"), "{line}");

  let (status, message) = get(&front, &format!("/rooms/{ROOM}/messages/{sound}")).await;

  assert_eq!(status, StatusCode::OK, "{message}");
  assert_eq!(
    message["sounds"][1],
    json!({ "name": "Bark", "code": "dog", "score": 0.5 }),
    "{message}"
  );
}

#[tokio::test]
async fn a_sound_long_after_his_words_wakes_nobody_and_goes_once_under_the_next_part() {
  let (scratch, front) = front().await;
  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);

  let early = heard_sound(&front, &["Knock"]).await;
  let first = part(&front, ROOM, said("one", None)).await;

  assert!(
    session_line(&front, first)
      .await
      .contains(&format!("sound heard before it: Knock (message {early})"))
  );
  let aged =
    r#"UPDATE "messages" SET "sent_at" = "sent_at" - 60000, "live" = ("live"::jsonb - 'endedAt')::text"#;

  scratch.run(aged, vec![]).await;

  let late = heard_sound(&front, &["Dog"]).await;

  assert_eq!(front.standing.waking.woken().len(), 1, "neither sound woke the room");

  // The talk opened again by the same name keeps what waits.
  let next = part(&front, ROOM, said("two", None)).await;
  let after = part(&front, ROOM, said("three", None)).await;
  let line = session_line(&front, next).await;

  assert!(line.ends_with(&format!(": two\nsound heard before it: Dog (message {late})")), "{line}");
  assert!(!line.contains(&format!("(message {early})")), "{line}");
  assert!(!session_line(&front, after).await.contains("sound heard"));
}

#[tokio::test]
async fn a_sound_of_another_talk_in_the_room_never_goes_under_this_talks_part() {
  let (_scratch, front) = front().await;
  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);
  heard_sound(&front, &["Knock"]).await;

  let body = json!({ "account": OWNERS_ACCOUNT, "name": "Someone", "since": 1 });
  let path = format!("/rooms/{ROOM}/live-talks");

  assert_eq!(post(&front, &path, body).await.0, StatusCode::OK);

  let (status, answer) = sent(&front, ROOM, &format!("{ROOM}-1"), &said("one", None), &[]).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  let line = session_line(&front, answer["messageId"].as_i64().expect("a kept part")).await;

  assert!(!line.contains("sound heard"), "{line}");
}

#[tokio::test]
async fn a_talk_stands_only_while_its_sound_comes_and_words_are_said_or_it_was_just_let_go() {
  let (_scratch, front) = front().await;
  let receiver = front.receiver();
  let path = format!("/rooms/{ROOM}/live-talks");
  let talk = format!("{ROOM}-0");
  let standing = |at: i64| talk_lane::standing(&receiver, at);

  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);

  let at = now_ms();

  assert_eq!(get(&front, "/live-talks").await.1, json!({ "rooms": 1 }));
  assert_eq!(standing(at + 31_000), 0, "no sound was said to be coming");
  assert!(receiver.live_talks().renew(ROOM, 0, OWNERS_ACCOUNT, at + 31_000));
  assert_eq!(standing(at + 31_000), 1);
  assert!(receiver.live_talks().renew(ROOM, 0, OWNERS_ACCOUNT, at + 601_000));
  assert_eq!(standing(at + 601_000), 0, "sound and no word for the idle span");

  // A part said in it is a word, however long it was quiet before.
  receiver.live_talks().said(&talk, at - 700_000);
  assert_eq!(standing(now_ms()), 0);
  assert_eq!(sent(&front, ROOM, &talk, &said("back again", None), &[]).await.0, StatusCode::OK);
  assert!(receiver.live_talks().renew(ROOM, 0, OWNERS_ACCOUNT, now_ms()));
  assert_eq!(standing(now_ms()), 1);

  let own = json!({ "account": OWNERS_ACCOUNT, "since": 0 });

  assert_eq!(put(&front, &path, own).await.0, StatusCode::OK);

  let unknown = json!({ "account": OWNERS_ACCOUNT, "since": 5 });
  let (status, answer) = put(&front, &path, unknown).await;

  assert_eq!((status, answer["code"].as_str()), (StatusCode::NOT_FOUND, Some("no-talk")), "{answer}");

  assert_eq!(deleted(&front, ROOM, OWNERS_ACCOUNT, 0).await, StatusCode::OK);
  assert_eq!(standing(now_ms()), 1, "its web may still come back");
  assert_eq!(standing(now_ms() + 61_000), 0);
}

#[tokio::test]
async fn a_talk_whose_connection_was_lost_is_waited_for_longer_than_one_its_person_ended() {
  let (_scratch, front) = front().await;
  let receiver = front.receiver();
  let standing = |after: i64| talk_lane::standing(&receiver, now_ms() + after);

  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);
  assert_eq!(lost(&front).await, StatusCode::OK);
  assert_eq!(standing(61_000), 1);
  assert_eq!(standing(301_000), 0);

  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);
  assert_eq!(lost(&front).await, StatusCode::OK);
  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);
  assert_eq!(deleted(&front, ROOM, OWNERS_ACCOUNT, 0).await, StatusCode::OK);
  assert_eq!(standing(61_000), 0, "ended by its person after it came back");
}

#[tokio::test]
async fn a_part_posted_again_after_its_answer_was_lost_stands_once_and_is_answered_alike() {
  let (scratch, front) = front().await;
  let talk = format!("{ROOM}-0");

  assert_eq!(opened(&front, ROOM).await.1["kept"], json!(0));

  let mut heard = said("the kettle is on", Some(speaker(None, Some(3), 1, 1)));

  heard["end"] = json!(40_000);

  let (_, first) = sent(&front, ROOM, &talk, &heard, &[]).await;
  let (status, again) = sent(&front, ROOM, &talk, &heard, &[]).await;

  assert_eq!((status, &again), (StatusCode::OK, &first));

  // The talk opened again, as after a restart, still knows it, says how far it was kept and is told its words.
  assert_eq!(opened(&front, ROOM).await.1["kept"], json!(40_000));

  let mut reopened = first.clone();

  reopened["lines"] = json!(["the kettle is on"]);
  assert_eq!(sent(&front, ROOM, &talk, &heard, &[]).await.1, reopened);
  assert_eq!(first["unknown"], json!(3), "{first}");
  assert_eq!(lines(&scratch).await, ["the kettle is on|live"]);
  assert_eq!(front.standing.waking.woken().len(), 1);
}

#[tokio::test]
async fn a_sound_posted_or_heard_again_stands_once() {
  let (scratch, front) = front().await;
  let talk = format!("{ROOM}-0");
  let sound = |id: i64, start: u64, name: &str| {
    json!({ "type": "sound", "id": id, "start": start, "end": start + 16_000,
      "sounds": [{ "name": name, "code": "dog", "score": 0.5 }] })
    .to_string()
  };
  let post = async |sound: String| posted(&front, ROOM, "live-sounds", &talk, &[("sound", &sound)]).await.1;

  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);

  let first = post(sound(numbered(), 0, "Dog")).await;

  // Heard again from the same sound by a new hearing, under a number of its own.
  assert_eq!(post(sound(numbered(), 800, "Dog")).await, first);
  // Another sound over the same span is one of its own, and so is the same sound later on.
  assert_ne!(post(sound(numbered(), 0, "Knock")).await, first);
  assert_ne!(post(sound(numbered(), 64_000, "Dog")).await, first);
  assert_eq!(
    lines(&scratch).await,
    ["sound: Dog|live-sound", "sound: Knock|live-sound", "sound: Dog|live-sound"]
  );
}

#[tokio::test]
async fn silence_and_passing_words_leave_nothing() {
  let (scratch, front) = front().await;

  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);

  for text in ["  ", "Mhm, yeah."] {
    let (status, answer) =
      sent(&front, ROOM, &format!("{ROOM}-0"), &said(text, None), &[("passing", "mhm,yeah")]).await;

    assert_eq!((status, &answer["messageId"]), (StatusCode::OK, &Value::Null), "{answer}");
  }

  assert!(lines(&scratch).await.is_empty());
  assert!(front.standing.waking.woken().is_empty());
}

#[tokio::test]
async fn a_part_not_made_out_is_kept_with_its_recording_and_told_as_a_note_alone() {
  let (scratch, front) = front().await;
  let mut heard = said("", None);

  heard["wordsSure"] = json!(false);
  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);

  let fields = [("passing", "mhm"), ("agreements", "yeah")];
  let (status, answer) = sent(&front, ROOM, &format!("{ROOM}-0"), &heard, &fields).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  let message = answer["messageId"].as_i64().expect("a kept part");
  let kept = scratch
    .texts(
      r#"SELECT concat_ws('|', "voice_state", COALESCE("transcript", '-'), "voice_seconds"::text,
           (SELECT count(*) FROM "collected_items" "c" WHERE "c"."chat_id" = "m"."chat_id"
              AND "c"."message_id" = "m"."message_id" AND "c"."kind" = 'audio')::text)
         FROM "messages" "m" WHERE "chat_id" = -600"#,
    )
    .await;

  assert_eq!(kept, ["unsure|-|2.1|1"]);
  assert_eq!(front.standing.waking.woken().len(), 1);
  assert!(front.standing.hearing.asked.lock().unwrap().is_empty(), "a part is not heard again");
  assert_eq!(front.receiver().live_talks().floor_in(ROOM, AGENT).unwrap().floor.parts(), 1);

  let line = session_line(&front, message).await;

  assert!(line.ends_with(&format!(":\n{}", CHAT_ROUND.shape.voice_unsure)), "{line:?}");
}

#[tokio::test]
async fn a_second_part_in_a_row_not_made_out_is_told_so() {
  let (scratch, front) = front().await;
  let unheard = || {
    let mut heard = said("", None);

    heard["wordsSure"] = json!(false);
    heard
  };
  let ends = async |message: i64, note: &str| {
    let line = session_line(&front, message).await;

    assert!(line.ends_with(&format!(":\n{note}")), "{line:?}");
  };
  let plain = &CHAT_ROUND.shape.voice_unsure;
  let again = &CHAT_ROUND.shape.voice_unsure_again;
  let first = part(&front, ROOM, unheard()).await;

  // The agent answered it, so the next one wakes it again.
  agent_line(&scratch, 500, now_ms()).await;

  let second = part(&front, ROOM, unheard()).await;

  ends(first, plain).await;
  ends(second, again).await;

  // What a held line or a refused one shows the agent is the same note.
  let floor = front.receiver().live_talks().floor_in(ROOM, AGENT).unwrap().floor.latest();

  assert_eq!(floor, Some((second, again.clone())));

  part(&front, ROOM, said("the kettle is on", None)).await;

  let after = part(&front, ROOM, unheard()).await;

  ends(after, plain).await;
  assert_eq!(lines(&scratch).await.len(), 5);
}

// A line of the agent's in the room, sent at `sent_at`.
async fn agent_line(scratch: &Scratch, message: i64, sent_at: i64) {
  scratch.message(ROOM, message, -91).await;
  scratch
    .run(
      r#"UPDATE "messages" SET "agent_name" = $1, "sent_at" = $2 WHERE "chat_id" = $3 AND "message_id" = $4"#,
      vec![AGENT.into(), sent_at.into(), ROOM.into(), message.into()],
    )
    .await;
}

#[tokio::test]
async fn a_line_of_a_live_talk_answers_which_talk_it_was_and_a_typed_line_none() {
  let (scratch, front) = front().await;
  let spoken = part(&front, ROOM, said("the kettle is on", None)).await;
  let sound = heard_sound(&front, &["Knock"]).await;

  // An agent's lines keep no talk's name: one heard sounding and one taken back.
  let at = now_ms();

  for message in [500, 501, 502] {
    agent_line(&scratch, message, at).await;
  }

  live::keep_said(scratch.db(), ROOM, 500, at + 5, &json!({ "spokeAt": at }))
    .await
    .unwrap();
  live::keep_taken_back(scratch.db(), ROOM, &[501]).await.unwrap();

  let talk = json!(format!("{ROOM}-0"));

  for message in [spoken, sound, 500, 501] {
    assert_eq!(shape(&front, message).await["talk"], talk, "{message}");
  }

  assert_eq!(shape(&front, 502).await["talk"], Value::Null);

  assert!(
    let_go(&front, ROOM, json!({ "account": OWNERS_ACCOUNT, "since": 0 }))
      .await
      .is_success()
  );

  let body = json!({ "account": OWNERS_ACCOUNT, "name": "Someone", "since": 1 });

  assert_eq!(post(&front, &format!("/rooms/{ROOM}/live-talks"), body).await.0, StatusCode::OK);
  agent_line(&scratch, 503, now_ms()).await;
  live::keep_taken_back(scratch.db(), ROOM, &[503]).await.unwrap();

  assert_eq!(shape(&front, 503).await["talk"], json!(format!("{ROOM}-1")));
  assert_eq!(shape(&front, 501).await["talk"], talk);
}

#[tokio::test]
async fn a_talk_is_answered_with_the_last_three_lines_its_agent_said_in_the_room() {
  let (scratch, front) = front().await;
  let words = async |room: i64, message: i64, text: &str| {
    scratch
      .run(
        r#"UPDATE "messages" SET "text" = $1, "agent_name" = $2 WHERE "chat_id" = $3 AND "message_id" = $4"#,
        vec![text.into(), AGENT.into(), room.into(), message.into()],
      )
      .await;
  };
  let long = "…".repeat(201);
  let marked = format!("{} third", ROADS.marks.voice);

  for (message, text) in
    [(11, "first"), (12, "second"), (13, marked.as_str()), (14, long.as_str()), (15, "gone")]
  {
    agent_line(&scratch, message, now_ms() - 100 + message).await;
    words(ROOM, message, text).await;
  }

  scratch
    .run(r#"UPDATE "messages" SET "voice_state" = 'made' WHERE "message_id" = 13"#, vec![])
    .await;
  scratch
    .run(r#"UPDATE "messages" SET "deleted_at" = 1 WHERE "message_id" = 15"#, vec![])
    .await;
  scratch.message(ROOM, 16, 7).await;
  scratch.message(OTHER, 17, -91).await;
  words(OTHER, 17, "elsewhere").await;
  // Later than every line that counts, so only whose they are leaves them out.
  scratch
    .run(
      r#"UPDATE "messages" SET "sent_at" = $1 WHERE "message_id" IN (16, 17)"#,
      vec![now_ms().into()],
    )
    .await;

  let lately = json!(["second", "third", "…".repeat(200)]);
  let (status, answer) = opened(&front, ROOM).await;

  assert_eq!((status, &answer["lines"]), (StatusCode::OK, &lately), "{answer}");

  let talk = format!("{ROOM}-0");

  for text in ["a new part", " "] {
    let (status, answer) = sent(&front, ROOM, &talk, &said(text, None), &[]).await;

    assert_eq!((status, &answer["lines"]), (StatusCode::OK, &lately), "{answer}");
  }

  // An earlier line heard sounding is the last said, told again alike.
  let resounded = json!(["third", "…".repeat(200), "second"]);

  for _ in 0..2 {
    let path = format!("/rooms/{ROOM}/live-lines/12/sounded");
    let (status, answer) = put(&front, &path, json!({ "talk": talk })).await;

    assert_eq!((status, &answer["lines"]), (StatusCode::OK, &resounded), "{answer}");
  }
}

#[tokio::test]
async fn a_talk_is_told_first_what_its_speaker_was_last_heard_saying() {
  let (scratch, front) = front().await;

  for message in [11, 12, 13] {
    agent_line(&scratch, message, now_ms() - 100 + message).await;
  }

  let own = part(&front, ROOM, said("said here", None)).await;
  let mut unsure = said("unsure", None);

  unsure["languageSure"] = json!(false);
  part(&front, ROOM, unsure).await;

  let mut unclear = said("unclear", None);

  unclear["languageClear"] = json!(false);
  part(&front, ROOM, unclear).await;

  scratch.message(OTHER, 17, 0).await;
  scratch
    .run(
      r#"UPDATE "messages" SET "kind" = 'live', "transcript" = 'said elsewhere', "sent_at" = $1,
           "sender_id" = (SELECT "sender_id" FROM "messages" WHERE "chat_id" = $2 AND "message_id" = $3)
         WHERE "chat_id" = $4 AND "message_id" = 17"#,
      vec![(now_ms() + 1000).into(), ROOM.into(), own.into(), OTHER.into()],
    )
    .await;

  scratch.message(ROOM, 18, 0).await;
  scratch
    .run(
      r#"UPDATE "messages" SET "kind" = 'live', "transcript" = 'a guest''s', "heard_speaker" = 'Jun', "sent_at" = $1,
           "sender_id" = (SELECT "sender_id" FROM "messages" WHERE "chat_id" = $2 AND "message_id" = $3)
         WHERE "chat_id" = $2 AND "message_id" = 18"#,
      vec![(now_ms() + 1000).into(), ROOM.into(), own.into()],
    )
    .await;

  let (status, answer) = opened(&front, ROOM).await;

  assert_eq!(
    (status, &answer["lines"]),
    (StatusCode::OK, &json!(["said here", "words", "words"])),
    "{answer}"
  );

  scratch
    .run(r#"UPDATE "messages" SET "deleted_at" = 1 WHERE "message_id" = $1"#, vec![own.into()])
    .await;

  let (status, answer) = opened(&front, ROOM).await;

  assert_eq!(answer["lines"], json!(["said elsewhere", "words", "words"]), "{status} {answer}");
}

#[tokio::test]
async fn a_voice_fault_is_taken_of_a_line_of_the_held_talk_and_kept_once_for_each_code() {
  let (scratch, front) = front().await;
  let faulted = async |message: i64, code: &str| {
    let path = format!("/rooms/{ROOM}/live-lines/{message}/voice-faults");

    put(&front, &path, json!({ "talk": format!("{ROOM}-0"), "code": code })).await.0
  };

  agent_line(&scratch, 11, now_ms() - 1).await;
  assert_eq!(faulted(11, "broken").await, StatusCode::NOT_FOUND, "no talk is held");
  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);
  assert_eq!(faulted(11, "broken").await, StatusCode::NOT_FOUND, "said before the talk");

  agent_line(&scratch, 12, now_ms()).await;
  scratch.message(ROOM, 13, 7).await;
  assert_eq!(faulted(13, "broken").await, StatusCode::NOT_FOUND, "a person's line");
  assert_eq!(faulted(12, "muffled").await, StatusCode::BAD_REQUEST);

  // A reconnect keeps the talk's first opening.
  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);

  for code in ["broken", "broken", "dry"] {
    assert_eq!(faulted(12, code).await, StatusCode::OK);
  }

  assert_eq!(traces(&scratch).await, ["voice-fault|broken|12|{}", "voice-fault|dry|12|{}"]);

  // A gap is kept once for each place of it, with what the engine can tell of the wait, if anything.
  let speech = briefed_line(&front, 12).await;
  let gapped = async |at_ms: u64| {
    let path = format!("/rooms/{ROOM}/live-lines/12/voice-faults");
    let gap = json!({ "atMs": at_ms, "gapMs": 80, "bytes": 4_000, "waitMs": 900 });

    put(&front, &path, json!({ "talk": format!("{ROOM}-0"), "code": "dry", "gap": gap }))
      .await
      .0
  };

  assert_eq!(gapped(100).await, StatusCode::OK, "the engine knows of no such piece");
  assert_eq!(gapped(100).await, StatusCode::OK);
  *front.standing.voice.waits.lock().unwrap() = Some(PieceWait {
    engine_wait_ms: 700,
    node_wait_ms: None,
  });
  assert_eq!(gapped(700).await, StatusCode::OK);
  assert_eq!(faulted(12, "concealed").await, StatusCode::OK);

  let kept = traces(&scratch).await;

  assert_eq!(
    kept[2..],
    [
      r#"voice-fault|dry|12|{"atMs":100,"gapMs":80,"listenerWaitMs":900}"#,
      r#"voice-fault|dry|12|{"atMs":700,"engineWaitMs":700,"gapMs":80,"listenerWaitMs":900}"#,
      "voice-fault|concealed|12|{}",
    ]
  );
  assert_eq!(front.standing.voice.asked_waits.lock().unwrap().last(), Some(&(speech, 4_000)));
}

#[tokio::test]
async fn only_the_held_talk_of_the_speakers_own_room_takes_a_part() {
  let (scratch, front) = front().await;
  let talk = format!("{ROOM}-0");

  kept_private_to(&front.receiver(), OTHER, OWNERS_ACCOUNT + 1).await;
  assert_ne!(opened(&front, OTHER).await.0, StatusCode::OK);
  assert_eq!(sent(&front, ROOM, &talk, &said("unopened", None), &[]).await.1["code"], "no-talk");
  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);

  // Another room's talk is named in vain, and another account lets go of nothing.
  let (status, _) = sent(&front, OTHER, &talk, &said("elsewhere", None), &[]).await;

  assert_ne!(status, StatusCode::OK);
  assert_eq!(
    sent(&front, ROOM, &talk, &said("another's", None), &[("account", "99")]).await.0,
    StatusCode::OK,
    "the talk's own account speaks its parts"
  );
  deleted(&front, ROOM, OWNERS_ACCOUNT + 1, 0).await;
  assert_eq!(sent(&front, ROOM, &talk, &said("still held", None), &[]).await.0, StatusCode::OK);
  assert_eq!(deleted(&front, ROOM, OWNERS_ACCOUNT, 0).await, StatusCode::OK);
  assert_eq!(sent(&front, ROOM, &talk, &said("let go", None), &[]).await.1["code"], "no-talk");
  assert_eq!(lines(&scratch).await, ["another's|live", "still held|live"]);
}

#[tokio::test]
async fn a_recognised_voice_is_learned_at_once_and_an_unknown_one_only_when_claimed() {
  let (scratch, front) = front().await;
  let owner = OWNERS_ACCOUNT.to_string();

  another_account(&scratch).await;

  let unknown = part(&front, ROOM, said("first", Some(speaker(None, Some(1), 1, 1)))).await;

  part(&front, ROOM, said("second", Some(speaker(Some("7"), None, 2, 2)))).await;
  until("the recognised voice learned", || !learned(&front).is_empty()).await;
  tokio::time::sleep(Duration::from_millis(20)).await;

  assert_eq!(learned(&front), [("7".to_owned(), vec![2], false)]);
  assert_eq!(shown(&scratch).await.iter().filter(|row| row.ends_with("|Someone|Mina|-")).count(), 1);
  assert!(session_line(&front, unknown).await.contains(": first\nunknown voice 1"));

  let (status, answer) = claim(&front, unknown, None).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  assert_eq!(learned(&front)[1], (owner.clone(), vec![1], true));
  assert_eq!(links(&scratch).await, [format!("{owner}|{owner}|{AGENT}")]);
}

#[tokio::test]
async fn a_talk_answers_the_agents_call_names_then_the_known_voices_names() {
  let (scratch, front) = front().await;
  let (_, talk) = opened(&front, ROOM).await;

  // The account has no shown name yet, so its own voice gives nothing to hear.
  assert_eq!(talk["names"], json!(["Agent A", AGENT]));

  another_account(&scratch).await;

  let message = part(&front, ROOM, said("one", Some(speaker(None, Some(1), 1, 1)))).await;

  assert_eq!(claim(&front, message, Some("Jun")).await.0, StatusCode::OK);
  assert_eq!(opened(&front, ROOM).await.1["names"], json!(["Agent A", AGENT, "Jun"]));

  *front.standing.agency.unlisted.lock().unwrap() = true;
  front.standing.receiver.forget_agents();

  let (status, talk) = opened(&front, ROOM).await;

  assert_eq!(status, StatusCode::OK, "{talk}");
  assert_eq!(talk["names"], json!(["Jun"]));
}

#[tokio::test]
async fn a_talk_outside_its_room_never_listens_for_a_supervisor_of_one_room() {
  let (_scratch, front) = front().await;
  let mut bound = registration("agent-b", "Agent B", vec!["bee"], None);

  bound.row.insert("boundRoom".to_owned(), json!(OTHER));
  front
    .standing
    .agency
    .registering(vec![registration(AGENT, "Agent A", vec![AGENT], None), bound]);
  front.standing.receiver.forget_agents();

  let (status, talk) = opened(&front, ROOM).await;

  assert_eq!(status, StatusCode::OK, "{talk}");
  assert_eq!(talk["names"], json!(["Agent A", AGENT]));
}

// The room's lines in order, each as the speaker and the unrecognised number it carries.
async fn labels(scratch: &Scratch) -> Vec<String> {
  scratch
    .texts(
      r#"SELECT concat_ws('|', COALESCE("heard_speaker", '-'), COALESCE("heard_unknown"::text, '-'))
         FROM "messages" WHERE "chat_id" = -600 AND "transcript" IS NOT NULL ORDER BY "message_id" DESC"#,
    )
    .await
}

#[tokio::test]
async fn every_voice_is_labelled_the_accounts_own_and_one_not_yet_told_apart_included() {
  let (scratch, front) = front().await;
  let owner = OWNERS_ACCOUNT.to_string();
  let (status, talk) = opened(&front, ROOM).await;

  assert_eq!(status, StatusCode::OK, "{talk}");

  let name = bmo_receiver::chat::voices::name_of(&front.receiver(), OWNERS_ACCOUNT).await;

  assert_eq!(talk["voices"], json!([{ "key": owner, "name": name }]));

  let mut telling = speaker(None, Some(2), 2, 3);

  telling["settled"] = json!(false);

  let mut unsure = speaker(Some(&owner), None, 1, 1);

  unsure["sure"] = json!(false);

  let mut messages = vec![];
  let mut answers = vec![];

  for heard in [unsure, speaker(None, Some(1), 3, 2), telling, speaker(Some(&owner), None, 1, 4)] {
    let (status, answer) = sent(&front, ROOM, &format!("{ROOM}-0"), &said("words", Some(heard)), &[]).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    messages.push(answer["messageId"].as_i64().unwrap());
    answers.push((answer["speaker"].clone(), answer["unknown"].clone()));
  }

  assert_eq!(answers[0], (json!(name), Value::Null));
  assert_eq!(answers[1], (Value::Null, json!(1)));
  assert_eq!(
    labels(&scratch).await,
    [format!("{name}|-"), "-|1".to_owned(), "-|2".to_owned(), format!("{name}|-")]
  );
  assert!(session_line(&front, messages[0]).await.contains(&format!("voice sounds like {name};")));
  assert!(session_line(&front, messages[1]).await.contains("\nunknown voice 1"));
  assert!(session_line(&front, messages[2]).await.contains("\nvoice 2, still being told apart"));

  // A line kept before the engine told whether it was done is not said to be still told apart.
  scratch
    .run(
      r#"UPDATE "messages" SET "live" = '{"afterMs":null,"more":false,"cut":null}' WHERE "message_id" = $1"#,
      vec![messages[2].into()],
    )
    .await;
  assert!(session_line(&front, messages[2]).await.contains("\nunknown voice 2"));

  // Only the utterance the engine was sure of goes into the print.
  until("the sure voice learned", || !learned(&front).is_empty()).await;
  assert_eq!(learned(&front), [(owner, vec![4], false)]);
}

#[tokio::test]
async fn a_name_learned_later_is_put_on_the_earlier_lines_of_that_voice_alone() {
  let (scratch, front) = front().await;

  another_account(&scratch).await;
  part(&front, ROOM, said("one", Some(speaker(None, Some(1), 1, 1)))).await;

  let other = part(&front, ROOM, said("other", Some(speaker(None, Some(2), 2, 2)))).await;

  part(&front, ROOM, said("two", Some(speaker(Some("7"), None, 1, 3)))).await;
  // The earlier line is named after the part is answered.
  tokio::time::timeout(Duration::from_secs(20), async {
    while labels(&scratch).await != ["Mina|-", "-|2", "Mina|-"] {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  })
  .await
  .expect("the earlier line named");

  assert_eq!(claim(&front, other, Some("Jun")).await.0, StatusCode::OK);
  assert_eq!(labels(&scratch).await, ["Mina|-", "Jun|-", "Mina|-"]);
}

#[tokio::test]
async fn a_voice_recognised_by_a_later_part_is_claimed_as_nobody_elses() {
  let (scratch, front) = front().await;

  another_account(&scratch).await;

  let early = part(&front, ROOM, said("one", Some(speaker(None, Some(1), 1, 1)))).await;

  part(&front, ROOM, said("two", Some(speaker(Some("7"), None, 1, 2)))).await;
  assert_eq!(claim(&front, early, None).await.1["code"], "not-saved");
  assert!(links(&scratch).await.is_empty());
}

#[tokio::test]
async fn a_talk_numbered_afresh_joins_no_voice_to_the_one_that_held_its_number() {
  let (scratch, front) = front().await;
  let owner = OWNERS_ACCOUNT.to_string();

  another_account(&scratch).await;
  let before = part(&front, ROOM, said("before", Some(speaker(None, Some(2), 1, 1)))).await;

  let after = part(&front, ROOM, said("after", Some(speaker(None, Some(1), 1, 2)))).await;

  assert_eq!(claim(&front, after, None).await.0, StatusCode::OK);
  assert_eq!(learned(&front), [(owner, vec![2], true)]);
  assert_eq!(labels(&scratch).await[0], "-|2");

  // The voice from before is still claimed with what it said.
  front.standing.voice.learnings.lock().unwrap().clear();
  assert_eq!(claim(&front, before, Some("Jun")).await.0, StatusCode::OK);
  assert_eq!(learned(&front)[0].1, [1]);
}

#[tokio::test]
async fn a_claim_is_taken_from_the_parts_own_supervisor_in_its_own_round_alone() {
  let (scratch, front) = front().await;
  let message = part(&front, ROOM, said("this is me", Some(speaker(None, Some(1), 1, 1)))).await;

  assert_eq!(claim(&front, message + 100, None).await.1["code"], "no-part");
  assert_eq!(claim_as(&front, "agent-b", message, None).await.1["code"], "not-their-part");
  front.standing.taken.standing_idle();
  assert_eq!(claim(&front, message, None).await.1["code"], "not-own-round");
  assert!(learned(&front).is_empty());
  assert!(links(&scratch).await.is_empty());
}

#[tokio::test]
async fn the_accounts_claim_learns_all_its_voice_said_and_links_it() {
  let (scratch, front) = front().await;
  let owner = OWNERS_ACCOUNT.to_string();

  part(&front, ROOM, said("one", Some(speaker(None, Some(1), 1, 1)))).await;
  part(&front, ROOM, said("other", Some(speaker(None, Some(2), 2, 2)))).await;

  let last = part(&front, ROOM, said("two", Some(speaker(None, Some(1), 1, 3)))).await;

  // The talk's own name of the account is no other person.
  assert_eq!(claim(&front, last, Some("Someone")).await.0, StatusCode::OK);
  assert_eq!(learned(&front), [(owner.clone(), vec![1, 3], true)]);
  assert_eq!(links(&scratch).await, [format!("{owner}|{owner}|{AGENT}")]);

  let person = bmo_receiver::accounts::identity(front.receiver().db(), OWNERS_ACCOUNT).await.unwrap();
  let written = front.standing.brain.voice_links.lock().unwrap().clone();

  assert_eq!(written.len(), 1);
  assert_eq!(
    (&written[0].0, &written[0].1, &written[0].2),
    (&AGENT.to_owned(), &person.to_string(), &owner)
  );
  assert!(front.standing.brain.voice_names.lock().unwrap().is_empty());

  // A number the engine let go costs the older words alone.
  front.standing.voice.learnings.lock().unwrap().clear();
  front.standing.voice.letting_go.store(true, Ordering::SeqCst);
  assert_eq!(claim(&front, last, None).await.0, StatusCode::OK);
  assert_eq!(learned(&front), [(owner.clone(), vec![1, 3], true), (owner, vec![3], true)]);
}

#[tokio::test]
async fn a_named_claim_makes_a_person_of_their_own_and_another_persons_voice_is_never_taken() {
  let (scratch, front) = front().await;

  another_account(&scratch).await;

  // A voice recognised as another account's is claimed neither by this account nor under a name.
  let theirs = part(&front, ROOM, said("not yours", Some(speaker(Some("7"), None, 1, 1)))).await;

  until("the recognised voice learned", || !learned(&front).is_empty()).await;
  front.standing.voice.learnings.lock().unwrap().clear();

  for name in [None, Some("Jun")] {
    assert_eq!(claim(&front, theirs, name).await.1["code"], "not-saved");
  }

  assert!(learned(&front).is_empty());
  assert!(links(&scratch).await.is_empty());

  let message = part(&front, ROOM, said("it is Jun", Some(speaker(None, Some(1), 2, 3)))).await;

  assert_eq!(claim(&front, message, Some("Jun")).await.0, StatusCode::OK);

  let taught = learned(&front);
  let key = taught[0].0.clone();
  let sender = key.strip_prefix("sender:").expect("a guest's key");

  assert_eq!(taught, [(key.clone(), vec![3], true)]);
  assert_eq!(links(&scratch).await, [format!("{key}|{OWNERS_ACCOUNT}|{AGENT}")]);
  assert_eq!(
    *front.standing.brain.voice_names.lock().unwrap(),
    [(sender.to_owned(), "Jun".to_owned())]
  );
  assert_eq!(front.standing.brain.voice_links.lock().unwrap()[0].1, sender);

  // From then on the guest is shown by name.
  let shown_as = part(&front, ROOM, said("again", Some(speaker(Some(&key), None, 3, 4)))).await;

  assert!(session_line(&front, shown_as).await.contains("Jun"));
}

#[tokio::test]
async fn an_accounts_saved_voices_are_listed_and_deleted_with_their_brain_links() {
  let (scratch, front) = front().await;
  let owner = OWNERS_ACCOUNT.to_string();
  let message = part(&front, ROOM, said("something said", Some(speaker(None, Some(1), 1, 1)))).await;

  assert_eq!(claim(&front, message, Some("Jun")).await.0, StatusCode::OK);

  let guest = learned(&front)[0].0.clone();
  let keeping = |key: &str, seconds: f64| {
    front.standing.voice.prints.lock().unwrap().insert(key.to_owned(), (seconds, 7));
  };
  let listed = format!("/accounts/{owner}/voices");
  let named = |answer: Value| -> Vec<(String, String)> {
    answer["voices"]
      .as_array()
      .unwrap()
      .iter()
      .map(|voice| (voice["key"].as_str().unwrap().to_owned(), voice["name"].as_str().unwrap().to_owned()))
      .collect()
  };

  keeping(&guest, 2.5);
  // The account's own print stands in the list with no claim of it on record.
  keeping(&owner, 30.0);
  keeping("7", 9.0);

  let (status, answer) = get(&front, &listed).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  assert_eq!(
    answer["voices"][1],
    json!({ "key": guest, "name": "Jun", "seconds": 2.5, "consentedAt": 7 })
  );
  assert_eq!(named(answer).iter().map(|(key, _)| key).collect::<Vec<_>>(), [&owner, &guest]);

  // Another account's voice is neither listed nor deleted here.
  for path in [format!("{listed}/7"), format!("/accounts/7/voices/{guest}")] {
    assert_eq!(remove(&front, &path).await.0, StatusCode::NOT_FOUND, "{path}");
  }

  assert!(front.standing.brain.voice_unlinks.lock().unwrap().is_empty());
  assert_eq!(remove(&front, &format!("{listed}/{guest}")).await.0, StatusCode::NO_CONTENT);
  assert_eq!(*front.standing.brain.voice_unlinks.lock().unwrap(), [(AGENT.to_owned(), guest.clone())]);
  assert!(links(&scratch).await.is_empty());
  assert_eq!(remove(&front, &format!("{listed}/{owner}")).await.0, StatusCode::NO_CONTENT);
  assert!(named(get(&front, &listed).await.1).is_empty());
  assert_eq!(remove(&front, &format!("{listed}/{owner}")).await.0, StatusCode::NOT_FOUND);
  assert_eq!(front.standing.voice.prints.lock().unwrap().keys().collect::<Vec<_>>(), ["7"]);
}

async fn sent_at(front: &Front, message: i64) -> i64 {
  rows::message(front.receiver().db(), ROOM, message, "record")
    .await
    .unwrap()
    .unwrap()
    .sent_at
}

#[tokio::test]
async fn a_part_is_timed_by_its_sound_and_read_by_when_it_was_written() {
  let (_scratch, front) = front().await;
  let receiver = front.receiver();
  let db = receiver.db();
  let first = part(&front, ROOM, said("one", None)).await;

  rows::set_last_read(db, ROOM, first).await.unwrap();

  let mut heard = said("two", None);

  heard["beganMs"] = json!(60_000);
  heard["quietMs"] = json!(50_000);

  let before = now_ms();
  let (status, answer) = sent(&front, ROOM, &format!("{ROOM}-0"), &heard, &[("lag", "2000")]).await;
  let after = now_ms();

  assert_eq!(status, StatusCode::OK, "{answer}");

  let second = answer["messageId"].as_i64().unwrap();
  let began = sent_at(&front, second).await;

  assert!((before - 62_000..=after - 62_000).contains(&began), "{began}");

  let line = rows::message(db, ROOM, second, "record").await.unwrap().unwrap();

  assert_eq!(live::asked_at(db, std::slice::from_ref(&line)).await, Some(began + 10_000));

  // Earlier in time than the line read, and still unread; once it is the mark, neither reads as new.
  assert!(!rows::is_read(db, ROOM, second).await.unwrap());

  let unread = rows::messages_after(db, ROOM, first, "record").await.unwrap();

  assert_eq!(unread.iter().map(|one| one.message_id).collect::<Vec<_>>(), [second]);

  let mark = rows::mark_of(db, ROOM, None).await.unwrap().unwrap();

  assert_eq!(mark, second);
  assert!(rows::messages_after(db, ROOM, mark, "record").await.unwrap().is_empty());
}

#[tokio::test]
async fn a_sound_over_before_the_speech_and_told_after_it_waits_for_the_next_part() {
  let (_scratch, front) = front().await;

  part(&front, ROOM, said("one", None)).await;

  let sound = json!({ "sounds": [{ "name": "Knock", "code": "knock", "score": 0.5 }], "beganMs": 31_000, "quietMs": 30_000 });
  let (status, answer) =
    posted(&front, ROOM, "live-sounds", &format!("{ROOM}-0"), &[("sound", &sound.to_string())]).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  assert_eq!(front.standing.waking.woken().len(), 1, "the part alone woke the room");

  let next = part(&front, ROOM, said("two", None)).await;

  assert!(session_line(&front, next).await.contains("sound heard before it: Knock"));
}

#[tokio::test]
async fn a_bare_call_followed_by_quiet_is_kept_as_finished() {
  let (_scratch, front) = front().await;

  for (text, speaks_on, finished) in [
    (format!("{AGENT}."), Some(false), true),
    ("Mina.".to_owned(), Some(false), false),
    (format!("{AGENT},"), Some(true), false),
    (format!("{AGENT} and"), Some(false), false),
    (format!("{AGENT}."), None, false),
  ] {
    let mut heard = said(&text, None);

    heard["more"] = json!(true);

    if let Some(speaks_on) = speaks_on {
      heard["speaksOn"] = json!(speaks_on);
    }

    let message = part(&front, ROOM, heard).await;
    let line = session_line(&front, message).await;

    assert_eq!(!line.contains("[more]"), finished, "{text} {speaks_on:?}: {line}");
  }
}

#[tokio::test]
async fn words_filed_after_the_answer_wait_for_the_report_their_own_answer_is_in() {
  let (scratch, front) = front().await;
  let receiver = front.receiver();
  let start = now_ms();
  let line = async |id: i64, at: i64, words: &str, agent: Option<&str>, live: Option<&str>| {
    scratch
      .run(
        r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "agent_name", "kind", "live")
           VALUES ($1, $2, 1, 'Someone', $3, $4, $5, $6, $7)"#,
        vec![
          ROOM.into(),
          id.into(),
          (start + at).into(),
          words.into(),
          agent.into(),
          live.map(|_| "live").into(),
          live.into(),
        ],
      )
      .await;
  };
  let gathered = async || {
    talk_report::report(&receiver, ROOM, AGENT, Sending::Gather).await.unwrap();

    scratch
      .texts(r#"SELECT "text" FROM "instructions" WHERE "delivered_at" IS NULL"#)
      .await
      .join("\n")
  };
  let part = r#"{"more":false,"cut":null,"afterMs":null}"#;

  line(1, 0, "the first question", None, None).await;
  line(2, 100, "the first answer", Some(AGENT), None).await;
  line(3, 101, "words not answered yet", None, Some(part)).await;
  line(4, 99, "words told late", None, Some(part)).await;

  let first = gathered().await;

  assert!(first.contains("the first answer"), "{first}");
  assert!(!first.contains("not answered yet") && !first.contains("told late"), "{first}");
  scratch.run(r#"UPDATE "instructions" SET "delivered_at" = 1"#, vec![]).await;
  line(5, 200, "the second answer", Some(AGENT), None).await;

  let second = gathered().await;

  assert_eq!(second.matches("words not answered yet").count(), 1, "{second}");
  assert_eq!(second.matches("words told late").count(), 1, "{second}");
  assert!(!second.contains("the first question"), "{second}");
}

// The live line was written after the typed one and timed before it, and both are read.
#[tokio::test]
async fn folding_a_read_copy_leaves_a_live_line_read() {
  let (scratch, _front) = front().await;
  let db = scratch.db();

  for (number, at, via, live) in
    [(1, 5000, "record", None), (2, 2000, "record", Some("{}")), (3, 6000, "road-a", None)]
  {
    scratch
      .run(
        r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via", "live")
           VALUES ($1, $2, 55, 'Mina', $3, 'words', $4, $5)"#,
        vec![ROOM.into(), number.into(), at.into(), via.into(), live.into()],
      )
      .await;
  }

  scratch
    .run(
      r#"INSERT INTO "room_deliveries" ("chat_id", "message_id", "provider", "provider_message_id", "delivered_at")
         VALUES ($1, 1, 'road-a', 3, 6000)"#,
      vec![ROOM.into()],
    )
    .await;
  scratch
    .run(
      r#"INSERT INTO "chat_reads" ("chat_id", "last_read_message_id") VALUES ($1, 3)"#,
      vec![ROOM.into()],
    )
    .await;

  assert!(providers::fold_copy(db, ROOM, "road-a", 3).await.unwrap());

  let read = format!(r#"SELECT "last_read_message_id"::text FROM "chat_reads" WHERE "chat_id" = {ROOM}"#);

  assert_eq!(scratch.texts(&read).await, ["2"]);
}

// A sound of that name whose place is `at`, a sample of all the talk's sound, its message's number.
async fn sound_at(front: &Front, name: &str, at: u64) -> i64 {
  let sound = json!({
    "type": "sound", "id": numbered(), "sounds": [{ "name": name, "code": "knock", "score": 0.5 }],
    "from": 20_000, "to": 68_000, "at": at - 400_000, "start": 420_000, "end": 468_000,
    "beganMs": 5_000, "atMs": 1_000,
  })
  .to_string();
  let (status, answer) =
    posted(front, ROOM, "live-sounds", &format!("{ROOM}-0"), &[("sound", &sound)]).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  answer["messageId"].as_i64().expect("a kept sound")
}

async fn shape(front: &Front, message: i64) -> Value {
  get(front, &format!("/rooms/{ROOM}/messages/{message}")).await.1
}

#[tokio::test]
async fn a_sound_stands_at_the_pause_of_its_part_whichever_of_the_two_came_first() {
  let (scratch, front) = front().await;
  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);

  let asked = now_ms();
  let early = sound_at(&front, "Knock", 467_000).await;
  let head = sound_at(&front, "Dog", 440_000).await;
  let outside = sound_at(&front, "Bell", 520_000).await;

  assert!(shape(&front, early).await["sentAt"].as_i64().unwrap() >= asked - 1_000);
  assert_eq!(shape(&front, early).await["within"], Value::Null);

  // Its sound begins at sample 436,000 of the talk's, its pause at 468,000.
  let mut heard = said(" One here. Two there.", None);

  heard["from"] = json!(16_000);
  heard["to"] = json!(80_000);
  heard["end"] = json!(500_000);
  heard["pauses"] = json!([{ "from": 48_000, "at": 11 }]);

  let (status, answer) = sent(&front, ROOM, &format!("{ROOM}-0"), &heard, &[]).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  let kept = answer["messageId"].as_i64().unwrap();
  let within = json!({ "messageId": kept, "at": 10 });
  let waited = tokio::time::timeout(Duration::from_secs(20), async {
    while shape(&front, early).await["within"] != within {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  })
  .await;

  assert!(waited.is_ok(), "the sound told before its part was never placed");

  let late = sound_at(&front, "Cough", 490_000).await;

  assert_eq!(shape(&front, head).await["within"], json!({ "messageId": kept, "at": 0 }));
  assert_eq!(shape(&front, late).await["within"], json!({ "messageId": kept, "at": 14 }));
  assert_eq!(shape(&front, outside).await["within"], Value::Null);
  assert_eq!(lines(&scratch).await.len(), 5);
}

#[test]
fn a_sounds_place_goes_by_the_words_times_else_by_the_pauses_and_the_characters() {
  let words = "go now then go";
  let marks = stand_in_marks(words);
  let timed = |heard_ms| live::place_in(words, &marks, &[], 4_000, heard_ms);

  // Before the first word, in the first half of the second, in its second half, the repeated word, past the last.
  assert_eq!([0, 1_200, 1_700, 3_200, 3_900].map(timed), [0, 3, 7, 12, 14]);

  let paused = |heard_ms| live::place_in("One. Two three.", &[], &[(2_000, 5)], 4_000, heard_ms);

  assert_eq!([2_150, 3_500, 100].map(paused), [5, 9, 0]);

  let bare = |heard_ms| live::place_in("one two three", &[], &[], 1_300, heard_ms);

  assert_eq!([0, 500, 1_299].map(bare), [0, 4, 13]);
  assert_eq!(live::place_in("abcdefgh", &[], &[], 800, 320), 3);
}

// A device's speech in the room's talk, under the voice's number.
async fn device_speech(front: &Front, voice: i64) -> i64 {
  let sound = json!({
    "type": "sound", "id": numbered(), "voice": voice, "from": 0, "to": 16_000, "start": 0, "end": 16_000,
    "sounds": [{ "name": "Background speech", "code": "speech", "score": 1 }],
  })
  .to_string();
  let talk = format!("{ROOM}-0");
  let (status, answer) = posted(front, ROOM, "live-sounds", &talk, &[("sound", &sound)]).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  answer["messageId"].as_i64().expect("a kept sound")
}

async fn restored(front: &Front, room: i64, message: i64, account: i64) -> (StatusCode, Value) {
  let path = format!("/rooms/{room}/live-sounds/{message}/spoken");

  put(front, &path, json!({ "account": account, "service": 7 })).await
}

fn hears(front: &Front, words: Option<&str>) {
  *front.standing.voice.words.lock().unwrap() = words.map(str::to_owned);
}

// Whether words of the room's talk are still being heard.
fn still_hearing(front: &Front) -> bool {
  let talk = front.receiver().live_talks().named(&format!("{ROOM}-0")).expect("a held talk");

  talk.floor.heard_out().now_or_never().is_none()
}

async fn speaking(front: &Front) {
  let body = json!({ "talk": format!("{ROOM}-0"), "on": true });

  assert_eq!(put(front, &format!("/rooms/{ROOM}/live-hearing"), body).await.0, StatusCode::OK);
}

#[tokio::test]
async fn a_devices_speech_wakes_nobody_ends_no_hearing_and_goes_under_no_part() {
  let (scratch, front) = front().await;

  part(&front, ROOM, said("one", None)).await;
  speaking(&front).await;

  // Two voices over one another are two sounds.
  assert_ne!(device_speech(&front, 2).await, device_speech(&front, 3).await);
  assert!(still_hearing(&front));
  assert_eq!(front.standing.waking.woken().len(), 1);
  assert_eq!(lines(&scratch).await.len(), 3);

  let next = part(&front, ROOM, said("two", None)).await;

  assert!(!session_line(&front, next).await.contains("sound heard"));
}

#[tokio::test]
async fn a_restored_sound_is_said_once_as_its_persons_words_and_wakes_the_room() {
  let (scratch, front) = front().await;

  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);

  let sound = device_speech(&front, 2).await;

  hears(&front, Some("turn it off"));
  speaking(&front).await;

  let (first, second) = tokio::join!(
    restored(&front, ROOM, sound, OWNERS_ACCOUNT),
    restored(&front, ROOM, sound, OWNERS_ACCOUNT)
  );

  assert_eq!(first.0, StatusCode::OK, "{}", first.1);
  assert_eq!(first, second);
  assert_eq!((&first.1["talk"], &first.1["voice"]), (&json!(format!("{ROOM}-0")), &json!(2)));
  assert_eq!(lines(&scratch).await, ["turn it off|live"]);
  assert_eq!(front.standing.waking.woken().len(), 1);
  assert_eq!(*front.standing.voice.hearings.lock().unwrap(), [(Some(7), OWNERS_ACCOUNT)]);
  assert!(still_hearing(&front), "words said now are not the ones restored");
}

#[tokio::test]
async fn a_sound_of_an_ended_talk_is_restored_under_its_sender() {
  let (scratch, front) = front().await;

  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);

  let sound = device_speech(&front, 2).await;

  assert_eq!(deleted(&front, ROOM, OWNERS_ACCOUNT, 0).await, StatusCode::OK);
  hears(&front, Some("turn it off"));

  let (status, answer) = restored(&front, ROOM, sound, OWNERS_ACCOUNT).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  assert_eq!(restored(&front, ROOM, sound, OWNERS_ACCOUNT).await.1, answer);
  assert_eq!(lines(&scratch).await, ["turn it off|live"]);
  assert_eq!(front.standing.waking.woken().len(), 1);
}

#[tokio::test]
async fn a_sound_stays_where_its_words_cannot_be_had_or_are_not_the_accounts() {
  let (scratch, front) = front().await;

  assert_eq!(opened(&front, ROOM).await.0, StatusCode::OK);

  let sound = device_speech(&front, 2).await;
  let knock = heard_sound(&front, &["Knock"]).await;
  let refused = async |room: i64, message: i64, account: i64| {
    let (status, answer) = restored(&front, room, message, account).await;

    (status, answer["code"].as_str().unwrap_or_default().to_owned())
  };

  another_account(&scratch).await;
  hears(&front, None);
  assert_eq!(refused(ROOM, sound, OWNERS_ACCOUNT).await.0, StatusCode::BAD_GATEWAY);
  hears(&front, Some(" "));
  assert_eq!(refused(ROOM, sound, OWNERS_ACCOUNT).await.1, "no-words");
  hears(&front, Some("turn it off"));
  assert_eq!(refused(ROOM, sound, 7).await.1, "not-own-sound");
  assert_eq!(refused(ROOM, knock, OWNERS_ACCOUNT).await.1, "no-sound");
  assert_eq!(refused(OTHER, sound, OWNERS_ACCOUNT).await.1, "no-sound");
  kept_private_to(&front.receiver(), OTHER, OWNERS_ACCOUNT + 1).await;
  assert_eq!(refused(OTHER, sound, OWNERS_ACCOUNT).await.1, "private-room");
  assert_eq!(
    lines(&scratch).await,
    ["sound: Background speech|live-sound", "sound: Knock|live-sound"]
  );
  assert!(front.standing.waking.woken().is_empty());
}

#[tokio::test]
async fn a_talks_hand_over_tells_no_devices_speech() {
  let (scratch, front) = front().await;
  let receiver = front.receiver();

  part(&front, ROOM, said("turn the light on", None)).await;
  device_speech(&front, 2).await;
  heard_sound(&front, &["Knock"]).await;
  talk_report::report(&receiver, ROOM, AGENT, Sending::End(&[])).await.unwrap();

  let told = scratch.texts(r#"SELECT "text" FROM "instructions""#).await.join("\n");

  assert!(told.contains("turn the light on") && told.contains("Knock"), "{told}");
  assert!(!told.contains("Background speech"), "{told}");
}

// Both words ask for the room's next number while its mark is held, so neither is kept before the other asks.
#[tokio::test]
async fn a_persons_words_kept_at_once_with_the_agents_stay_theirs_as_the_agents_are_taken_back() {
  let (scratch, front) = front().await;
  let (_, talk) = opened(&front, ROOM).await;
  let talk = talk["talk"].as_str().unwrap().to_owned();
  let held = scratch.db().begin().await.unwrap();
  held
    .execute_unprepared(
      r#"INSERT INTO "message_number_marks" ("chat_id", "lowest") VALUES (-600, 0)
         ON CONFLICT ("chat_id") DO UPDATE SET "lowest" = "message_number_marks"."lowest""#,
    )
    .await
    .unwrap();

  let line = KeptLine {
    chat_id: ROOM,
    text: "the agent's words",
    reply_to: None,
    sent: None,
    agent: Some(AGENT),
    voice: None,
    line: None,
    files_follow: false,
    aloud: false,
  };
  let receiver = front.receiver();
  let speech = receiver.speech();
  let heard = said("the person's words", None);
  let (person, agent, ()) = tokio::join!(
    sent(&front, ROOM, &talk, &heard, &[]),
    speech.kept_uncarried(&line, Carried::words(line.text)),
    async {
      blocked(&scratch, 2).await;
      held.commit().await.unwrap();
    },
  );

  assert_eq!(person.0, StatusCode::OK, "{}", person.1);
  let (person, agent) = (person.1["messageId"].as_i64().unwrap(), agent.unwrap().message_id);
  assert_ne!(person, agent);

  live::keep_taken_back(scratch.db(), ROOM, &[agent]).await.unwrap();

  let row = |number: i64| {
    format!(
      r#"SELECT concat_ws('|', "kind", "sender_name", "transcript", COALESCE("agent_name", 'no agent'),
                          CASE WHEN "deleted_at" IS NULL THEN 'standing' ELSE 'deleted' END)
         FROM "messages" WHERE "chat_id" = -600 AND "message_id" = {number}"#
    )
  };
  assert_eq!(scratch.texts(&row(person)).await, ["live|Someone|the person's words|no agent|standing"]);
  assert_eq!(
    scratch
      .texts(&format!(
        r#"SELECT "kind" FROM "messages" WHERE "chat_id" = -600 AND "message_id" = {agent}"#
      ))
      .await,
    [live::TAKEN_BACK]
  );
}

// The front with its road over UDP on the loopback address, its speech whole at once and said as fast as the
// test goes, and a talk of `ROOM` with its connection made.
async fn talking_over_udp() -> (Scratch, Front, Peer) {
  talking_over_udp_paced(Duration::from_millis(1)).await
}

// One whose line's frames go `pace` apart.
async fn talking_over_udp_paced(pace: Duration) -> (Scratch, Front, Peer) {
  let (scratch, front) = front().await;
  let Front {
    data, mut standing, ..
  } = front;

  standing.receiver = standing.receiver.clone().sound_paced(pace);

  let front = front_of(data, standing);
  let road = SoundUdp::bind(&Sound::default(), Limits::default(), Some(LOOPBACK)).await.unwrap();

  front.receiver().hold_sound_udp(road);
  *front.standing.voice.state.lock().unwrap() = "done".to_owned();

  let (status, talk) = opened(&front, ROOM).await;

  assert_eq!((status, talk["stun"].is_array()), (StatusCode::OK, true));

  let offering = Offering::new(1).await;
  let body = json!({ "account": OWNERS_ACCOUNT, "since": 0, "sdp": offering.offer });
  let (status, answer) = put(&front, &format!("/rooms/{ROOM}/live-talks/udp"), body).await;

  assert_eq!((status, &answer["udp"]), (StatusCode::OK, &json!("answer")));

  let peer =
    offering.answered(answer["sdp"].as_str().unwrap(), Some(crate::integration::common::peer::packet(0)));

  (scratch, front, peer)
}

async fn next<T>(channel: &mut mpsc::Receiver<T>) -> Option<T> {
  tokio::time::timeout(Duration::from_secs(20), channel.recv())
    .await
    .expect("nothing came")
}

// A line of the room `chat_id` the engine was asked to say.
async fn briefed(front: &Front, chat_id: i64) -> i64 {
  let line = NewBriefing {
    chat_id,
    kind: "speech".to_owned(),
    text: "a line".to_owned(),
    voice_name: "a voice".to_owned(),
    asked_by: AGENT.to_owned(),
    plays: false,
    spoken: None,
    laughs: None,
    cries: None,
    language: None,
    message_id: None,
    title: None,
    emotion: None,
    key: None,
    service: None,
    service_account: None,
    talk_account: None,
    talk: None,
    ahead_of: Vec::new(),
    alerts: Vec::new(),
  };

  front.standing.voice.brief(&line).await.unwrap().id
}

async fn asked(front: &Front, room: i64, account: i64, briefing: i64, from: f64) -> Response {
  let body = json!({ "account": account, "since": 0, "briefingId": briefing, "from": from });
  let request = Request::builder()
    .method(Method::POST)
    .uri(format!("/rooms/{room}/live-talks/line"))
    .header("authorization", format!("Bearer {TOKEN}"))
    .header("content-type", "application/json")
    .body(Body::from(body.to_string()))
    .unwrap();

  front.routes.clone().oneshot(request).await.unwrap()
}

// A speech the engine holds of the message `message` of `ROOM`.
async fn briefed_line(front: &Front, message: i64) -> i64 {
  let id = briefed(front, ROOM).await;

  front.standing.voice.name_line(id, message).await.unwrap();
  id
}

// The next word the line's answer tells, none once it has ended.
async fn word(body: &mut BodyDataStream) -> Option<Value> {
  let told = tokio::time::timeout(Duration::from_secs(20), body.next())
    .await
    .expect("a word in time")?;

  Some(serde_json::from_slice(&told.unwrap()).unwrap())
}

// The line's answer once the listener's connection stands, with its first word.
async fn sent_line(front: &Front, line: i64, from: f64) -> (BodyDataStream, Value) {
  for _ in 0..500 {
    let mut body = asked(front, ROOM, OWNERS_ACCOUNT, line, from).await.into_body().into_data_stream();
    let first = word(&mut body).await.unwrap();

    if first != json!({ "lost": true }) {
      return (body, first);
    }

    tokio::time::sleep(Duration::from_millis(20)).await;
  }

  panic!("the listener never connected");
}

// A WAV at 24 kHz of half a second of silence and then `tone` samples of a square wave.
fn silence_then_tone(tone: usize) -> Vec<u8> {
  let mut wav = endless_wav(0);

  wav.extend([0; 24_000]);
  wav.extend((0..tone).flat_map(|at| if at % 48 < 24 { 8000_i16 } else { -8000 }.to_le_bytes()));
  wav
}

#[tokio::test]
async fn a_talks_line_is_sent_over_udp_from_the_second_asked() {
  let (_scratch, front, mut peer) = talking_over_udp().await;
  let line = briefed(&front, ROOM).await;
  let (pieces, chunks) = unbounded_channel();

  pieces.send(Ok(silence_then_tone(4_800))).unwrap();
  drop(pieces);
  *front.standing.voice.coming.lock().unwrap() = Some(chunks);

  let (mut body, first) = sent_line(&front, line, 0.5).await;
  let began = first["began"].as_u64().unwrap() as u32;
  let ended = word(&mut body).await.unwrap()["ended"].as_u64().unwrap() as u32;

  assert_eq!(word(&mut body).await, None);
  // A fifth of a second of tone, the silence before it left out.
  assert_eq!(ended.wrapping_sub(began), 9_600);

  let (number, packet) = next(&mut peer.heard).await.unwrap();

  assert_eq!((number, sounds(&packet)), (0, true));
  assert_eq!(peer.times.recv().await, Some(began));
}

#[tokio::test]
async fn a_line_stops_as_its_request_or_a_later_line_ends_it_and_is_lost_with_its_listener() {
  let (_scratch, front, mut peer) = talking_over_udp().await;
  let line = briefed(&front, ROOM).await;

  *front.standing.voice.state.lock().unwrap() = "speaking".to_owned();
  front.standing.voice.grows.store(1 << 30, Ordering::SeqCst);

  // A speech still being made, two fifths of a second of it so far.
  let speech = || {
    let (pieces, chunks) = unbounded_channel();

    pieces.send(Ok(silence_then_tone(9_600))).unwrap();
    *front.standing.voice.coming.lock().unwrap() = Some(chunks);
    pieces
  };
  let pieces = speech();
  let (body, first) = sent_line(&front, line, 0.5).await;

  assert!(first["began"].is_u64(), "{first}");
  next(&mut peer.heard).await.unwrap();
  drop(body);
  until("the speech was let go", || {
    let _ = pieces.send(Ok(vec![0; 480]));

    pieces.is_closed()
  })
  .await;

  let _pieces = speech();
  let (mut older, _) = sent_line(&front, line, 0.5).await;
  let pieces = speech();
  let (mut body, first) = sent_line(&front, line, 0.5).await;

  assert!(first["began"].is_u64(), "{first}");
  // A later line stops the one before it, which is told nothing more.
  assert_eq!(word(&mut older).await, None);

  // The peer is gone without a word, and the speech goes on past the moment its silence is taken for that.
  drop(peer);
  pieces.send(Ok(vec![1; 48_000 * 10])).unwrap();
  assert_eq!(word(&mut body).await, Some(json!({ "lost": true })));
}

#[tokio::test]
async fn a_talks_line_over_udp_goes_out_ahead_of_its_time_and_its_running_out_is_kept() {
  let (scratch, front, mut peer) = talking_over_udp_paced(Duration::from_millis(10)).await;
  let line = briefed(&front, ROOM).await;
  let (pieces, chunks) = unbounded_channel();
  let first = silence_then_tone(9_600);
  let bytes = first.len() as u64;

  *front.standing.voice.state.lock().unwrap() = "speaking".to_owned();
  front.standing.voice.grows.store(1 << 30, Ordering::SeqCst);
  *front.standing.voice.coming.lock().unwrap() = Some(chunks);
  *front.standing.voice.waits.lock().unwrap() = Some(PieceWait {
    engine_wait_ms: 700,
    node_wait_ms: Some(640),
  });
  pieces.send(Ok(first)).unwrap();

  let (mut body, began) = sent_line(&front, line, 0.5).await;
  let began = began["began"].as_u64().unwrap() as u32;
  let mut times = Vec::new();
  let mut came = Vec::new();

  // Every frame of what stands, each at the next ten milliseconds of the line's clock.
  while times.len() < 40 {
    let time = tokio::time::timeout(Duration::from_secs(20), peer.times.recv()).await;

    times.push(time.expect("a frame in time").unwrap());
    came.push(Instant::now());
  }

  // The first 150 ms goes out at once and the rest a frame each ten milliseconds.
  let after = |frame: usize| came[frame].duration_since(came[0]);

  assert!(after(14) < Duration::from_millis(100), "{:?}", after(14));
  assert!(after(39) >= Duration::from_millis(200), "{:?}", after(39));

  assert_eq!(times, (0..40).map(|at| began.wrapping_add(at * 480)).collect::<Vec<_>>());
  tokio::time::sleep(Duration::from_millis(500)).await;
  pieces.send(Ok(vec![1; 9_600])).unwrap();
  drop(pieces);

  let ended = word(&mut body).await.unwrap()["ended"].as_u64().unwrap() as u32;

  assert_eq!(ended.wrapping_sub(began), 60 * 480);

  let kept = tokio::time::timeout(Duration::from_secs(20), async {
    loop {
      if let Some(kept) = traces(&scratch).await.pop() {
        return kept;
      }

      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  })
  .await
  .expect("the gap was kept");
  let (told, detail) = kept.rsplit_once('|').unwrap();
  let detail: Value = serde_json::from_str(detail).unwrap();

  assert_eq!(told, "voice-fault|dry|");
  assert_eq!(
    (&detail["atMs"], &detail["engineWaitMs"], &detail["nodeWaitMs"]),
    (&json!(900), &json!(700), &json!(640))
  );
  assert!(detail["listenerWaitMs"].as_u64().unwrap() >= 250, "{detail}");
  assert_eq!(*front.standing.voice.asked_waits.lock().unwrap(), [(line, bytes)]);
}

#[tokio::test]
async fn another_accounts_talk_and_another_rooms_line_are_refused() {
  let (_scratch, front, _peer) = talking_over_udp().await;
  let ours = briefed(&front, ROOM).await;
  let theirs = briefed(&front, OTHER).await;
  let refused = async |account: i64, line: i64, from: f64| {
    let answer = asked(&front, ROOM, account, line, from).await;
    let status = answer.status();
    let body = axum::body::to_bytes(answer.into_body(), usize::MAX).await.unwrap();

    (status, serde_json::from_slice::<Value>(&body).unwrap()["code"].clone())
  };

  assert_eq!(refused(OWNERS_ACCOUNT + 1, ours, 0.0).await, (StatusCode::NOT_FOUND, json!("no-talk")));
  assert_eq!(refused(OWNERS_ACCOUNT, theirs, 0.0).await, (StatusCode::NOT_FOUND, json!("no-line")));
  assert_eq!(
    refused(OWNERS_ACCOUNT, ours, -1.0).await,
    (StatusCode::BAD_REQUEST, json!("bad-request"))
  );

  let other = json!({ "account": OWNERS_ACCOUNT + 1, "since": 0, "sdp": "v=0" });
  let (status, _) = put(&front, &format!("/rooms/{ROOM}/live-talks/udp"), other).await;

  assert_eq!(status, StatusCode::NOT_FOUND);
}
