//! Keeping a room never added (docs/receiver.md, 「Keeping a room never added」; docs/api.md, 「Rooms」): a room on
//! no list is kept unless the owner's choice for its chat service, or for the room over it, says not to, and a room
//! the record holds is kept whatever is chosen.

use std::sync::Arc;

use axum::{Router, body::Body, extract::Request};
use bmo_receiver::roads::added;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::integration::common::Scratch;
use crate::integration::common::queue::{Front, TOKEN, get, put, read, stood_on};
use crate::integration::common::units::{OWNER, OWNERS_ACCOUNT, StandInChat};

const ROOM: i64 = -100;
const OTHER: i64 = -101;

// A front reaching one chat service that holds both rooms, neither on any list.
async fn front(scratch: &Scratch) -> Front {
  let road = Arc::new(StandInChat::new("road-a").holding(&[ROOM, OTHER]).owners(OWNER));

  stood_on(scratch, OWNER, vec![road]).await
}

// A message the chat service hands over in a room, said live; the status answered.
async fn hand(front: &Front, room: i64, message: i64, text: &str) -> u16 {
  let routes: Router = bmo_receiver::receiver::handover::routes(front.receiver(), TOKEN);
  let body: Value = json!({
    "origin": "live",
    "senderId": 55,
    "senderName": "tester",
    "sentAt": 1_760_000_000_000_i64,
    "text": text,
    "replyToMessageId": null,
    "via": "road-a",
    "album": null,
    "mode": "bot-account",
    "context": { "tag": null },
    "room": {},
  });
  let asked = Request::put(format!("/chat/rooms/{room}/messages/{message}"))
    .header("authorization", format!("Bearer {TOKEN}"))
    .header("content-type", "application/json")
    .body(Body::from(body.to_string()))
    .unwrap();

  read(routes.oneshot(asked).await.unwrap()).await.0.as_u16()
}

// The words a room keeps, in order.
async fn kept(scratch: &Scratch, room: i64) -> Vec<String> {
  scratch
    .texts(&format!(
      r#"SELECT "text" FROM "messages" WHERE "chat_id" = {room} ORDER BY "message_id""#
    ))
    .await
}

#[tokio::test]
async fn a_room_on_no_list_is_kept_until_its_service_is_set_not_to_keep_and_nothing_kept_goes() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;

  assert_eq!(get(&front, "/providers/road-a/keeping").await.1, json!({ "keep": true }));
  assert_eq!(hand(&front, ROOM, 1, "kept by default").await, 201, "a kept message is created");

  assert_eq!(
    put(&front, "/providers/road-a/keeping", json!({ "keep": false })).await.1,
    json!({ "keep": false })
  );
  assert_eq!(get(&front, "/providers/road-a/keeping").await.1, json!({ "keep": false }));
  assert_eq!(
    hand(&front, ROOM, 2, "not kept").await,
    200,
    "a message not kept is answered, creating nothing"
  );

  assert_eq!(
    kept(&scratch, ROOM).await,
    ["kept by default"],
    "what was kept stays, and nothing new is"
  );

  put(&front, "/providers/road-a/keeping", json!({ "keep": true })).await;
  assert_eq!(hand(&front, ROOM, 3, "kept again").await, 201);
  assert_eq!(kept(&scratch, ROOM).await, ["kept by default", "kept again"]);
}

#[tokio::test]
async fn a_rooms_own_choice_rules_over_its_services_until_it_is_taken_away() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;

  put(&front, "/providers/road-a/keeping", json!({ "keep": false })).await;
  assert_eq!(
    put(&front, &format!("/rooms/{ROOM}/keeping"), json!({ "keep": true })).await.1,
    json!({ "keep": true })
  );

  hand(&front, ROOM, 1, "kept by its own choice").await;
  hand(&front, OTHER, 1, "not kept by its service's").await;

  assert_eq!(kept(&scratch, ROOM).await, ["kept by its own choice"]);
  assert!(kept(&scratch, OTHER).await.is_empty());

  assert_eq!(
    put(&front, &format!("/rooms/{ROOM}/keeping"), json!({ "keep": null })).await.1,
    json!({ "keep": null })
  );
  hand(&front, ROOM, 2, "following its service again").await;

  assert_eq!(kept(&scratch, ROOM).await, ["kept by its own choice"]);
}

#[tokio::test]
async fn a_room_the_record_holds_is_kept_whatever_is_chosen() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;

  added::add(scratch.db(), ROOM, "road-a", None, None, OWNERS_ACCOUNT).await.unwrap();
  put(&front, "/providers/road-a/keeping", json!({ "keep": false })).await;
  put(&front, &format!("/rooms/{ROOM}/keeping"), json!({ "keep": false })).await;

  hand(&front, ROOM, 1, "an added room's words").await;

  assert_eq!(kept(&scratch, ROOM).await, ["an added room's words"]);
}

#[tokio::test]
async fn a_keeping_choice_names_a_chat_service_the_configuration_lists() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;

  for path in ["/providers/road-z/keeping", "/providers/record/keeping"] {
    assert_eq!(get(&front, path).await.1["code"], "not-found", "{path}");
    assert_eq!(put(&front, path, json!({ "keep": false })).await.1["code"], "not-found", "{path}");
  }

  assert_eq!(
    put(&front, "/providers/road-a/keeping", json!({ "keep": "no" })).await.1["code"],
    "bad-request"
  );
}
