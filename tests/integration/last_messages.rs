//! The last message of many rooms (docs/api.md, 「Rooms」): which row counts as a room's last, what its words and
//! what it carried are answered as, and who is told them.

use axum::http::StatusCode;
use receiver_policy::fill_marks;
use receiver_policy::roads::ROADS;
use sea_orm::Value as Sql;
use serde_json::{Value, json};

use crate::integration::common::Scratch;
use crate::integration::common::queue::{Front, fetched, get, read, stood};
use crate::integration::common::units::OWNER;

const ROOM: i64 = -5;
const OTHER: i64 = -9;
const EMPTY: i64 = -11;
const MEMBER: i64 = 7;
const STRANGER: i64 = 8;

// A message's text, what is set on its row, its file's kind and name, and the words and carried thing answered.
type Case<'a> = (String, &'a str, Option<(&'a str, &'a str)>, &'a str, Value);

async fn said(scratch: &Scratch, room: i64, message: i64, at: i64, text: &str) {
  scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text")
         VALUES ($1, $2, 1, 'someone', $3, $4)"#,
      vec![room.into(), message.into(), at.into(), text.into()],
    )
    .await;
}

// One column of a message set, by a literal SQL value.
async fn set(scratch: &Scratch, room: i64, message: i64, assignment: &str) {
  let sql = format!(r#"UPDATE "messages" SET {assignment} WHERE "chat_id" = $1 AND "message_id" = $2"#);

  scratch.run(&sql, vec![room.into(), message.into()]).await;
}

async fn filed(scratch: &Scratch, room: i64, message: i64, kind: &str, name: &str) {
  let values: Vec<Sql> = vec![room.into(), message.into(), kind.into(), name.into()];

  scratch
    .run(
      r#"INSERT INTO "collected_items" ("chat_id", "message_id", "sender_name", "kind", "source", "collected_at")
         VALUES ($1, $2, 'someone', $3, $4, 1)"#,
      values,
    )
    .await;
}

async fn joined(scratch: &Scratch, room: i64, account: i64) {
  scratch
    .run(
      r#"INSERT INTO "room_accounts" ("chat_id", "account", "added_by", "added_at") VALUES ($1, $2, 1, 1)"#,
      vec![room.into(), account.into()],
    )
    .await;
}

// The room's item as a member is answered it.
async fn last(front: &Front, room: i64) -> Value {
  let (status, page) = get(front, &format!("/last-messages?rooms={room}&account={MEMBER}")).await;

  assert_eq!(status, StatusCode::OK, "{page}");
  page["items"][0].clone()
}

#[tokio::test]
async fn the_newest_conversation_message_is_the_last_one() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  joined(&scratch, ROOM, MEMBER).await;
  said(&scratch, ROOM, 1, 1000, "older").await;

  for (message, left_out) in [
    (2, "deleted"),
    (3, "thinking"),
    (4, "fixed-line"),
    (5, "live-sound"),
    (6, "live-taken-back"),
  ] {
    said(&scratch, ROOM, message, 1000 + message, "newer").await;
    let assignment = match left_out {
      "deleted" => r#""deleted_at" = 1"#.to_owned(),
      kind => format!(r#""kind" = '{kind}'"#),
    };
    set(&scratch, ROOM, message, &assignment).await;

    let item = last(&front, ROOM).await;

    assert_eq!((&item["at"], &item["message"]["words"]), (&json!(1000), &json!("older")), "{left_out}");
  }

  said(&scratch, ROOM, 7, 2000, "first of two").await;
  said(&scratch, ROOM, 8, 2000, "second of two").await;
  assert_eq!(last(&front, ROOM).await["message"]["words"], json!("second of two"), "one moment");

  set(&scratch, ROOM, 8, r#""text" = 'edited', "edited_at" = 3000"#).await;
  assert_eq!(last(&front, ROOM).await["message"]["words"], json!("edited"));
}

#[tokio::test]
async fn words_are_told_to_a_member_alone() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  joined(&scratch, ROOM, MEMBER).await;
  joined(&scratch, OTHER, STRANGER).await;
  scratch
    .run(r#"UPDATE "room_accounts" SET "left_at" = 2 WHERE "chat_id" = $1"#, vec![OTHER.into()])
    .await;
  said(&scratch, ROOM, 1, 1000, "hello").await;
  said(&scratch, OTHER, 1, 2000, "hello").await;

  let asked = format!("/last-messages?rooms={ROOM},{OTHER},{EMPTY},{ROOM}");
  let (_, mine) = get(&front, &format!("{asked}&account={MEMBER}")).await;
  let items = mine["items"].as_array().unwrap();
  let item = |room: i64| items.iter().find(|item| item["room"] == room).unwrap();

  assert_eq!(items.len(), 2, "a room with no message is left out: {mine}");
  assert_eq!(item(ROOM)["message"], json!({ "words": "hello", "carried": null }));
  assert_eq!((&item(OTHER)["at"], &item(OTHER)["message"]), (&json!(2000), &Value::Null));

  for unread in [asked.clone(), format!("{asked}&account={STRANGER}")] {
    let (_, theirs) = get(&front, &unread).await;
    let room = theirs["items"].as_array().unwrap().iter().find(|item| item["room"] == ROOM).unwrap();

    assert_eq!((&room["at"], &room["message"]), (&json!(1000), &Value::Null), "{unread}");
  }

  let other = STRANGER.to_string();
  let path = format!("{asked}&account={MEMBER}");
  let (status, body) = read(fetched(&front, &path, &[("owner-key", &other)]).await).await;

  assert_eq!((status, &body["code"]), (StatusCode::BAD_REQUEST, &json!("bad-request")), "{body}");

  let many = (1..=201).map(|room| (-room).to_string()).collect::<Vec<_>>().join(",");

  for refused in [format!("/last-messages?rooms={many}"), "/last-messages?rooms=five".to_owned()] {
    assert_eq!(get(&front, &refused).await.0, StatusCode::BAD_REQUEST);
  }
}

#[tokio::test]
async fn words_stand_as_one_plain_line_and_what_was_carried_is_named() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let record = &ROADS.record;

  joined(&scratch, ROOM, MEMBER).await;

  let marked = "# Head\n\n**bold** and [a link](https://example.test/x)\n- one\n- `code`\n\n| a | b |\n|---|---|\n| c | d |";
  said(&scratch, ROOM, 1, 1000, marked).await;
  assert_eq!(
    last(&front, ROOM).await["message"],
    json!({ "words": "Head bold and a link one code a \u{b7} b c \u{b7} d", "carried": null })
  );

  said(&scratch, ROOM, 2, 2000, "[Video call] at 2026. 12. 29. sharp").await;
  assert_eq!(
    last(&front, ROOM).await["message"]["words"],
    json!("[Video call] at 2026. 12. 29. sharp")
  );

  said(&scratch, ROOM, 5, 2500, "**a(b)**\u{e9}").await;
  assert_eq!(
    last(&front, ROOM).await["message"]["words"],
    json!("a(b)\u{e9}"),
    "a mark before a particle"
  );

  let long = format!("**{}**", "a".repeat(300));
  said(&scratch, ROOM, 3, 3000, &long).await;
  assert_eq!(last(&front, ROOM).await["message"]["words"], json!("a".repeat(200)));

  let picture = &ROADS.marks.picture;
  let cases: [Case<'_>; 8] = [
    (
      format!("{picture} a caption"),
      r#""image_path" = 'p.jpg'"#,
      None,
      "a caption",
      json!(["picture", null]),
    ),
    (picture.clone(), r#""image_path" = 'p.jpg'"#, None, "", json!(["picture", null])),
    (
      picture.clone(),
      r#""image_path" = 'p.webp', "kind" = 'sticker'"#,
      None,
      "",
      json!(["sticker", null]),
    ),
    (
      fill_marks(&record.document_kept, &[("name", "plan[1].pdf")]),
      r#""kind" = NULL"#,
      Some(("document", "plan[1].pdf")),
      "",
      json!(["file", "plan[1].pdf"]),
    ),
    (
      "[File other.pdf] see this".to_owned(),
      r#""kind" = NULL"#,
      Some(("document", "kept.pdf")),
      "see this",
      json!(["file", "kept.pdf"]),
    ),
    (
      fill_marks(&record.audio_kept, &[("name", "song.mp3")]),
      r#""kind" = NULL"#,
      Some(("audio", "song.mp3")),
      "",
      json!(["audio", "song.mp3"]),
    ),
    (
      String::new(),
      r#""kind" = NULL"#,
      Some(("audio", "bmo:12")),
      "",
      json!(["audio", null]),
    ),
    (
      ROADS.marks.voice.clone(),
      r#""transcript" = 'what was said'"#,
      Some(("audio", "voice.ogg")),
      "what was said",
      json!(["voice", null]),
    ),
    (String::new(), r#""voice_seconds" = 2"#, None, "", json!(["voice", null])),
  ];

  for (message, (text, assignment, file, words, carried)) in (10_i64..).zip(cases) {
    said(&scratch, ROOM, message, message * 1000, &text).await;
    set(&scratch, ROOM, message, assignment).await;

    if let Some((kind, name)) = file {
      filed(&scratch, ROOM, message, kind, name).await;
    }

    let told = last(&front, ROOM).await["message"].clone();

    assert_eq!(told["words"], json!(words), "{text}");
    assert_eq!(json!([told["carried"]["kind"], told["carried"]["name"]]), carried, "{text}");
  }
}
