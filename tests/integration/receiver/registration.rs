//! A room's registration read (docs/receiver.md, 「Reading a room's registration」; docs/api.md, 「Rooms」): whether
//! it was added, the providers and the answerers as the receiver holds them, the chat services that read the room
//! in the owner's account alone, whether an agent with no account of its own there can answer it in the owner's
//! account and why not, the administrator's check, the read refused in another account's room he does not govern,
//! and a web unit that cannot judge the caller.

use std::sync::Arc;

use bmo_chat_client::{ChatModeStanding, ChatVoice};
use serde_json::{Value, json};

use crate::integration::common::Scratch;
use crate::integration::common::queue::{Front, get, led_by, put, stood_on};
use crate::integration::common::units::{AGENT, OWNER, StandInChat};

const ROOM: i64 = -100;
// The administrator's account.
const ADMIN: &str = "90";

// A front reaching one chat service that holds the rooms and declares its `human-avatar` mode as given, the room
// read in the modes it states, and the web unit answering for one administrator.
async fn front(scratch: &Scratch, standing: ChatModeStanding, room_modes: Option<&[ChatVoice]>) -> Front {
  let service = StandInChat::new("road-a").holding(&[ROOM, -200]);
  let service = match room_modes {
    Some(modes) => service.room_moding(ROOM, modes),
    None => service,
  };
  let service = Arc::new(service);

  service.moding(ChatVoice::HumanAvatar, standing);

  let front = stood_on(scratch, OWNER, vec![service]).await;

  front.standing.web.admin(ADMIN.to_owned());

  front
}

// The room added on the service.
async fn added(front: &Front) {
  added_by(front, crate::integration::common::units::OWNERS_ACCOUNT).await;
}

// The room added by the account `adder`, which comes to own it.
async fn added_by(front: &Front, adder: i64) {
  let (status, room) = crate::integration::common::queue::added_room_by(
    front,
    adder,
    json!({ "provider": "road-a", "roomId": ROOM }),
  )
  .await;

  assert_eq!(status.as_u16(), 201, "{room}");
  assert_eq!(room["added"], true, "{room}");
}

fn registration_path(room: i64) -> String {
  format!("/rooms/{room}/registration?by={ADMIN}")
}

// The room's answerers' `ownerVoice`.
async fn owner_voice(front: &Front) -> Value {
  let (status, answerers) = get(front, &format!("/rooms/{ROOM}/answerers")).await;

  assert_eq!(status.as_u16(), 200, "{answerers}");

  answerers["ownerVoice"].clone()
}

#[tokio::test]
async fn a_registration_reads_the_addition_the_providers_the_answerers_and_why_the_room_is_read_only() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, ChatModeStanding::Active, Some(&[ChatVoice::HumanReader])).await;

  added_by(&front, ADMIN.parse().unwrap()).await;

  let (status, registration) = get(&front, &registration_path(ROOM)).await;

  assert_eq!(status.as_u16(), 200, "{registration}");
  assert_eq!(registration["room"].as_i64(), Some(ROOM));
  assert_eq!(registration["added"], true);
  assert!(registration.get("mode").is_none(), "{registration}");
  assert_eq!(registration["providers"], json!(["road-a", "record"]));
  assert_eq!(registration["chosen"], true);
  assert_eq!(registration["answerers"]["default"], AGENT);
  assert_eq!(registration["answerers"]["voice"], AGENT);
  assert_eq!(registration["readOnly"], true);
  assert_eq!(registration["readOnlyBy"], json!(["road-a"]));

  // Anyone but the administrator is refused, a room the receiver does not hold is no registration, and nothing on
  // a registration is written.
  assert_eq!(
    get(&front, &format!("/rooms/{ROOM}/registration?by=7")).await.1["code"],
    "not-administrator"
  );
  assert_eq!(get(&front, &registration_path(-999)).await.1["code"], "not-found");
  assert_eq!(put(&front, &registration_path(ROOM), json!({ "mode": "avatar" })).await.0.as_u16(), 404);
}

#[tokio::test]
async fn an_agent_with_no_account_of_its_own_answers_in_the_owners_account_where_the_service_takes_it() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, ChatModeStanding::Active, None).await;

  added(&front).await;

  assert_eq!(
    owner_voice(&front).await["code"],
    "avatar-off",
    "a room added starts with the switch off"
  );

  bmo_receiver::roads::avatar::set(scratch.db(), ROOM, true, 0).await.unwrap();

  assert_eq!(owner_voice(&front).await, Value::Null);
}

#[tokio::test]
async fn the_owners_account_is_said_to_be_out_of_reach_where_the_services_mode_does_not_stand() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, ChatModeStanding::Inactive, None).await;

  added(&front).await;

  let blocked = owner_voice(&front).await;

  assert_eq!(blocked["code"], "owner-voice-inactive", "{blocked}");
  assert_eq!(blocked["provider"], "road-a", "{blocked}");
}

#[tokio::test]
async fn the_owners_account_is_said_to_be_out_of_reach_in_a_room_read_in_the_owners_account_alone() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, ChatModeStanding::Active, Some(&[ChatVoice::HumanReader])).await;

  added(&front).await;

  assert_eq!(owner_voice(&front).await["code"], "room-read-only");
}

#[tokio::test]
async fn the_administrator_reads_another_accounts_registration_only_where_he_heads_its_leaders_unit() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, ChatModeStanding::Active, None).await;

  added(&front).await;
  led_by(&front, ROOM, 81).await;

  let (status, refused) = get(&front, &registration_path(ROOM)).await;

  assert_eq!((status.as_u16(), refused["code"].as_str()), (403, Some("not-room-leader")), "{refused}");

  front.standing.web.heads.lock().unwrap().insert((ADMIN.to_owned(), "81".to_owned()));

  let (status, read) = get(&front, &registration_path(ROOM)).await;

  assert_eq!((status.as_u16(), read["added"].as_bool()), (200, Some(true)), "{read}");
}

#[tokio::test]
async fn a_registration_the_web_unit_cannot_judge_is_refused_502_and_a_by_naming_no_account_400_before_it()
{
  let scratch = Scratch::new().await;
  let front = front(&scratch, ChatModeStanding::Active, None).await;

  added(&front).await;
  front.standing.web.going_down();

  let (status, refused) = get(&front, &format!("/rooms/{ROOM}/registration?by=admin")).await;

  assert_eq!((status.as_u16(), refused["code"].as_str()), (400, Some("bad-request")), "{refused}");

  let (status, refused) = get(&front, &registration_path(ROOM)).await;

  assert_eq!((status.as_u16(), refused["code"].as_str()), (502, Some("upstream-failed")), "{refused}");
}
