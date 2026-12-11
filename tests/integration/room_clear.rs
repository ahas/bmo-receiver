//! A room's record cleared from the console (docs/receiver.md, 「Clearing a room's record」) and the read that says
//! whose default room a room is (docs/api.md, 「Rooms」): the messages and kept files go and the room, its members,
//! its agents and its settings stay; a message number is not given out again; a caller who does not govern the
//! room, another account's private room and a call naming no account write nothing.

use axum::http::StatusCode;

use bmo_receiver::roads::record::next_number;

use super::room_removal::{ADMIN, OTHER, ROOM, bench, fill, rows_of};
use crate::integration::common::queue::{get, keyed, remove};
use crate::integration::common::units::AGENT;

// The tables a clear takes the room's rows of.
const TAKEN: &[&str] = &["messages", "message_metadata", "chat_reads", "collected_items"];

// The tables a clear leaves the room's rows of.
const KEPT: &[&str] = &[
  "chat_titles",
  "provider_rooms",
  "room_supervisors",
  "photo_chats",
  "unlisted_rooms",
  "random_draw_rooms",
  "instructions",
];

#[tokio::test]
async fn a_clear_takes_the_messages_and_files_and_leaves_the_room_and_every_other_room_standing() {
  let (scratch, front, news) = bench().await;
  let data = front.data.path().to_path_buf();

  fill(&scratch, &data, ROOM).await;
  fill(&scratch, &data, OTHER).await;

  let given = next_number(front.standing.receiver.db(), ROOM).await.unwrap();
  let before = rows_of(&scratch, ROOM).await;
  let other_before = rows_of(&scratch, OTHER).await;

  assert!(before["messages"] > 0);

  let (status, cleared) = remove(&front, &format!("/rooms/{ROOM}/messages?by={ADMIN}")).await;

  assert_eq!(status, StatusCode::OK, "{cleared}");
  assert_eq!(cleared["messages"], 2);
  assert_eq!(cleared["files"], 2);

  let after = rows_of(&scratch, ROOM).await;

  for table in TAKEN {
    assert_eq!(after[*table], 0, "{table} after the clear");
  }

  for table in KEPT {
    assert_eq!(after[*table], before[*table], "{table} after the clear");
  }

  for folder in ["collected", "images"] {
    assert!(!data.join(folder).join(ROOM.to_string()).exists(), "{folder}");
    assert!(data.join(folder).join(OTHER.to_string()).exists(), "{folder}");
  }

  assert!(data.join("outbox").join(ROOM.to_string()).exists());
  assert!(data.join("avatars").join(format!("room-{ROOM}.jpg")).exists());
  assert_eq!(rows_of(&scratch, OTHER).await, other_before);
  assert!(
    next_number(front.standing.receiver.db(), ROOM).await.unwrap() < given,
    "a number the room gave out is not given again"
  );
  assert!(
    news
      .held()
      .iter()
      .any(|event| event["type"] == "room-cleared" && event["chatId"] == ROOM)
  );
  assert!(!news.held().iter().any(|event| event["type"] == "room-removed"));
}

#[tokio::test]
async fn a_clear_is_refused_while_a_round_stands_in_the_room_and_goes_through_once_it_ends() {
  let (scratch, front, _news) = bench().await;
  let data = front.data.path().to_path_buf();

  fill(&scratch, &data, ROOM).await;
  front.standing.taken.working_in(ROOM, true);

  let before = rows_of(&scratch, ROOM).await;
  let (status, refused) = remove(&front, &format!("/rooms/{ROOM}/messages?by={ADMIN}")).await;

  assert_eq!(
    (status, refused["code"].as_str()),
    (StatusCode::CONFLICT, Some("round-running")),
    "{refused}"
  );
  assert_eq!(rows_of(&scratch, ROOM).await, before, "a refused clear takes nothing");
  assert!(data.join("collected").join(ROOM.to_string()).exists());

  front.standing.taken.working_in(ROOM, false);

  let (status, cleared) = remove(&front, &format!("/rooms/{ROOM}/messages?by={ADMIN}")).await;

  assert_eq!(status, StatusCode::OK, "{cleared}");
  assert_eq!(rows_of(&scratch, ROOM).await["messages"], 0);
}

#[tokio::test]
async fn a_clear_names_an_account_that_governs_the_room_and_another_accounts_private_room_stays_shut() {
  let (scratch, front, _news) = bench().await;
  let data = front.data.path().to_path_buf();

  fill(&scratch, &data, ROOM).await;

  let before = rows_of(&scratch, ROOM).await;
  let (status, refused) = remove(&front, &format!("/rooms/{ROOM}/messages")).await;

  assert_eq!(
    (status, refused["code"].as_str()),
    (StatusCode::BAD_REQUEST, Some("bad-request")),
    "{refused}"
  );

  let (status, refused) = remove(&front, &format!("/rooms/{ROOM}/messages?by=55")).await;

  assert_eq!(
    (status, refused["code"].as_str()),
    (StatusCode::FORBIDDEN, Some("not-room-leader")),
    "{refused}"
  );
  assert_eq!(rows_of(&scratch, ROOM).await, before);

  scratch
    .run(
      r#"INSERT INTO "private_rooms" ("chat_id", "account", "written_at") VALUES ($1, 777, 1)"#,
      vec![ROOM.into()],
    )
    .await;

  let before = rows_of(&scratch, ROOM).await;
  let (status, refused) = keyed(&front, 55, "DELETE", &format!("/rooms/{ROOM}/messages?by=55"), None).await;

  assert_eq!(
    (status, refused["code"].as_str()),
    (StatusCode::FORBIDDEN, Some("private-room")),
    "{refused}"
  );
  assert_eq!(rows_of(&scratch, ROOM).await, before);
}

#[tokio::test]
async fn the_default_room_read_names_the_supervisor_of_a_room_standing_under_its_name_only() {
  let (scratch, front, _news) = bench().await;

  for (sql, values) in [
    (
      r#"INSERT INTO "provider_users" ("provider", "user_id", "sender_id") VALUES ('record', $1, -91) ON CONFLICT DO NOTHING"#,
      vec![AGENT.into()],
    ),
    (
      r#"INSERT INTO "provider_rooms" ("provider", "room_id", "chat_id", "title") VALUES ('record', $2, $1, 'own')"#,
      vec![ROOM.into(), AGENT.into()],
    ),
    (
      r#"INSERT INTO "provider_rooms" ("provider", "room_id", "chat_id", "title") VALUES ('road-a', 'person', $1, 'chat')"#,
      vec![OTHER.into()],
    ),
  ] {
    scratch.run(sql, values).await;
  }

  let (status, own) = get(&front, &format!("/rooms/{ROOM}/own-room")).await;

  assert_eq!(status, StatusCode::OK, "{own}");
  assert_eq!(own["supervisor"], AGENT);

  let (_, messenger) = get(&front, &format!("/rooms/{OTHER}/own-room")).await;

  assert!(
    messenger["supervisor"].is_null(),
    "a messenger's one-to-one is no default room: {messenger}"
  );

  let (_, unknown) = get(&front, "/rooms/-4999/own-room").await;

  assert!(unknown["supervisor"].is_null());

  front.standing.agency.registering(vec![]);

  let (_, gone) = get(&front, &format!("/rooms/{ROOM}/own-room")).await;

  assert!(
    gone["supervisor"].is_null(),
    "a room whose supervisor was deleted is no default room: {gone}"
  );
}
