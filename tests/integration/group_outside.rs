//! A talk of several in a room linked to a chat service (docs/messages.md, 「The talk of several」): the invitation
//! goes out there, and nothing said aloud does.

use axum::http::StatusCode;

use crate::integration::common::Scratch;
use crate::integration::common::units::OWNERS_ACCOUNT;
use crate::integration::group_doors::{ADDRESS, invite, link, says, sits};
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
  on.front.receiver().sends().done().await;

  let sent: Vec<String> = on.chat.sent().iter().map(|send| serde_json::to_string(send).unwrap()).collect();
  let [invitation] = &sent[..] else {
    panic!("more than the invitation went out: {sent:?}")
  };

  assert!(invitation.contains("/talk/"), "{invitation}");
  assert_eq!(kept_said(&on.scratch, ROOM).await, ["the bench is free|1|0|0", "until noon|1|0|0"]);

  on.rests().await;
}
