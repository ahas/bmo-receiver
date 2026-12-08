//! A room left off the console's room list (docs/api.md, 「Rooms」): the flag every room answer carries, true for a
//! room never set, set through its route and read back in the room and in the room list, and an agent room added
//! off the list in the request that makes it.

use axum::http::StatusCode;
use serde_json::{Value, json};

use crate::integration::common::Scratch;
use crate::integration::common::queue::{get, post, put, stood};
use crate::integration::common::units::{AGENT, OWNER, registration};

// A group room with a message, so the room list shows it, and one beside it.
const ROOM: i64 = -5;
const OTHER: i64 = -9;

// The `listed` of one room as the room list answers it.
fn listed_in(list: &Value, room: i64) -> Value {
  list["items"]
    .as_array()
    .unwrap()
    .iter()
    .find(|item| item["id"] == room)
    .map(|item| item["listed"].clone())
    .unwrap_or(Value::Null)
}

#[tokio::test]
async fn a_room_is_listed_until_it_is_set_off_the_list_and_back() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  scratch.message(ROOM, 1, 7).await;
  scratch.message(OTHER, 1, 7).await;

  assert_eq!(get(&front, &format!("/rooms/{ROOM}")).await.1["listed"], json!(true), "never set");
  assert_eq!(listed_in(&get(&front, "/rooms").await.1, ROOM), json!(true));

  let (status, set) = put(&front, &format!("/rooms/{ROOM}/listed"), json!({ "listed": false })).await;

  assert_eq!((status, set), (StatusCode::OK, json!({ "listed": false })));
  assert_eq!(get(&front, &format!("/rooms/{ROOM}")).await.1["listed"], json!(false));

  let list = get(&front, "/rooms").await.1;

  assert_eq!(listed_in(&list, ROOM), json!(false), "the list still answers the room, flagged");
  assert_eq!(listed_in(&list, OTHER), json!(true), "the room's own");

  let (status, _) = put(&front, &format!("/rooms/{ROOM}/listed"), json!({ "listed": "no" })).await;

  assert_eq!(status, StatusCode::BAD_REQUEST, "a flag that is no boolean is refused");
  assert_eq!(get(&front, &format!("/rooms/{ROOM}")).await.1["listed"], json!(false));

  put(&front, &format!("/rooms/{ROOM}/listed"), json!({ "listed": true })).await;
  assert_eq!(get(&front, &format!("/rooms/{ROOM}")).await.1["listed"], json!(true));
}

#[tokio::test]
async fn an_agent_room_is_added_off_the_list_where_the_addition_says_so() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  front
    .standing
    .agency
    .registering(vec![registration(AGENT, "Agent A", vec!["agent-a"], None)]);
  front.standing.receiver.forget_agents();

  let (status, off) = post(
    &front,
    "/rooms",
    json!({ "title": "A framed room", "supervisors": [AGENT], "listed": false }),
  )
  .await;

  assert_eq!(status, StatusCode::CREATED, "{off}");
  assert_eq!(off["listed"], json!(false), "the answer already reads it");
  assert_eq!(get(&front, &format!("/rooms/{}", off["id"])).await.1["listed"], json!(false));

  let (status, on) = post(&front, "/rooms", json!({ "title": "A room", "supervisors": [AGENT] })).await;

  assert_eq!(status, StatusCode::CREATED, "{on}");
  assert_eq!(on["listed"], json!(true), "unnamed, it is listed");

  let (status, refused) =
    post(&front, "/rooms", json!({ "provider": "road-a", "roomId": 3, "listed": false })).await;

  assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
  assert!(
    refused["error"].as_str().unwrap_or_default().contains("`listed`"),
    "only an agent room is added with the flag: {refused}"
  );
}
