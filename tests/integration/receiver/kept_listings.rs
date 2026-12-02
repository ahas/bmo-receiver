//! What a chat service lists is answered off the last listing kept in the store and read again beside the call
//! (`docs/receiver.md`, 「A listing is read beside the call」): a room and the room's whole list answer while the
//! road that lists the room's members answers nothing, one room is listed once a span however many readings ask,
//! a change of members reaches the answer within a span of it, and a listing too old to answer with — or a road
//! that refuses to list at all — calls nobody in and lets no one read.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::StatusCode;
use bmo_chat_client::{ChatCapability, ChatMember};
use bmo_receiver::listings::{Asked, Spans};
use bmo_receiver::receiver::wake::agents;
use bmo_receiver::roads::providers;
use serde_json::json;

use crate::integration::common::Scratch;
use crate::integration::common::queue::{Front, get, stood_keeping_for};
use crate::integration::common::units::{StandInChat, registration};

const ROOM: i64 = -910;
const OTHER: i64 = -911;
const ROAD: &str = "chat-a";
// The supervisor standing in the room only through its account there, and the number that account wears.
const ACCOUNTED: &str = "agent-c";
const ACCOUNT: i64 = 7_001;
// The moment a reading that waits on nothing takes: a tenth of the span the tests list within.
const QUICK: Duration = Duration::from_millis(400);

// The spans a test of a listing keeps: a listing is asked in a moment, a reading waits a moment for the first of
// a room, and each span stands long enough that readings run one after another fall inside it.
fn spans() -> Spans {
  Spans {
    members: Duration::from_millis(600),
    pages: Duration::from_millis(600),
    ask: Duration::from_millis(250),
    wait: Duration::from_millis(120),
    first: Duration::from_millis(120),
    failed: Duration::from_millis(80),
    stale: Duration::from_secs(30),
  }
}

fn member(person: i64, name: &str) -> ChatMember {
  ChatMember {
    person: Some(person),
    name: name.to_owned(),
    status_message: None,
  }
}

// The capabilities a screen's listings and a room's members all stand declared by.
const LISTS: &[ChatCapability] =
  &[ChatCapability::MemberList, ChatCapability::RoomList, ChatCapability::ContactList];

// The front standing on one chat service holding both rooms, each titled and chosen onto it, with the one
// supervisor the agency registers standing in the room by its account alone.
async fn front(scratch: &Scratch, chat: Arc<StandInChat>, given: Spans) -> Front {
  let front = stood_keeping_for(scratch, vec![chat], given).await;

  for room in [ROOM, OTHER] {
    scratch
      .run(
        &format!(r#"INSERT INTO "chat_titles" ("chat_id", "title") VALUES ({room}, 'Listed Room')"#),
        vec![],
      )
      .await;
    providers::choose(scratch.db(), room, &[ROAD.to_owned()]).await.unwrap();
  }

  let mut standing = registration(ACCOUNTED, "Accounted", vec![ACCOUNTED], None);

  standing.row.insert("ownerAccount".to_owned(), json!(72));
  standing
    .row
    .insert("accounts".to_owned(), json!([{ "service": ROAD, "number": ACCOUNT.to_string() }]));

  front.standing.agency.registering(vec![standing]);

  front
}

// The supervisors answering the room, which none of them names: only a listing can call any of them in.
async fn answerers(front: &Front) -> Vec<String> {
  agents::named_designated(&front.receiver(), ROOM, Asked::Wake)
    .await
    .unwrap()
    .into_iter()
    .map(|agent| agent.name)
    .collect()
}

// The room listed with `person` standing in it, and the same room listed empty afterwards.
fn room_of(members: Vec<ChatMember>, others: Vec<ChatMember>) -> Arc<StandInChat> {
  Arc::new(
    StandInChat::new(ROAD)
      .holding(&[ROOM, OTHER])
      .canning(LISTS)
      .membering(ROOM, members)
      .membering(OTHER, others),
  )
}

#[tokio::test]
async fn the_room_list_and_a_room_answer_while_their_road_lists_nothing() {
  let scratch = Scratch::new().await;
  let quiet = Arc::new(
    StandInChat::new(ROAD)
      .holding(&[ROOM, OTHER])
      .canning(LISTS)
      .listing_silent()
      .membering(ROOM, vec![]),
  );
  let front = front(&scratch, quiet.clone(), spans()).await;

  let began = Instant::now();
  let (status, list) = get(&front, "/rooms").await;
  let whole = began.elapsed();

  assert_eq!(status, StatusCode::OK, "{list}");
  assert!(whole < QUICK, "the room list waited {whole:?} on a road that lists nothing");

  let began = Instant::now();
  let (status, room) = get(&front, &format!("/rooms/{ROOM}")).await;
  let read = began.elapsed();

  assert_eq!(status, StatusCode::OK, "{room}");
  assert!(read < QUICK, "a room waited {read:?} on a road that lists nothing");

  // Who leads the room is read narrow while its road lists nothing: no supervisor is called in by an account the
  // road would have listed, and the room's own record names none.
  let (status, leaders) = get(&front, &format!("/rooms/{ROOM}/leaders")).await;

  assert_eq!(status, StatusCode::OK, "{leaders}");
  assert_eq!(leaders["leaders"], json!([]), "a road that lists nothing calls no supervisor in");

  // A screen's list of nothing kept yet is answered with the plain sentence that it is being read, and within the
  // bound the reading says it will wait — not with a wait on the road.
  for path in [
    format!("/rooms/{ROOM}/members"),
    format!("/providers/{ROAD}/rooms"),
    format!("/providers/{ROAD}/contacts"),
  ] {
    let began = Instant::now();
    let (status, answer) = get(&front, &path).await;

    assert_eq!((status.as_u16(), answer["code"].as_str()), (503, Some("not-ready")), "{path}: {answer}");
    assert!(answer["error"].as_str().is_some_and(|said| !said.is_empty()), "{path}: {answer}");
    assert!(began.elapsed() < QUICK, "{path} waited {:?}", began.elapsed());
  }
}

#[tokio::test]
async fn a_rooms_members_are_listed_once_a_span_however_many_readings_ask() {
  let scratch = Scratch::new().await;
  let chat = room_of(vec![member(ACCOUNT, "Person One")], vec![member(7_500, "Person Two")]);
  let front = front(&scratch, chat.clone(), spans()).await;
  let asked = || chat.members_asked.lock().unwrap().clone();

  for _ in 0..4 {
    assert_eq!(
      agents::room_members(&front.receiver(), ROOM, Asked::Wake).await.unwrap().1,
      vec![ACCOUNT]
    );
    assert_eq!(
      agents::room_members(&front.receiver(), OTHER, Asked::Audience).await.unwrap().1,
      vec![7_500]
    );
  }

  assert_eq!(
    asked(),
    vec![ROOM, OTHER],
    "eight readings of two rooms listed each room once, each its own list"
  );

  tokio::time::sleep(Duration::from_millis(700)).await;

  assert!(agents::room_members(&front.receiver(), ROOM, Asked::Wake).await.is_some());

  // The ask of a room past its span goes beside the reading, so its own answer stands until it comes in.
  for _ in 0..10 {
    if asked().len() > 2 {
      break;
    }

    tokio::time::sleep(Duration::from_millis(20)).await;
  }

  assert_eq!(asked(), vec![ROOM, OTHER, ROOM], "past its span the room is listed again, and once");
}

#[tokio::test]
async fn a_room_never_listed_answers_from_the_people_its_own_record_names() {
  let scratch = Scratch::new().await;
  let quiet = Arc::new(StandInChat::new(ROAD).holding(&[ROOM]).canning(LISTS).listing_silent());
  let front = front(&scratch, quiet.clone(), spans()).await;
  // The receiver's own record knows the person stood there: their words came in on that road.
  scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via")
         VALUES (-910, 1, 7001, 'Person One', 1000, 'Here', 'chat-a')"#,
      vec![],
    )
    .await;

  assert_eq!(
    agents::room_members(&front.receiver(), ROOM, Asked::Wake).await.unwrap().1,
    vec![ACCOUNT],
    "a room never listed answers with the one sender its own record keeps there"
  );
  assert_eq!(
    answerers(&front).await,
    vec![ACCOUNTED.to_owned()],
    "and that answer calls its supervisor in, as a listing would"
  );
}

#[tokio::test]
async fn a_road_that_refuses_to_list_members_calls_no_one_in_even_where_its_record_names_them() {
  let scratch = Scratch::new().await;
  // The service holds the room and answers what it says of it, but declares no member list at all.
  let unlisting = Arc::new(StandInChat::new(ROAD).holding(&[ROOM]).canning(&[]));
  let front = front(&scratch, unlisting.clone(), spans()).await;

  scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via")
         VALUES (-910, 1, 7001, 'Person One', 1000, 'Here', 'chat-a')"#,
      vec![],
    )
    .await;

  assert_eq!(
    agents::room_members(&front.receiver(), ROOM, Asked::Wake).await,
    None,
    "a road that will not list members lets nothing answer, not the people the record names"
  );
  assert!(answerers(&front).await.is_empty(), "and it calls nobody in");
}

#[tokio::test]
async fn a_member_who_leaves_the_room_stops_answering_it_within_a_span() {
  let scratch = Scratch::new().await;
  let chat = room_of(vec![member(ACCOUNT, "Person One")], vec![]);
  let front = front(&scratch, chat.clone(), spans()).await;

  assert_eq!(
    answerers(&front).await,
    vec![ACCOUNTED.to_owned()],
    "the account standing in the room answers it"
  );

  chat.relisting(ROOM, vec![]);

  assert_eq!(
    answerers(&front).await,
    vec![ACCOUNTED.to_owned()],
    "within its span the room is still answered off the listing kept, with no wait on the road"
  );

  tokio::time::sleep(Duration::from_millis(700)).await;

  // The reading past the span answers off what stands kept and asks again beside itself; the next reading takes
  // the new list, so a member who left keeps the room for no longer than a span and the ask of it.
  assert_eq!(answerers(&front).await, vec![ACCOUNTED.to_owned()]);

  for _ in 0..10 {
    tokio::time::sleep(Duration::from_millis(20)).await;

    if answerers(&front).await.is_empty() {
      break;
    }
  }

  assert!(answerers(&front).await.is_empty(), "the member who left answers the room no longer");
}

#[tokio::test]
async fn a_listing_too_old_to_answer_with_calls_no_one_in_while_the_road_is_out_of_reach() {
  let scratch = Scratch::new().await;
  let chat = room_of(vec![member(ACCOUNT, "Person One")], vec![]);
  // Past the bound the policy names, a kept list answers nothing at all.
  let given = Spans {
    stale: Duration::from_millis(500),
    ..spans()
  };
  let front = front(&scratch, chat.clone(), given).await;

  assert_eq!(
    answerers(&front).await,
    vec![ACCOUNTED.to_owned()],
    "while the road answers the list does"
  );

  chat.hush();

  for _ in 0..4 {
    tokio::time::sleep(Duration::from_millis(250)).await;
  }

  assert_eq!(
    answerers(&front).await,
    Vec::<String>::new(),
    "a listing the road has not answered for longer than its bound lets nobody answer the room"
  );
  assert_eq!(
    agents::room_members(&front.receiver(), ROOM, Asked::Wake).await,
    None,
    "and it is read as no list at all, not as the people the record names there"
  );
}
