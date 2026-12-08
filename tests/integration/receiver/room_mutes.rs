//! A room member's mute over HTTP (docs/rooms.md, 「Mute」; docs/api.md, 「Rooms」): an account the console let in is
//! muted by its record identity and a person a chat service lists by their number in the room, both on the one
//! mute the wake path reads. Whoever governs the room writes it, a write repeated answers the same, and the owner
//! is muted nowhere.

use std::sync::Arc;

use bmo_receiver::relations;
use serde_json::json;

use crate::integration::common::Scratch;
use crate::integration::common::queue::{Front, added_room_by, get, put, remove, stood_on};
use crate::integration::common::units::{OWNER, StandInChat};

const ROOM: i64 = -310;
const ABSENT: i64 = -999_998;
const ADMIN: i64 = 900;
const MEMBER: i64 = 55;
const PERSON: i64 = 7_001;
const OUTSIDER: i64 = 555;
const OWNER_ACCOUNT: i64 = 77;

// A front holding the room on one chat service, the web unit answering account `ADMIN` as the administrator and
// linking the owner's sender to `OWNER_ACCOUNT`.
async fn front(scratch: &Scratch) -> Front {
  let service = Arc::new(StandInChat::new("road-a").holding(&[ROOM]));
  let front = stood_on(scratch, OWNER, vec![service]).await;

  front.standing.web.admin(ADMIN.to_string());
  front.standing.web.linking(OWNER, OWNER_ACCOUNT.to_string());

  let (status, room) = added_room_by(&front, ADMIN, json!({ "provider": "road-a", "roomId": ROOM })).await;

  assert_eq!(status.as_u16(), 201, "{room}");
  scratch
    .run(
      &format!(r#"INSERT INTO "chat_titles" ("chat_id", "title") VALUES ({ROOM}, 'A room')"#),
      vec![],
    )
    .await;

  front
}

fn account_path(account: i64) -> String {
  format!("/rooms/{ROOM}/accounts/{account}/mutes")
}

fn person_path(person: i64) -> String {
  format!("/rooms/{ROOM}/members/{person}/mutes")
}

// The senders muted in the room, as the wake path reads them.
async fn muted_senders(scratch: &Scratch) -> Vec<String> {
  scratch
    .texts(&format!(
      r#"SELECT "user_id"::text FROM "muted_members" WHERE "chat_id" = {ROOM} ORDER BY "user_id""#
    ))
    .await
}

#[tokio::test]
async fn an_account_is_muted_by_its_record_identity_and_a_write_repeated_answers_the_same() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;

  // Unmuted to begin with, and the read makes no identity.
  let (status, read) = get(&front, &format!("{}?by={ADMIN}", account_path(MEMBER))).await;

  assert_eq!(status.as_u16(), 200, "{read}");
  assert_eq!(read, json!({ "muted": false, "mutable": true, "mayWrite": true }));
  assert_eq!(
    scratch
      .texts(r#"SELECT "user_id" FROM "provider_users" WHERE "user_id" = 'account:55'"#)
      .await,
    Vec::<String>::new()
  );

  // Muted twice, each answering the mute as it stands; the row stands under the account's record identity.
  for _ in 0..2 {
    let (status, muted) = put(&front, &account_path(MEMBER), json!({ "by": ADMIN })).await;

    assert_eq!((status.as_u16(), muted), (200, json!({ "muted": true })));
  }

  let (_, identity) = put(&front, &format!("/accounts/{MEMBER}/identity"), json!({})).await;

  assert_eq!(muted_senders(&scratch).await, vec![identity["sender"].to_string()]);
  assert_eq!(
    get(&front, &format!("{}?by={ADMIN}", account_path(MEMBER))).await.1["muted"],
    json!(true)
  );

  // Lifted twice, the same answer each time, and the row gone.
  for _ in 0..2 {
    let (status, lifted) = remove(&front, &format!("{}?by={ADMIN}", account_path(MEMBER))).await;

    assert_eq!((status.as_u16(), lifted), (200, json!({ "muted": false })));
  }

  assert_eq!(muted_senders(&scratch).await, Vec::<String>::new());
}

#[tokio::test]
async fn a_listed_person_is_muted_by_their_number_in_the_room() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;

  let (status, muted) = put(&front, &person_path(PERSON), json!({ "by": ADMIN })).await;

  assert_eq!((status.as_u16(), muted), (200, json!({ "muted": true })));
  assert_eq!(muted_senders(&scratch).await, vec![PERSON.to_string()]);
  assert_eq!(
    get(&front, &format!("{}?by={ADMIN}", person_path(PERSON))).await.1,
    json!({ "muted": true, "mutable": true, "mayWrite": true })
  );

  let (status, lifted) = remove(&front, &format!("{}?by={ADMIN}", person_path(PERSON))).await;

  assert_eq!((status.as_u16(), lifted), (200, json!({ "muted": false })));
  assert_eq!(muted_senders(&scratch).await, Vec::<String>::new());
}

#[tokio::test]
async fn an_administrator_is_muted_nowhere_by_their_account_or_their_number() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;

  front.standing.web.relating(relations::tuple(
    relations::user(OWNER_ACCOUNT),
    relations::ADMIN,
    relations::PLATFORM,
  ));

  for path in [account_path(OWNER_ACCOUNT), person_path(OWNER)] {
    let (status, refused) = put(&front, &path, json!({ "by": ADMIN })).await;

    assert_eq!((status.as_u16(), refused["code"].as_str()), (403, Some("owner-not-muted")), "{refused}");

    let (status, refused) = remove(&front, &format!("{path}?by={ADMIN}")).await;

    assert_eq!((status.as_u16(), refused["code"].as_str()), (403, Some("owner-not-muted")), "{refused}");
    let read = get(&front, &format!("{path}?by={ADMIN}")).await.1;

    // The read says so, so the console offers no switch for him.
    assert_eq!((&read["muted"], &read["mutable"]), (&json!(false), &json!(false)), "{read}");
  }

  assert_eq!(muted_senders(&scratch).await, Vec::<String>::new());
}

#[tokio::test]
async fn only_one_who_governs_the_room_writes_and_a_bad_call_is_refused() {
  let scratch = Scratch::new().await;
  let front = front(&scratch).await;

  // An account that governs no part of the room may not write, and its read says so.
  for path in [account_path(MEMBER), person_path(PERSON)] {
    let (status, refused) = put(&front, &path, json!({ "by": OUTSIDER })).await;

    assert_eq!((status.as_u16(), refused["code"].as_str()), (403, Some("not-room-leader")), "{refused}");

    let (status, refused) = remove(&front, &format!("{path}?by={OUTSIDER}")).await;

    assert_eq!((status.as_u16(), refused["code"].as_str()), (403, Some("not-room-leader")), "{refused}");
    assert_eq!(get(&front, &format!("{path}?by={OUTSIDER}")).await.1["mayWrite"], json!(false));
  }

  assert_eq!(muted_senders(&scratch).await, Vec::<String>::new());

  // A write naming no account, a `by` that is no number and a member that is none are refused.
  let bad = [
    put(&front, &person_path(PERSON), json!({})).await,
    get(&front, &format!("{}?by=admin", person_path(PERSON))).await,
    get(&front, &format!("/rooms/{ROOM}/members/someone/mutes?by={ADMIN}")).await,
    put(&front, &format!("/rooms/{ROOM}/accounts/someone/mutes"), json!({ "by": ADMIN })).await,
  ];

  for (status, refused) in bad {
    assert_eq!((status.as_u16(), refused["code"].as_str()), (400, Some("bad-request")), "{refused}");
  }

  // A room the receiver does not hold has no mutes to read or write.
  let (status, refused) = get(&front, &format!("/rooms/{ABSENT}/members/{PERSON}/mutes?by={ADMIN}")).await;

  assert_eq!((status.as_u16(), refused["code"].as_str()), (404, Some("not-found")), "{refused}");

  let (status, refused) =
    put(&front, &format!("/rooms/{ABSENT}/accounts/{MEMBER}/mutes"), json!({ "by": ADMIN })).await;

  assert_eq!((status.as_u16(), refused["code"].as_str()), (404, Some("not-found")), "{refused}");
}
