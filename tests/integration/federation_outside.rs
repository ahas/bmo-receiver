//! A talk in a room with an outside messenger that another server's person joins (docs/federation.md, 「A talk in a
//! room with an outside messenger」): over a room of its own, the outside room left as it is, each line said once on
//! each server and on the messenger.

use std::sync::Arc;

use axum::http::StatusCode;
use bmo_receiver::accounts::let_in;
use bmo_receiver::federation::store;
use bmo_receiver::receiver::rows;
use bmo_receiver::roads::providers;
use serde_json::{Value, json};

use crate::integration::common::federation::*;
use crate::integration::common::helpers::{said_in, until};
use crate::integration::common::units::{AGENT, OWNERS_ACCOUNT, StandInChat};
use crate::integration::federation_talks::{Talking, talking_over};
use crate::integration::group_talks::OTHER;

const ROOM: i64 = -900;
const HERE: i64 = 2;
// The one whose own messenger account the test sets.
const THERE: i64 = OWNERS_ACCOUNT;
const TITLE: &str = "Garden";

async fn outside_room(account: i64, supervisors: &[(&str, &str)]) -> (Talking, Arc<StandInChat>) {
  let chat = Arc::new(StandInChat::new("road-a"));
  let mut talking = talking_over(account, supervisors, vec![chat.clone()]).await;
  let db = talking.on.receiver.db().clone();

  talking.room = ROOM;
  rows::allow_chat(&db, ROOM).await.unwrap();
  rows::set_chat_title(&db, ROOM, TITLE).await.unwrap();
  rows::save_message(&db, &said_in(ROOM, 1, "hello"), None, None).await.unwrap();
  let_in(&db, ROOM, account, account).await.unwrap();
  talking.supervised(&supervisors.iter().map(|(name, _)| *name).collect::<Vec<_>>()).await;

  (talking, chat)
}

fn said(chat: &StandInChat, words: &str) -> usize {
  chat
    .sent()
    .iter()
    .filter(|send| serde_json::to_string(send).unwrap().contains(words))
    .count()
}

// The code the holder of a link into `ann`'s talk is given to move to their own server.
async fn moved(ann: &Talking) -> Value {
  let talk = &ann.joined["groupTalk"]["talkId"];
  let links = format!("/rooms/{ROOM}/group-talks/{talk}/links");
  let (status, made) = post(&ann.on, &links, json!({ "account": HERE })).await;

  assert_eq!(status, StatusCode::OK, "{made}");

  let path = format!("/talk-links/{}/moves", made["token"].as_str().unwrap());
  let (status, answer) = post(&ann.on, &path, json!({})).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  answer["code"].clone()
}

async fn arrives(bea: &mut Talking, code: Value) -> i64 {
  let body = json!({ "account": THERE, "code": code, "name": "Evan" });
  let (status, answer) = post(&bea.on, "/live-joins", body).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  let room = answer["roomId"].as_i64().unwrap();
  bea.room = room;
  bea.joined = answer;

  room
}

async fn title(on: &Talking) -> String {
  let sql = format!(r#"SELECT "title" AS "n" FROM "chat_titles" WHERE "chat_id" = {ROOM}"#);
  let row = bmo_receiver::store::one(on.on.receiver.db(), &sql, vec![]).await.unwrap();

  row.unwrap().try_get("", "n").unwrap()
}

#[tokio::test]
async fn another_servers_person_joins_over_a_room_of_the_talks_own_and_each_line_is_said_once() {
  let (mut ann, ann_chat) = outside_room(HERE, &[(AGENT, "Ari"), (OTHER, "Ben")]).await;
  let (mut bea, bea_chat) = outside_room(THERE, &[(AGENT, "Cleo")]).await;

  bea.on.standing.owner_speaking_on(&bea_chat).await;
  ann.starts("Dana").await;

  let code = moved(&ann).await;

  assert_eq!(arrives(&mut bea, code).await, ROOM);
  assert_eq!(store::room_of(ann.on.receiver.db(), ROOM).await.unwrap(), None);
  assert_eq!(store::room_of(bea.on.receiver.db(), ROOM).await.unwrap(), None);
  assert_eq!(title(&ann).await, TITLE);
  assert_eq!(title(&bea).await, TITLE);
  until("both connected", || !ann.on.receiver.group_talks().far(ROOM).is_empty()).await;

  let words = "Ben, what is left to plant";

  bea.says(1, words).await;
  until("the line here", || ann.carried(OTHER, words) == 1).await;
  until("its copy named here", || bea_chat.sent().len() == 1).await;
  ann.rests().await;

  assert_eq!(ann.transcribed(words).await, 1);
  assert_eq!(bea.transcribed(words).await, 1);
  assert_eq!(said(&ann_chat, words), 0);

  // The messenger hands this server the copy the other one carried.
  let number = r#"SELECT COALESCE(MAX("provider_message_id"), 0) AS "n" FROM "room_deliveries" WHERE "chat_id" = -900"#;
  let number = until_told(&ann, number).await;

  assert!(providers::echo(ann.on.receiver.db(), ROOM, "road-a", number, None).await.unwrap());
}

async fn until_told(on: &Talking, sql: &str) -> i64 {
  for _ in 0..500 {
    let number = counted(&on.on, sql.to_owned()).await;

    if number != 0 {
      return number;
    }

    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
  }

  panic!("the copy's number never came");
}

#[tokio::test]
async fn one_with_no_record_of_the_outside_room_joins_a_shared_room_and_the_starting_server_carries_the_words()
 {
  let (mut ann, ann_chat) = outside_room(HERE, &[(AGENT, "Ari"), (OTHER, "Ben")]).await;
  let mut bea = talking_over(THERE, &[(AGENT, "Cleo")], vec![]).await;

  ann.starts("Dana").await;

  let code = moved(&ann).await;
  let room = arrives(&mut bea, code).await;

  assert_ne!(room, ROOM);
  until("both connected", || !ann.on.receiver.group_talks().far(ROOM).is_empty()).await;

  let words = "Ari, is the gate shut";

  bea.says(1, words).await;
  until("the words on the messenger", || said(&ann_chat, words) == 1).await;
  until("the one called given the turn", || ann.carried(AGENT, words) == 1).await;
  ann.rests().await;

  assert_eq!(said(&ann_chat, &format!(": {words}")), 1);
  assert_eq!(ann.transcribed(words).await, 1);
  assert_eq!(bea.transcribed(words).await, 1);
  assert_eq!(ann.carried(AGENT, words), 1);
}
