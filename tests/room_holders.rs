//! Who is asked what it holds of a room before the room moves (docs/boundary-api.md, 「A room given another number」).

use axum::extract::Path;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use bmo_receiver::room_moves::elsewhere::{Elsewhere, HeldBy, RoomHolders};
use receiver_ports::slots::slots;
use serde_json::{Value, json};

const ROOM: i64 = -100;

async fn served(app: axum::Router) -> String {
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let address = format!("http://{}", listener.local_addr().unwrap());

  tokio::spawn(async move { axum::serve(listener, app).await });
  address
}

// A service holding `rows` of the room, asked under the receiver's key alone.
async fn holding(rows: i64) -> String {
  let holdings = move |Path(room): Path<i64>, headers: HeaderMap| async move {
    match headers.get("authorization").is_some_and(|bearer| bearer == "Bearer key") && room == ROOM {
      true => Ok(axum::Json(json!({ "rows": rows }))),
      false => Err(StatusCode::FORBIDDEN),
    }
  };

  served(axum::Router::new().route("/room-holdings/{room}", get(holdings))).await
}

fn filling(service: &str, address: &str) -> Value {
  json!({
    "service": service, "address": address, "name": { "en": service }, "icon": "i",
    "fills": [{ "slot": "receiver/room-holder" }],
  })
}

// The holders as an account service listing `attachments` gives them.
async fn holders(attachments: Vec<Value>) -> RoomHolders {
  let list = axum::Json(json!({ "attachments": attachments }));
  let account =
    served(axum::Router::new().route("/attachments", get(move || std::future::ready(list)))).await;

  RoomHolders::new(Ok((slots(&account, "token", "key"), "key".to_owned())))
}

fn held(unit: &str, rows: i64) -> HeldBy {
  HeldBy {
    unit: unit.to_owned(),
    rows,
  }
}

#[tokio::test]
async fn every_service_filling_the_slot_is_asked() {
  let asked =
    holders(vec![filling("unit-b", &holding(2).await), filling("unit-a", &holding(0).await)]).await;

  assert_eq!(asked.held(ROOM).await, Ok(vec![held("unit-a", 0), held("unit-b", 2)]));
}

#[tokio::test]
async fn nothing_filling_the_slot_holds_nothing() {
  assert_eq!(holders(vec![]).await.held(ROOM).await, Ok(vec![]));
}

#[tokio::test]
async fn a_list_that_cannot_be_read_is_no_answer() {
  let account = served(axum::Router::new()).await;
  let refused = RoomHolders::new(Ok((slots(&account, "token", "key"), "key".to_owned())));
  let keyless = RoomHolders::new(Err("no key".to_owned()));

  for asked in [refused, keyless] {
    let why = asked.held(ROOM).await.unwrap_err();

    assert!(why.starts_with("who holds rooms was not read:"), "{why}");
  }
}

#[tokio::test]
async fn a_service_that_does_not_answer_is_named_and_not_waited_for() {
  // A port bound and let go, where nothing listens.
  let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap();
  let asked = holders(vec![filling("unit-a", &format!("http://{gone}"))]).await;
  let why = tokio::time::timeout(std::time::Duration::from_secs(5), asked.held(ROOM))
    .await
    .expect("the call is offered once")
    .unwrap_err();

  assert!(why.starts_with("unit-a did not say what it holds:"), "{why}");
}
