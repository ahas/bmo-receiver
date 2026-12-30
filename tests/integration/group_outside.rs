//! A talk of several in a room linked to a chat service (docs/messages.md, 「The talk of several」): the invitation
//! goes out there, and nothing said aloud does.

use axum::http::StatusCode;
use bmo_receiver::group_talk::sound;
use bmo_receiver::roads::providers;
use serde_json::{Value, json};

use crate::integration::common::Scratch;
use crate::integration::common::queue::post;
use crate::integration::common::units::{AGENT, OWNERS_ACCOUNT};
use crate::integration::group_doors::{ADDRESS, invite, link, says, sits};
use crate::integration::group_sound::words_of;
use crate::integration::group_talks::{GUEST, NEVER, ROOM, talk};

// Each part the room keeps: its words, how many recordings it holds, the copies of it on chat services and the
// services that did not take it.
pub(crate) async fn kept_said(scratch: &Scratch, room: i64) -> Vec<String> {
  let of = |table: &str, more: &str| {
    format!(
      r#"(SELECT COUNT(*) FROM "{table}" t WHERE t."chat_id" = m."chat_id" AND t."message_id" = m."message_id"{more})"#
    )
  };
  let sql = format!(
    r#"SELECT concat_ws('|', m."transcript", {}, {}, {}) FROM "messages" m
       WHERE m."chat_id" = {room} AND m."kind" = 'live' ORDER BY m."transcript""#,
    of("collected_items", r#" AND t."stored_path" <> ''"#),
    of("room_deliveries", ""),
    of("message_undelivered", ""),
  );

  scratch.texts(&sql).await
}

#[tokio::test]
async fn a_members_and_a_guests_words_go_to_no_chat_service_and_the_invitation_does() {
  let on = talk(NEVER).await;

  on.scratch
    .run(
      r#"INSERT INTO "room_providers" ("chat_id", "provider", "place") VALUES ($1, 'road-a', 0)"#,
      vec![ROOM.into()],
    )
    .await;

  let open = on.start(OWNERS_ACCOUNT, "Dana").await;
  let (status, invited) = invite(&on, &open, OWNERS_ACCOUNT, Some(ADDRESS)).await;

  assert_eq!(status, StatusCode::OK, "{invited}");

  let (status, member) = on.join(&open, GUEST, "Evan").await;

  assert_eq!(status, StatusCode::OK, "{member}");
  on.part(&member, 1, "the bench is free").await;

  let (status, made) = link(&on, &open, OWNERS_ACCOUNT).await;

  assert_eq!(status, StatusCode::OK, "{made}");

  let token = made["token"].as_str().unwrap();
  let (status, guest) = sits(&on, token, "Gil", "").await;

  assert_eq!(status, StatusCode::OK, "{guest}");

  let (status, heard) = says(&on, token, &guest, "until noon").await;

  assert_eq!(status, StatusCode::OK, "{heard}");

  // Words still being said reach the seats and nothing else.
  let receiver = on.front.receiver();
  let seat = |joined: &Value| u32::try_from(joined["seat"].as_u64().unwrap()).unwrap();
  let ear = sound::listen(&receiver, ROOM, seat(&member)).unwrap();

  for (joined, words) in [(&member, "the gate sticks"), (&guest, "try the latch")] {
    sound::say(&receiver, ROOM, seat(joined), words);
    assert_eq!(words_of(&ear).await.1, words);
  }

  receiver.sends().done().await;

  let sent: Vec<String> = on.chat.sent().iter().map(|send| serde_json::to_string(send).unwrap()).collect();
  let [invitation] = &sent[..] else {
    panic!("more than the invitation went out: {sent:?}")
  };

  assert!(invitation.contains("/talk/"), "{invitation}");
  assert_eq!(kept_said(&on.scratch, ROOM).await, ["the bench is free|1|0|0", "until noon|1|0|0"]);

  on.rests().await;
}

#[tokio::test]
async fn what_a_seated_supervisor_speaks_stays_in_the_room() {
  let on = talk(NEVER).await;

  *on.front.standing.voice.state.lock().unwrap() = "done".to_owned();
  providers::choose(on.scratch.db(), ROOM, &["road-a".to_owned()]).await.unwrap();
  on.start(OWNERS_ACCOUNT, "Dana").await;
  on.rests().await;

  let asker = json!({ "room": ROOM, "agentName": AGENT, "session": format!("{AGENT}@live-{ROOM}"),
    "by": format!("chat:{ROOM}") });
  let body = json!({ "asker": asker, "tool": "speak", "input": { "text": "the bench is free" } });
  let (status, answer) = post(&on.front, "/sends", body).await;

  assert_eq!((status, &answer["refusal"]), (StatusCode::OK, &Value::Null), "{answer}");
  on.front.receiver().sends().done().await;

  assert!(on.chat.sent().is_empty(), "{:?}", on.chat.sent());
  let kept = format!(
    r#"SELECT "text" FROM "messages" WHERE "chat_id" = {ROOM} AND "text" LIKE '%the bench is free'"#
  );

  assert_eq!(on.scratch.texts(&kept).await.len(), 1);

  on.rests().await;
}
