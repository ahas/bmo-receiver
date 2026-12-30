//! A talk in a room with an outside messenger that another server's person joins (docs/federation.md, 「A talk in a
//! room with an outside messenger」): over a room of its own, the outside room left as it is, each line kept once on
//! each server, and a written one alone said on the messenger.

use std::sync::Arc;

use axum::http::StatusCode;
use bmo_receiver::accounts::let_in;
use bmo_receiver::federation::store;
use bmo_receiver::group_talk::{mesh, sound};
use bmo_receiver::receiver::{handover, rows};
use serde_json::{Value, json};

use crate::integration::common::federation::{asked as asked_of, counted, post};
use crate::integration::common::helpers::{hand_message, said_in, until};
use crate::integration::common::queue::TOKEN;
use crate::integration::common::units::{AGENT, OWNERS_ACCOUNT, StandInChat};
use crate::integration::federation_talks::{Talking, talking_over};
use crate::integration::group_sound::words_of;
use crate::integration::group_talks::OTHER;

const ROOM: i64 = -900;
const HERE: i64 = 2;
// The one whose own messenger account the test sets.
const THERE: i64 = OWNERS_ACCOUNT;
const SECOND: i64 = 9;
const TITLE: &str = "Garden";

async fn outside_room(account: i64, supervisors: &[(&str, &str)]) -> (Talking, Arc<StandInChat>) {
  room_titled(TITLE, account, supervisors).await
}

async fn room_titled(
  title: &str,
  account: i64,
  supervisors: &[(&str, &str)],
) -> (Talking, Arc<StandInChat>) {
  let chat = Arc::new(StandInChat::new("road-a"));
  let mut talking = talking_over(account, supervisors, vec![chat.clone()]).await;
  let db = talking.on.receiver.db().clone();

  talking.room = ROOM;
  rows::allow_chat(&db, ROOM).await.unwrap();
  rows::set_chat_title(&db, ROOM, title).await.unwrap();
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

// The first number the query comes to that is not nought.
async fn until_told(on: &Talking, sql: &str) -> i64 {
  for _ in 0..500 {
    let number = counted(&on.on, sql.to_owned()).await;

    if number != 0 {
      return number;
    }

    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
  }

  panic!("nothing came of {sql}");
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
  until("the one called given the turn", || ann.carried(OTHER, words) == 1).await;
  ann.rests().await;

  assert_eq!(ann.transcribed(words).await, 1);
  assert_eq!(bea.transcribed(words).await, 1);
  assert_eq!(ann.carried(OTHER, words), 1);
  bea.on.receiver.sends().done().await;
  assert_eq!((said(&ann_chat, words), said(&bea_chat, words)), (0, 0));
  assert!(!ann.on.receiver.group_talks().carried_far(ROOM));

  only_the_talk_s_answer_goes_into_its_room(&ann, &ann_chat, &bea).await;
  written_there_is_left_to_that_server_and_its_copies_known(&ann, &bea, &ann_chat).await;
  invited_there_and_refused_once_over(&ann, &bea).await;
}

// A seated supervisor's answer from the talk's session reaches the other server through the talk's room; what it
// says from any other session goes to the messenger alone.
async fn only_the_talk_s_answer_goes_into_its_room(ann: &Talking, ann_chat: &StandInChat, bea: &Talking) {
  let (answered, typed) = ("The beans go in on Friday.", "The seed order is filed.");

  ann.sends_from(AGENT, AGENT, typed).await;
  ann.sends_from(&format!("{AGENT}@live-{ROOM}"), AGENT, answered).await;

  assert_eq!((said(ann_chat, typed), said(ann_chat, answered)), (1, 1));
  assert_eq!((bea.transcribed(typed).await, bea.transcribed(answered).await), (0, 1));
}

// A written line is carried to the messenger by the server it was written on alone, and that server's copies,
// told one note after another, are each known when they come back.
async fn written_there_is_left_to_that_server_and_its_copies_known(
  ann: &Talking,
  bea: &Talking,
  ann_chat: &StandInChat,
) {
  let words = "The rake is back in the shed.";

  bea.sends_from(&format!("{AGENT}@live-{ROOM}"), AGENT, words).await;
  until_told(ann, &format!(r#"SELECT count(*) AS "n" FROM "messages" WHERE "text" = '{words}'"#)).await;

  let line = format!(
    r#"SELECT COALESCE(MAX("message_id"), 0) AS "n" FROM "messages" WHERE "transcript" = '{words}' OR "text" = '{words}'"#
  );
  let line = (bea.on.name.clone(), until_told(bea, &line).await);
  let teller = line.0.clone();
  let routes = handover::routes(ann.on.receiver.clone(), TOKEN);

  for number in [7001, 7002] {
    let copies = vec![("road-a".to_owned(), number)];

    mesh::copied(&ann.on.receiver, ROOM, &teller, line.clone(), copies).await;
  }

  for number in [7001, 7002] {
    assert_eq!(hand_message(&routes, ROOM, number, handed(words)).await, StatusCode::OK);
  }

  assert_eq!((said(ann_chat, words), ann.transcribed(words).await), (0, 1));
}

// An invitation made here shows there, lets in there, and lets nobody in once this talk is over.
async fn invited_there_and_refused_once_over(ann: &Talking, bea: &Talking) {
  let talk = &ann.joined["groupTalk"]["talkId"];
  let path = format!("/rooms/{ROOM}/group-talks/{talk}/invites");
  let (status, answer) =
    post(&ann.on, &path, json!({ "account": HERE, "address": "https://console.test" })).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  let kept = r#"SELECT COALESCE(MAX("message_id"), 0) AS "n" FROM "messages" WHERE "kind" = 'live-invite'"#;
  let message = until_told(bea, kept).await;
  let path = format!("/rooms/{ROOM}/live-invites/{message}/seats");
  let asked = json!({ "account": THERE, "name": "Evan" });
  let (status, answer) = post(&bea.on, &path, asked.clone()).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  let seat = format!("/rooms/{ROOM}/group-talks/{talk}/seats/{}", ann.joined["seat"]);
  let left = json!({ "account": HERE }).to_string();
  let (status, answer) =
    asked_of(&ann.on, "DELETE", &format!("{seat}?by={HERE}"), "application/json", left).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  until("this talk's end", || !ann.on.receiver.group_talks().stands(ROOM)).await;

  assert_eq!(post(&bea.on, &path, asked).await.0, StatusCode::NOT_FOUND);
}

fn handed(text: &str) -> Value {
  json!({
    "origin": "live",
    "senderId": 55,
    "senderName": "tester",
    "sentAt": bmo_receiver::now_ms(),
    "text": text,
    "replyToMessageId": null,
    "via": "road-a",
    "album": null,
    "mode": "bot-account",
    "context": { "tag": null },
    "room": {},
  })
}

#[tokio::test]
async fn a_guests_words_and_a_second_person_s_reach_the_other_server_each_as_their_own() {
  let (mut ann, _) = outside_room(HERE, &[(AGENT, "Ari"), (OTHER, "Ben")]).await;
  let (mut bea, _) = outside_room(THERE, &[(AGENT, "Cleo")]).await;

  ann.starts("Dana").await;

  let code = moved(&ann).await;

  arrives(&mut bea, code).await;
  until("both connected", || !bea.on.receiver.group_talks().far(ROOM).is_empty()).await;

  // Someone else of the server that came in sits and speaks.
  let_in(bea.on.receiver.db(), ROOM, SECOND, THERE).await.unwrap();

  let path = format!("/rooms/{ROOM}/group-talks/{}/seats", bea.joined["groupTalk"]["talkId"]);
  let (status, answer) = post(&bea.on, &path, json!({ "account": SECOND, "name": "Finn" })).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  bea.account = SECOND;
  bea.joined = answer;

  let words = "the hose is by the door";

  bea.says(2, words).await;
  until_told(&ann, &format!(r#"SELECT count(*) AS "n" FROM "messages" WHERE "text" = '{words}'"#)).await;

  // A guest of this server speaks by a link.
  let talk = &ann.joined["groupTalk"]["talkId"];
  let links = format!("/rooms/{ROOM}/group-talks/{talk}/links");
  let (_, made) = post(&ann.on, &links, json!({ "account": HERE })).await;
  let token = made["token"].as_str().unwrap();
  let http = reqwest::Client::new();
  let base = format!("http://{}/api/talk-links/{token}/seats", ann.on.name);
  let sat: Value = http
    .post(&base)
    .bearer_auth(TOKEN)
    .json(&json!({ "name": "Gil" }))
    .send()
    .await
    .unwrap()
    .json()
    .await
    .unwrap();
  let words = "the seeds are in the shed";
  let heard = json!({ "type": "part", "id": 1, "text": words, "from": 0, "to": 33_600, "more": false, "timings": {}, "speaker": null });
  let body = format!(
    "--line\r\ncontent-disposition: form-data; name=\"part\"\r\n\r\n{heard}\r\n\
     --line\r\ncontent-disposition: form-data; name=\"file\"; filename=\"part.wav\"\r\n\
     content-type: audio/wav\r\n\r\nRIFF-sound\r\n--line--\r\n"
  );
  let status = http
    .post(format!("{base}/{}/parts", sat["seat"]))
    .bearer_auth(TOKEN)
    .header("talk-seat", sat["secret"].as_str().unwrap())
    .header("content-type", "multipart/form-data; boundary=line")
    .body(body)
    .send()
    .await
    .unwrap()
    .status();

  assert_eq!(status, StatusCode::OK);

  let there = format!(
    r#"SELECT count(*) AS "n" FROM "messages" WHERE "text" = '{words}' AND "sender_name" = 'Gil'
       AND "sender_id" IN (SELECT "sender_id" FROM "provider_users" WHERE "user_id" LIKE 'federation:guest:%')"#
  );

  until_told(&bea, &there).await;
}

#[tokio::test]
async fn one_with_no_record_of_the_outside_room_joins_a_shared_room_and_the_starting_server_carries_the_words()
 {
  let (mut ann, ann_chat) = outside_room(HERE, &[(AGENT, "Ari"), (OTHER, "Ben")]).await;
  // Another room under the same number, which its name tells apart.
  let (mut bea, _) = room_titled("Orchard", THERE, &[(AGENT, "Cleo")]).await;

  bea.room = 0;

  ann.starts("Dana").await;

  let code = moved(&ann).await;
  let room = arrives(&mut bea, code).await;

  assert_ne!(room, ROOM);
  until("both connected", || !ann.on.receiver.group_talks().far(ROOM).is_empty()).await;

  let words = "Ari, is the gate shut";

  bea.says(1, words).await;
  until("the one called given the turn", || ann.carried(AGENT, words) == 1).await;
  ann.rests().await;
  ann.on.receiver.sends().done().await;

  assert_eq!(said(&ann_chat, words), 0);
  assert!(!ann.on.receiver.group_talks().carried_far(ROOM));
  assert_eq!(ann.transcribed(words).await, 1);
  assert_eq!(bea.transcribed(words).await, 1);
  assert_eq!(ann.carried(AGENT, words), 1);

  let spoken = "The gate is shut and latched.";

  bea.says_aloud(AGENT, spoken).await;
  until_told(&ann, &format!(r#"SELECT count(*) AS "n" FROM "messages" WHERE "text" = '{spoken}'"#)).await;
  ann.on.receiver.sends().done().await;

  assert_eq!((said(&ann_chat, spoken), ann.transcribed(spoken).await), (0, 1));
  assert!(!ann.on.receiver.group_talks().carried_far(ROOM));

  let saying = "the latch is still loose";
  let seat = |on: &Talking| u32::try_from(on.joined["seat"].as_u64().unwrap()).unwrap();
  let ear = sound::listen(&ann.on.receiver, ROOM, seat(&ann)).unwrap();

  sound::say(&bea.on.receiver, room, seat(&bea), saying);
  assert_eq!(words_of(&ear).await.1, saying);
  ann.on.receiver.sends().done().await;
  bea.on.receiver.sends().done().await;

  assert_eq!((said(&ann_chat, saying), ann.transcribed(saying).await), (0, 0));

  let typed = "The gate code is on the board.";

  bea.sends_from(&format!("{AGENT}@live-{room}"), AGENT, typed).await;
  until("the written line on the messenger", || said(&ann_chat, typed) == 1).await;
  ann.on.receiver.sends().done().await;

  let routes = handover::routes(ann.on.receiver.clone(), TOKEN);
  let sql = format!(
    r#"SELECT COALESCE(MAX(d."provider_message_id"), 0) AS "n" FROM "room_deliveries" d
       JOIN "messages" m ON m."chat_id" = d."chat_id" AND m."message_id" = d."message_id"
       WHERE d."chat_id" = {ROOM} AND m."text" = '{typed}'"#
  );
  let copy = until_told(&ann, &sql).await;
  let messages = format!(r#"SELECT count(*) AS "n" FROM "messages" WHERE "chat_id" = {ROOM}"#);
  let before = counted(&ann.on, messages.clone()).await;

  assert_eq!(hand_message(&routes, ROOM, copy, handed(typed)).await, StatusCode::OK);
  assert_eq!(said(&ann_chat, typed), 1);
  assert_eq!(counted(&ann.on, messages).await, before);
  assert_eq!(ann.transcribed(typed).await, 1);
}
