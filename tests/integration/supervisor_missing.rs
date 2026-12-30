//! A deployment whose default answerer has no supervisor yet (docs/wake.md, 「No supervisor yet」): who may add
//! it, what a room and an instruction are told until then, what waits for it, and what answers once it is added
//! with no restart.

use std::sync::Arc;

use axum::http::StatusCode;
use bmo_receiver::chat::instructions::{Queued, deliver_pending, queue};
use bmo_receiver::now_ms;
use bmo_receiver::receiver::{Context, NotReceived, Room, rows};
use receiver_ports::agency::FieldRefusal;
use serde_json::{Value, json};

use crate::integration::common::Scratch;
use crate::integration::common::helpers::inbound;
use crate::integration::common::queue::{Front, get, keyed, post, stood_waking};
use crate::integration::common::units::{AGENT, OWNER, StandInChat, registration};
use crate::integration::owed_replies::Recorded;

const ROOM: i64 = -161;
const PERSON: i64 = 4243;
const ADMINISTRATOR: i64 = 77;
const MEMBER: i64 = 500;

async fn bench(scratch: &Scratch) -> (Front, Arc<StandInChat>) {
  let chat = Arc::new(StandInChat::new("road-a").holding(&[ROOM]));
  let front = stood_waking(scratch, vec![chat.clone()]).await;

  *front.standing.agency.no_default.lock().unwrap() = true;
  front.standing.web.admin(ADMINISTRATOR.to_string());
  front.standing.web.linking(PERSON, PERSON.to_string());
  rows::allow_chat(scratch.db(), ROOM).await.unwrap();

  (front, chat)
}

fn first(name: &str, account: i64) -> Value {
  json!({
    "name": name,
    "label": "Agent A",
    "provider": "provider-a",
    "model": "model-a",
    "room": "A room of its own",
    "ownerAccount": account,
    "persona": "Speaks briefly.",
  })
}

async fn said(front: &Front, message: i64) -> Result<(), NotReceived> {
  let room = Room {
    identity: Some(7),
    private_to: Some(PERSON),
    sealed: false,
  };

  front
    .receiver()
    .message(&inbound(ROOM, message, PERSON, "are you there?"), &Context::default(), room)
    .await
}

#[tokio::test]
async fn the_default_answerers_supervisor_is_added_by_an_administrator_alone() {
  let scratch = Scratch::new().await;
  let (front, _chat) = bench(&scratch).await;

  for name in [AGENT.to_owned(), format!(" {AGENT} ")] {
    let (status, answer) = keyed(&front, MEMBER, "POST", "/supervisors", Some(first(&name, MEMBER))).await;

    assert_eq!((status, &answer["code"]), (StatusCode::FORBIDDEN, &json!("forbidden")), "{answer}");
  }

  assert!(front.standing.agency.added_rows.lock().unwrap().is_empty());

  let (status, answer) =
    keyed(&front, ADMINISTRATOR, "POST", "/supervisors", Some(first(AGENT, ADMINISTRATOR))).await;

  assert_eq!(status, StatusCode::CREATED, "{answer}");
  assert_eq!(
    front.standing.agency.added_rows.lock().unwrap()[0].persona.as_deref(),
    Some("Speaks briefly.")
  );
  assert!(
    front.standing.gate.copied.lock().unwrap().is_empty(),
    "no options are copied onto themselves"
  );

  let (status, private) = get(&front, &format!("/accounts/{ADMINISTRATOR}/private-room")).await;

  assert_eq!(status, StatusCode::OK, "{private}");
  assert_eq!(private["room"], answer["room"]["id"]);
}

#[tokio::test]
async fn a_room_is_told_once_that_no_supervisor_stands_and_is_answered_once_one_is_added() {
  let scratch = Scratch::new().await;
  let (front, chat) = bench(&scratch).await;

  *front.standing.agency.unlisted.lock().unwrap() = true;
  assert!(said(&front, 1).await.is_err());
  assert!(chat.sent().is_empty(), "a list that cannot be read says nothing: {:?}", chat.sent());
  *front.standing.agency.unlisted.lock().unwrap() = false;
  front.receiver().forget_agents();

  said(&front, 2).await.unwrap();
  said(&front, 3).await.unwrap();
  assert_eq!(chat.sent().len(), 1, "{:?}", chat.sent());
  assert!(front.standing.taken.handed().is_empty());

  let (status, answer) = post(&front, "/supervisors", first(AGENT, ADMINISTRATOR)).await;

  assert_eq!(status, StatusCode::CREATED, "{answer}");

  said(&front, 4).await.unwrap();
  assert_eq!(front.standing.taken.handed().len(), 1);
  assert_eq!(chat.sent().len(), 1);
}

#[tokio::test]
async fn an_instruction_waits_for_the_supervisor_and_one_with_no_room_is_refused_as_missing_it() {
  let scratch = Scratch::new().await;
  let (front, _chat) = bench(&scratch).await;
  let rooms = Recorded::default();
  let mut last = 0;
  let unroomed = json!({ "sort": "watch", "said": { "order": "look again" } });

  let (status, answer) = post(&front, "/instructions", unroomed).await;

  assert_eq!(
    (status, &answer["code"]),
    (StatusCode::CONFLICT, &json!("supervisor-missing")),
    "{answer}"
  );

  scratch
    .run(
      r#"INSERT INTO "room_supervisors" ("chat_id", "supervisor") VALUES ($1, $2)"#,
      vec![ROOM.into(), AGENT.into()],
    )
    .await;

  let waiting = queue(scratch.db(), AGENT, ROOM, "a reminder", &Queued::default()).await.unwrap();

  deliver_pending(&front.receiver(), &rooms, &mut last, now_ms(), 0).await.unwrap();
  assert!(rooms.handed.lock().unwrap().is_empty());

  let (status, answer) = post(&front, "/supervisors", first(AGENT, ADMINISTRATOR)).await;

  assert_eq!(status, StatusCode::CREATED, "{answer}");

  deliver_pending(&front.receiver(), &rooms, &mut last, now_ms(), 0).await.unwrap();
  assert_eq!(*rooms.handed.lock().unwrap(), [waiting]);
}

#[tokio::test]
async fn an_owners_command_is_read_off_the_name_registered_since_the_start() {
  let scratch = Scratch::new().await;
  let (front, _chat) = bench(&scratch).await;
  let receiver = front.receiver();
  let command = |message| inbound(OWNER, message, OWNER, "Agent Z notice:restart:off");
  let room = Room {
    identity: Some(7),
    private_to: Some(OWNER),
    sealed: false,
  };

  assert!(receiver.message_kept(&command(1), &Context::default(), room).await.unwrap());

  front.standing.agency.registering(vec![registration(AGENT, "Agent Z", vec![], None)]);
  receiver.forget_agents();

  assert!(!receiver.message_kept(&command(2), &Context::default(), room).await.unwrap());
}

#[tokio::test]
async fn an_installed_persona_goes_to_the_agency_and_its_refusal_leaves_no_room() {
  let scratch = Scratch::new().await;
  let (front, _chat) = bench(&scratch).await;
  let mut asked = first(AGENT, ADMINISTRATOR);

  asked.as_object_mut().unwrap().remove("persona");
  asked["personaItem"] = json!("cast/persona/guide");
  *front.standing.agency.refusing.lock().unwrap() = Some(FieldRefusal {
    field: "personaItem".to_owned(),
    error: "The account holds no such persona.".to_owned(),
  });

  let (status, answer) = post(&front, "/supervisors", asked.clone()).await;

  assert_eq!((status, &answer["code"]), (StatusCode::BAD_REQUEST, &json!("persona-item")), "{answer}");
  assert_eq!(scratch.count(r#"SELECT COUNT(*) FROM "room_supervisors""#, vec![]).await, 0);
  assert_eq!(scratch.count(r#"SELECT COUNT(*) FROM "provider_rooms""#, vec![]).await, 0);

  *front.standing.agency.refusing.lock().unwrap() = None;

  let (status, answer) = post(&front, "/supervisors", asked).await;

  assert_eq!(status, StatusCode::CREATED, "{answer}");
  assert_eq!(
    front.standing.agency.added_rows.lock().unwrap().last().unwrap().persona_item.as_deref(),
    Some("cast/persona/guide")
  );
}
