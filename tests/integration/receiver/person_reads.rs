//! A room read through a person's own messenger account (docs/receiver.md, 「A room read through a person's
//! account」): a line handed over naming the account is kept as that person's where the room is a one-to-one of
//! theirs the receiver holds nothing of, and is taken for no other room; a service asking whether it is to read an
//! account is answered with the rooms of it it asks read, or refused where it is asked for nothing, which is what
//! an account that set none and the platform administrator's account are.

use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::http::Request;
use bmo_chat_client::{ChatAccountWay, ChatMessengerAccount};
use bmo_receiver::receiver::handover::routes;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::integration::common::Scratch;
use crate::integration::common::queue::{Front, get, stood_on};
use crate::integration::common::units::{OWNER, StandInChat};

/// The chat service these tests stand on.
const ROAD: &str = "road-a";
/// The bearer the protocol's receiving-side routes take here.
const CHAT_TOKEN: &str = "the-chat-token";
/// The platform administrator, whose own account is the deployment's on every chat service.
const ADMINISTRATOR: i64 = 1;
/// A person who set their account on the service, and one who set none.
const PERSON: i64 = 7;
const BLANK: i64 = 8;
/// A one-to-one of the person's own account, with their friend on the other side.
const DIRECT: i64 = -700;
/// A group room the receiver holds nothing of.
const GROUP: i64 = -701;
/// The friend's number in the service's people space.
const FRIEND: i64 = 88;

fn on_node(node: &str) -> ChatMessengerAccount {
  ChatMessengerAccount {
    mode: ChatAccountWay::Node,
    handle: None,
    node: Some(node.to_owned()),
  }
}

// A service that hands rooms over, a person who set their account on it, and an administrator who set one too.
async fn front(scratch: &Scratch) -> Front {
  let road = Arc::new(StandInChat::new(ROAD));
  let front = stood_on(scratch, OWNER, vec![road]).await;

  front.standing.web.administering(&ADMINISTRATOR.to_string());
  front.standing.web.setting_messenger(PERSON, ROAD, Some(on_node("node-a")));
  front.standing.web.setting_messenger(ADMINISTRATOR, ROAD, Some(on_node("node-b")));
  front
}

// A line handed over, optionally naming the person's account it was read through: the route's status.
async fn handed(front: &Front, room: i64, message: i64, account: Option<i64>, body: Value) -> u16 {
  let chat = routes(front.standing.receiver.clone(), CHAT_TOKEN);
  let query = account.map_or(String::new(), |account| format!("?accountId={account}"));
  let put = Request::put(format!("/chat/rooms/{room}/messages/{message}{query}"))
    .header("authorization", format!("Bearer {CHAT_TOKEN}"))
    .header("content-type", "application/json")
    .body(Body::from(body.to_string()))
    .unwrap();
  let answer = chat.oneshot(put).await.unwrap();
  let status = answer.status().as_u16();
  let body: Value =
    serde_json::from_slice(&to_bytes(answer.into_body(), usize::MAX).await.unwrap()).unwrap_or(Value::Null);

  assert!(status == 200 || status == 201, "the hand-over was refused: {status} {body}");

  status
}

// What a person's service hands over for a room: its words, and what it knows of the room.
fn line(text: &str, private_to: Option<i64>) -> Value {
  json!({
    "origin": "live",
    "senderId": FRIEND,
    "senderName": "A friend",
    "sentAt": 1_760_000_000_000_i64,
    "text": text,
    "replyToMessageId": null,
    "via": ROAD,
    "album": null,
    "mode": "human-reader",
    "context": {},
    "room": { "kind": "group", "identity": PERSON, "privateTo": private_to },
  })
}

// How many messages of a room the receiver keeps, and whose account heard them.
async fn kept(scratch: &Scratch, room: i64) -> Vec<Option<i64>> {
  scratch
    .texts(&format!(
      r#"SELECT COALESCE("reader_account"::text, 'none') FROM "messages" WHERE "chat_id" = {room} ORDER BY "message_id""#
    ))
    .await
    .iter()
    .map(|kept| if kept == "none" { None } else { kept.parse().ok() })
    .collect()
}

// What the receiver answers a service that asks whether it is to read one account: its status and, where it is
// asked to, the account.
async fn asked(front: &Front, account: i64) -> (u16, Value) {
  let chat = routes(front.standing.receiver.clone(), CHAT_TOKEN);
  let asked = Request::get(format!("/chat/accounts/{account}?via={ROAD}"))
    .header("authorization", format!("Bearer {CHAT_TOKEN}"))
    .body(Body::empty())
    .unwrap();
  let answer = chat.oneshot(asked).await.unwrap();
  let status = answer.status().as_u16();
  let body: Value =
    serde_json::from_slice(&to_bytes(answer.into_body(), usize::MAX).await.unwrap()).unwrap_or(Value::Null);

  assert!(status == 200 || status == 404, "the question was answered oddly: {status} {body}");

  (status, body)
}

#[tokio::test]
async fn a_line_read_through_a_persons_account_is_kept_as_theirs_in_a_one_to_one_of_theirs() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;

  let status = handed(&front, DIRECT, 1, Some(PERSON), line("hello from a friend", Some(FRIEND))).await;

  assert_eq!(status, 201, "a room nothing is held of is new");
  assert_eq!(kept(&scratch, DIRECT).await, vec![Some(PERSON)]);
  assert!(
    front.standing.taken.handed().is_empty(),
    "a room nobody added answers no one: {:?}",
    front.standing.taken.handed()
  );

  // A second line of the same room is taken on the strength of the first, whatever the room says of itself.
  let again = handed(&front, DIRECT, 2, Some(PERSON), line("and another", None)).await;

  assert_eq!(again, 201);
  assert_eq!(kept(&scratch, DIRECT).await, vec![Some(PERSON), Some(PERSON)]);
}

#[tokio::test]
async fn a_line_read_through_a_persons_account_is_not_taken_for_a_room_it_does_not_read() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;

  let status = handed(&front, GROUP, 1, Some(PERSON), line("a group the person is in", None)).await;

  assert_eq!(status, 200, "nothing was kept");
  assert_eq!(
    kept(&scratch, GROUP).await,
    Vec::new(),
    "a group is no way in through a person's account"
  );
  assert!(front.standing.waking.woken().is_empty());

  // A person who set no account on the service is read nowhere, one-to-one included. The web unit is simply
  // asked and answers nothing.
  let blank = handed(&front, -702, 1, Some(BLANK), line("my own chat", Some(FRIEND))).await;

  assert_eq!(blank, 200, "the account was never set, so nothing is taken");
  assert_eq!(kept(&scratch, -702).await, Vec::new());

  // The platform administrator's account is the deployment's own, so a line handed under it is kept nowhere too.
  let owner = handed(&front, -703, 1, Some(ADMINISTRATOR), line("his own chat", Some(FRIEND))).await;

  assert_eq!(owner, 200);
  assert_eq!(kept(&scratch, -703).await, Vec::new());
}

#[tokio::test]
async fn a_line_handed_with_no_account_is_kept_as_the_services_own() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;

  let status = handed(&front, -704, 1, None, line("a room of the service's own", None)).await;

  assert_eq!(status, 201);
  assert_eq!(kept(&scratch, -704).await, vec![None]);
}

#[tokio::test]
async fn an_account_a_service_asks_to_read_is_answered_with_the_rooms_of_it() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;

  assert_eq!(
    asked(&front, PERSON).await,
    (200, json!({ "accountId": PERSON, "mode": "node", "node": "node-a" })),
    "an account a person set is the asking for their own chats, with no room of it read yet"
  );

  handed(&front, DIRECT, 1, Some(PERSON), line("hello from a friend", Some(FRIEND))).await;

  assert_eq!(
    asked(&front, PERSON).await,
    (
      200,
      json!({
        "accountId": PERSON,
        "mode": "node",
        "node": "node-a",
        "rooms": [{
          "id": DIRECT,
          "listened": false,
          "read": true,
          "oldestMessageId": 1,
          "oldestSentAt": 1_760_000_000_000_i64
        }]
      })
    ),
    "the rooms of an account are the rooms of it the receiver holds words of"
  );

  // Nothing is asked of an account that set none, nor of an account the receiver has never heard of.
  assert_eq!(
    asked(&front, BLANK).await.0,
    404,
    "the person who set no account is not asked to be read"
  );
  assert_eq!(asked(&front, 9_999).await.0, 404, "no one stands behind the number");

  // The deployment's own account is asked for nothing, whatever a person of that number set on the service.
  assert_eq!(asked(&front, ADMINISTRATOR).await.0, 404);
}

#[tokio::test]
async fn a_room_read_through_a_persons_account_says_so_on_the_message() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;

  handed(&front, DIRECT, 1, Some(PERSON), line("hello from a friend", Some(FRIEND))).await;

  let (_, messages) = get(&front, &format!("/rooms/{DIRECT}/messages")).await;

  assert_eq!(
    messages["items"][0]["readerAccount"].as_i64(),
    Some(PERSON),
    "the archive says whose account heard the line: {messages}"
  );
  assert_eq!(messages["items"][0]["via"].as_str(), Some(ROAD));
}
