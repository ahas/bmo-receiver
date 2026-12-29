//! A room archived and locked (docs/receiver.md, 「Who governs a room」 and 「An archived room」; docs/api.md,
//! 「Rooms」): whoever governs it locks it and opens it again, the administrator a room he added
//! and another account's room only where it is named to him, a room a unit leads its heads', anyone else is
//! refused, a web unit that does not answer who the caller is or whether he heads a leader's unit locks nothing,
//! and while it is locked words the console types into it are refused `room-archived` with nothing kept.

use std::sync::Arc;

use bmo_chat_client::ChatVoice;
use serde_json::json;

use crate::integration::common::Scratch;
use crate::integration::common::queue::{
  Front, added_room_by, get, led_by, led_by_unit, post, put, stood_on,
};
use crate::integration::common::units::{AGENT, OWNER, OWNERS_ACCOUNT, StandInChat, registration};

const ROOM: i64 = -100;
// The administrator's account, which can own a supervisor and so lead a room.
const ADMIN: &str = "90";

// A front reaching one chat service that holds the room, the web unit answering for one administrator.
async fn front(scratch: &Scratch) -> Front {
  added_by(scratch, OWNERS_ACCOUNT).await
}

// The same front, the room added by the account `adder`, which comes to own it.
async fn added_by(scratch: &Scratch, adder: i64) -> Front {
  let service = Arc::new(StandInChat::new("road-a").holding(&[ROOM]));
  let front = stood_on(scratch, OWNER, vec![service]).await;

  front.standing.web.admin(ADMIN.to_owned());

  let (status, room) = added_room_by(&front, adder, json!({ "provider": "road-a", "roomId": ROOM })).await;

  assert_eq!(status.as_u16(), 201, "{room}");
  scratch
    .run(
      &format!(r#"INSERT INTO "chat_titles" ("chat_id", "title") VALUES ({ROOM}, 'A room')"#),
      vec![],
    )
    .await;

  front
}

// The messages the store keeps for the room.
async fn kept(scratch: &Scratch) -> usize {
  scratch
    .texts(&format!(r#"SELECT "text" FROM "messages" WHERE "chat_id" = {ROOM}"#))
    .await
    .len()
}

#[tokio::test]
async fn the_administrator_locks_a_room_he_added_and_opens_it_again_and_a_locked_room_takes_no_words() {
  let scratch = Scratch::new().await;
  let front = added_by(&scratch, ADMIN.parse().unwrap()).await;
  let path = format!("/rooms/{ROOM}/archive");

  let (status, open) = get(&front, &path).await;

  assert_eq!(status.as_u16(), 200, "{open}");
  assert_eq!(open, json!({ "room": ROOM, "archivedAt": null, "archivedBy": null }));

  // Anyone but the administrator or the room's leader is refused, and nothing is locked.
  let (status, refused) = put(&front, &format!("{path}?by=7"), json!({ "archived": true })).await;

  assert_eq!((status.as_u16(), refused["code"].as_str()), (403, Some("not-room-leader")), "{refused}");
  assert_eq!(get(&front, &path).await.1["archivedAt"], json!(null));

  let (status, locked) = put(&front, &format!("{path}?by={ADMIN}"), json!({ "archived": true })).await;

  assert_eq!(status.as_u16(), 200, "{locked}");
  assert!(locked["archivedAt"].is_i64(), "{locked}");
  assert_eq!(locked["archivedBy"], ADMIN);

  // Words typed into the locked room are refused before anything is kept.
  let before = kept(&scratch).await;
  let (status, refused) = post(
    &front,
    &format!("/rooms/{ROOM}/words"),
    json!({ "account": OWNERS_ACCOUNT, "name": "owner-a", "text": "Hello" }),
  )
  .await;

  assert_eq!((status.as_u16(), refused["code"].as_str()), (409, Some("room-archived")), "{refused}");
  assert_eq!(kept(&scratch).await, before);

  // Opened again, the room stands as it did and takes words.
  let (status, opened) = put(&front, &format!("{path}?by={ADMIN}"), json!({ "archived": false })).await;

  assert_eq!(status.as_u16(), 200, "{opened}");
  assert_eq!(opened["archivedAt"], json!(null));

  let (status, said) = post(
    &front,
    &format!("/rooms/{ROOM}/words"),
    json!({ "account": OWNERS_ACCOUNT, "name": "owner-a", "text": "Hello" }),
  )
  .await;

  assert_eq!(status.as_u16(), 201, "{said}");
}

#[tokio::test]
async fn a_rooms_leaders_say_whether_a_persons_account_alone_reads_it() {
  for (voice, silent, persons) in [
    (ChatVoice::HumanReader, false, true),
    (ChatVoice::BotAccount, false, false),
    (ChatVoice::BotAccount, true, true),
  ] {
    let scratch = Scratch::new().await;
    let service = Arc::new(StandInChat::new("road-a").holding(&[ROOM]).room_moding(ROOM, &[voice]));
    let front = stood_on(&scratch, OWNER, vec![service.clone()]).await;

    if silent {
      service.hush();
    }

    let (status, leaders) = get(&front, &format!("/rooms/{ROOM}/leaders")).await;

    assert_eq!(status.as_u16(), 200, "{leaders}");
    assert_eq!(leaders["personsAccount"], json!(persons), "{voice:?}, silent: {silent}");
  }
}

#[tokio::test]
async fn a_room_the_receiver_does_not_hold_is_not_archived() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;
  let (status, refused) =
    put(&front, &format!("/rooms/-999/archive?by={ADMIN}"), json!({ "archived": true })).await;

  assert_eq!((status.as_u16(), refused["code"].as_str()), (404, Some("not-found")), "{refused}");
}

#[tokio::test]
async fn the_owner_of_a_supervisor_the_room_names_leads_it_and_locks_it() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;
  let mut own = registration("agent-c", "Agent C", vec!["agent-c"], None);

  own.row.insert("ownerAccount".to_owned(), json!(81));
  front
    .standing
    .agency
    .registering(vec![registration(AGENT, "Agent A", vec!["agent-a"], None), own]);

  let (status, named) =
    put(&front, &format!("/rooms/{ROOM}/supervisors"), json!({ "supervisors": ["agent-c"] })).await;

  assert_eq!(status.as_u16(), 200, "{named}");

  let (status, leaders) = get(&front, &format!("/rooms/{ROOM}/leaders")).await;

  assert_eq!(status.as_u16(), 200, "{leaders}");
  assert_eq!(leaders, json!({ "room": ROOM, "leaders": [81], "units": [], "personsAccount": false }));

  // The leader locks the room; another account does not.
  let path = format!("/rooms/{ROOM}/archive");

  assert_eq!(put(&front, &format!("{path}?by=82"), json!({ "archived": true })).await.0.as_u16(), 403);

  // A head of the leader's unit locks it as well.
  front.standing.web.heads.lock().unwrap().insert(("83".to_owned(), "81".to_owned()));

  let (status, by_head) = put(&front, &format!("{path}?by=83"), json!({ "archived": true })).await;

  assert_eq!(status.as_u16(), 200, "{by_head}");
  assert_eq!(by_head["archivedBy"], "83");
  assert_eq!(
    put(&front, &format!("{path}?by=83"), json!({ "archived": false })).await.0.as_u16(),
    200
  );

  let (status, locked) = put(&front, &format!("{path}?by=81"), json!({ "archived": true })).await;

  assert_eq!(status.as_u16(), 200, "{locked}");
  assert_eq!(locked["archivedBy"], "81");
}

#[tokio::test]
async fn the_administrator_locks_another_accounts_room_only_as_its_leader_or_a_head_of_its_leaders_unit() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;
  let path = format!("/rooms/{ROOM}/archive");

  led_by(&front, ROOM, 81).await;

  // Another account's room is not the administrator's, and nothing is locked.
  let (status, refused) = put(&front, &format!("{path}?by={ADMIN}"), json!({ "archived": true })).await;

  assert_eq!((status.as_u16(), refused["code"].as_str()), (403, Some("not-room-leader")), "{refused}");
  assert_eq!(get(&front, &path).await.1["archivedAt"], json!(null));

  // Heading the leader's unit, he governs it.
  front.standing.web.heads.lock().unwrap().insert((ADMIN.to_owned(), "81".to_owned()));

  let (status, locked) = put(&front, &format!("{path}?by={ADMIN}"), json!({ "archived": true })).await;

  assert_eq!((status.as_u16(), locked["archivedBy"].as_str()), (200, Some(ADMIN)), "{locked}");

  // Leading it, he governs it with no unit headed.
  front.standing.web.heads.lock().unwrap().clear();
  led_by(&front, ROOM, ADMIN.parse().unwrap()).await;

  let (status, opened) = put(&front, &format!("{path}?by={ADMIN}"), json!({ "archived": false })).await;

  assert_eq!((status.as_u16(), opened["archivedAt"].clone()), (200, json!(null)), "{opened}");
}

#[tokio::test]
async fn a_room_whose_supervisor_is_filed_under_a_unit_is_that_units_heads_and_not_the_administrators() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;
  let path = format!("/rooms/{ROOM}/archive");

  led_by_unit(&front, ROOM, 7).await;

  // The room's leaders answer the unit, as the check that refuses the administrator reads it.
  let (status, leaders) = get(&front, &format!("/rooms/{ROOM}/leaders")).await;

  assert_eq!(status.as_u16(), 200, "{leaders}");
  assert_eq!(leaders, json!({ "room": ROOM, "leaders": [], "units": [7], "personsAccount": false }));

  let (status, refused) = put(&front, &format!("{path}?by={ADMIN}"), json!({ "archived": true })).await;

  assert_eq!((status.as_u16(), refused["code"].as_str()), (403, Some("not-room-leader")), "{refused}");
  assert_eq!(get(&front, &path).await.1["archivedAt"], json!(null));

  front.standing.web.unit_heads.lock().unwrap().insert(("83".to_owned(), 7));

  let (status, locked) = put(&front, &format!("{path}?by=83"), json!({ "archived": true })).await;

  assert_eq!((status.as_u16(), locked["archivedBy"].as_str()), (200, Some("83")), "{locked}");
}

#[tokio::test]
async fn a_lock_in_a_led_room_the_store_cannot_judge_is_refused_as_a_call_that_did_not_reach() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;
  let path = format!("/rooms/{ROOM}/archive");

  led_by(&front, ROOM, 81).await;
  front.standing.web.going_down();

  let (status, refused) = put(&front, &format!("{path}?by=83"), json!({ "archived": true })).await;

  assert_eq!((status.as_u16(), refused["code"].as_str()), (502, Some("upstream-failed")), "{refused}");
  assert!(refused["error"].as_str().unwrap().contains("relations/"), "{refused}");
}

#[tokio::test]
async fn a_lock_the_web_unit_cannot_judge_is_refused_as_a_call_that_did_not_reach_and_locks_nothing() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;
  let path = format!("/rooms/{ROOM}/archive");

  front.standing.web.going_down();

  let (status, refused) = put(&front, &format!("{path}?by={ADMIN}"), json!({ "archived": true })).await;

  assert_eq!((status.as_u16(), refused["code"].as_str()), (502, Some("upstream-failed")), "{refused}");
  assert!(refused["error"].as_str().unwrap().contains("relations/"), "{refused}");
  assert_eq!(get(&front, &path).await.1["archivedAt"], json!(null));
}

#[tokio::test]
async fn a_lock_where_the_store_serves_no_relation_route_is_refused_as_a_call_that_did_not_reach() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;
  let path = format!("/rooms/{ROOM}/archive");

  led_by(&front, ROOM, 81).await;
  *front.standing.web.relations_unserved.lock().unwrap() = true;

  // Its leader is not told no: a store that answers 404 has not judged, and nothing is locked.
  let (status, refused) = put(&front, &format!("{path}?by=81"), json!({ "archived": true })).await;

  assert_eq!((status.as_u16(), refused["code"].as_str()), (502, Some("upstream-failed")), "{refused}");
  assert_eq!(get(&front, &path).await.1["archivedAt"], json!(null));
}
