//! A supervisor's account leaving a room and coming back (docs/wake.md, 「Who reaches the session」): told by the
//! line a chat service hands over, by the members it lists and by what it answers as the service starts.

use std::sync::Arc;
use std::time::Duration;

use bmo_chat_client::{
  ChatCapability, ChatMember, ChatReceiver, ErrorCode, HandedMessage, InboundChatContext, MessageLine,
  MessageOrigin, RoomFacts,
};
use bmo_receiver::chat::reply::{self, OutgoingReply, Speaking, Voiceless, send_reply};
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::listings::Asked;
use bmo_receiver::receiver::wake::agents;
use bmo_receiver::receiver::{Room, figures, rows, standings};
use bmo_receiver::roads::{Road, Roads, providers};
use serde_json::{Value, json};

use crate::integration::common::Scratch;
use crate::integration::common::units::{
  ADDRESS, AGENT, StandInChat, Standing, deployment, owned_by, registration, standing, unrun_over, woken,
};

const ROOM: i64 = -180;
const ROAD: &str = "road-a";
const OWN: i64 = 7_070;
const OWNERS_NUMBER: i64 = 9_418;
const SUPERVISOR: &str = "agent-b";

fn member(number: i64) -> ChatMember {
  ChatMember {
    person: Some(number),
    name: String::new(),
    status_message: None,
  }
}

struct Stood {
  scratch: Scratch,
  _data: tempfile::TempDir,
  chat: Arc<StandInChat>,
  standing: Standing,
}

impl Stood {
  // A group room on a stand-in service naming the supervisor, which holds `account` there where one is given. The
  // service lists no members, so only what a test tells reaches the record.
  async fn with(account: Option<i64>, bound: bool) -> Self {
    Self::on(StandInChat::new(ROAD), account, bound).await
  }

  async fn on(chat: StandInChat, account: Option<i64>, bound: bool) -> Self {
    let scratch = Scratch::new().await;
    let data = tempfile::tempdir().unwrap();
    let chat = Arc::new(chat.holding(&[ROOM]));
    let roads = |services| Roads::new(services).waiting_within(Duration::from_millis(200));
    let given = deployment();
    let standing =
      woken(unrun_over(scratch.db(), DataRoot::new(data.path()), vec![chat.clone()], given, roads));
    let mut agent = owned_by(registration(SUPERVISOR, "Agent B", vec![SUPERVISOR], None), 86);

    if let Some(account) = account {
      let accounts = json!([{ "service": ROAD, "number": account.to_string() }]);
      agent.row.insert("accounts".to_owned(), accounts);
    }

    if bound {
      agent.row.insert("boundRoom".to_owned(), json!(ROOM));
    }

    standing
      .agency
      .registering(vec![registration(AGENT, "Agent A", vec![ADDRESS], None), agent]);
    standing.web.linking(OWNERS_NUMBER, "86".to_owned());
    rows::add_supervisor(scratch.db(), ROOM, SUPERVISOR).await.unwrap();

    Self {
      scratch,
      _data: data,
      chat,
      standing,
    }
  }

  async fn named(&self) -> Vec<String> {
    figures::answerers(self.scratch.db(), ROOM).await.unwrap()
  }

  async fn gone(&self) -> Vec<String> {
    standings::gone(self.scratch.db(), ROOM, ROAD).await.unwrap()
  }

  async fn listed(&self, members: &[i64], asked_at: i64) {
    standings::members_listed(&self.standing.receiver, ROOM, ROAD, members, asked_at)
      .await
      .unwrap();
  }

  async fn hand_over(&self, message_id: i64, origin: MessageOrigin, line: MessageLine) {
    let message = HandedMessage {
      origin,
      sender_id: None,
      sender_name: "tester".into(),
      sent_at: 1_760_000_000,
      text: "a line".into(),
      line: Some(line),
      reply_to_message_id: None,
      via: ROAD.into(),
      album: None,
      mode: serde_json::from_value(json!("direct")).unwrap(),
      context: InboundChatContext::default(),
      room: RoomFacts::default(),
      files: vec![],
      gathering: false,
      gather_failure: None,
    };

    self.standing.receiver.hand_over(ROOM, message_id, None, message).await.unwrap();
  }
}

fn line(code: &str, fields: Value) -> MessageLine {
  MessageLine {
    code: code.into(),
    fields: serde_json::from_value(fields).unwrap(),
  }
}

fn went(number: i64) -> MessageLine {
  line("person-left", json!({ "person": { "senderId": number, "name": "tester" } }))
}

fn came(number: i64) -> MessageLine {
  line("people-joined", json!({ "people": [{ "senderId": number, "name": "tester" }] }))
}

// The room is held by the name alone, so the line bringing the supervisor back is taken for a room nothing holds.
#[tokio::test]
async fn a_handed_line_takes_a_bound_supervisor_off_the_room_and_its_return_names_it_again() {
  let stood = Stood::with(Some(OWN), true).await;

  stood.hand_over(1, MessageOrigin::History, went(OWN)).await;
  assert_eq!(stood.named().await, [SUPERVISOR]);

  stood.hand_over(2, MessageOrigin::Live, went(OWN)).await;
  assert!(stood.named().await.is_empty());
  assert_eq!(stood.gone().await, [SUPERVISOR]);

  // What the list says of the same leaving keeps the name it is to come back under.
  stood.listed(&[], bmo_receiver::now_ms()).await;
  stood.hand_over(3, MessageOrigin::Live, came(OWN)).await;
  assert_eq!(stood.named().await, [SUPERVISOR]);
  assert!(stood.gone().await.is_empty());
}

#[tokio::test]
async fn a_line_already_kept_changes_nothing() {
  let stood = Stood::with(Some(OWN), false).await;

  rows::allow_chat(stood.scratch.db(), ROOM).await.unwrap();
  stood.hand_over(1, MessageOrigin::Live, went(OWN)).await;
  stood.hand_over(2, MessageOrigin::Live, came(OWN)).await;
  stood.hand_over(1, MessageOrigin::Live, went(OWN)).await;

  assert_eq!(stood.named().await, [SUPERVISOR]);
}

#[tokio::test]
async fn a_list_asked_before_a_record_does_not_overturn_it() {
  let stood = Stood::with(Some(OWN), false).await;

  stood.listed(&[], 100).await;
  assert_eq!(stood.named().await, [SUPERVISOR], "never seen standing");

  stood.listed(&[OWN], 200).await;
  stood.listed(&[], 150).await;
  assert_eq!(stood.named().await, [SUPERVISOR]);

  stood.listed(&[], 300).await;
  assert!(stood.named().await.is_empty());

  stood.listed(&[OWN], 250).await;
  assert_eq!(stood.gone().await, [SUPERVISOR]);

  stood.listed(&[OWN], 400).await;
  assert_eq!(stood.named().await, [SUPERVISOR]);
}

#[tokio::test]
async fn a_supervisor_speaking_as_its_owner_leaves_by_a_line_and_never_by_a_list() {
  let stood = Stood::with(None, false).await;

  rows::allow_chat(stood.scratch.db(), ROOM).await.unwrap();
  bmo_receiver::roads::avatar::set(stood.scratch.db(), ROOM, true, 0).await.unwrap();
  stood.listed(&[OWNERS_NUMBER], 100).await;
  stood.listed(&[], 200).await;
  assert_eq!(stood.named().await, [SUPERVISOR]);

  stood.hand_over(1, MessageOrigin::Live, went(OWNERS_NUMBER)).await;
  assert!(stood.named().await.is_empty());

  stood.hand_over(2, MessageOrigin::Live, came(OWNERS_NUMBER)).await;
  assert_eq!(stood.named().await, [SUPERVISOR]);
}

#[tokio::test]
async fn a_service_silent_about_the_room_takes_nobody_off_it() {
  let stood = Stood::with(Some(OWN), false).await;

  standings::record_stood(stood.scratch.db(), ROOM, SUPERVISOR, ROAD, 1).await.unwrap();
  stood.chat.hush();
  stood.listed(&[], bmo_receiver::now_ms()).await;

  assert_eq!(stood.named().await, [SUPERVISOR]);
}

// An owner's presence is no record of the supervisor's own account, so one registered later leaves it named.
#[tokio::test]
async fn an_owner_listed_does_not_stand_for_an_account_registered_later() {
  let stood = Stood::with(None, false).await;

  bmo_receiver::roads::avatar::set(stood.scratch.db(), ROOM, true, 0).await.unwrap();
  stood.listed(&[OWNERS_NUMBER], 100).await;

  let mut agent = owned_by(registration(SUPERVISOR, "Agent B", vec![SUPERVISOR], None), 86);

  agent
    .row
    .insert("accounts".to_owned(), json!([{ "service": ROAD, "number": OWN.to_string() }]));
  stood
    .standing
    .agency
    .registering(vec![registration(AGENT, "Agent A", vec![ADDRESS], None), agent]);
  stood.standing.receiver.forget_agents();
  stood.listed(&[OWNERS_NUMBER], 200).await;

  assert_eq!(stood.named().await, [SUPERVISOR]);
}

#[tokio::test]
async fn a_road_that_is_not_the_rooms_own_takes_nobody_off_it() {
  let stood = Stood::with(Some(OWN), false).await;
  let chosen = [Road::Record.key().to_owned(), ROAD.to_owned()];

  providers::choose(stood.scratch.db(), ROOM, &chosen).await.unwrap();
  stood.hand_over(1, MessageOrigin::Live, went(OWN)).await;

  assert_eq!(stood.named().await, [SUPERVISOR]);
}

// The account is the room's identity, which the kept facts still name once the service no longer holds the room.
#[tokio::test]
async fn a_listing_answered_not_found_takes_off_only_what_the_room_asked_afresh_no_longer_names() {
  let stood = Stood::with(Some(crate::integration::common::units::SERVICE_ACCOUNT), false).await;
  let receiver = &stood.standing.receiver;

  stood.listed(&[crate::integration::common::units::SERVICE_ACCOUNT], 100).await;
  stood.chat.denying_members(404, ErrorCode::NotFound, "no such room");

  assert_eq!(agents::members_again(receiver, ROAD, ROOM).await, Some(true));
  tokio::time::sleep(Duration::from_millis(100)).await;
  assert_eq!(stood.named().await, [SUPERVISOR], "the room still names it");

  stood.chat.leaving(ROOM);
  assert_eq!(agents::members_again(receiver, ROAD, ROOM).await, Some(true));
  until_gone(&stood).await;
}

#[tokio::test]
async fn the_start_takes_off_a_supervisor_that_left_while_the_service_was_down() {
  let lists = StandInChat::new(ROAD).canning(&[ChatCapability::MemberList]);
  let stood = Stood::on(lists, Some(OWN), false).await;

  standings::record_stood(stood.scratch.db(), ROOM, SUPERVISOR, ROAD, 1).await.unwrap();
  stood.chat.relisting(ROOM, vec![]);
  standings::at_start(&stood.standing.receiver, Duration::from_millis(1), 1).await;

  until_gone(&stood).await;
}

async fn until_gone(stood: &Stood) {
  let waited = tokio::time::timeout(Duration::from_secs(20), async {
    while stood.gone().await.is_empty() || !stood.named().await.is_empty() {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  })
  .await;

  assert!(waited.is_ok(), "the supervisor was never taken off the room");
}

// A room that names nobody is the default answerer's, until its account is gone from it.
#[tokio::test]
async fn the_default_answerer_gone_from_a_room_answers_it_no_more() {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let chat = Arc::new(StandInChat::new(ROAD).holding(&[ROOM]));
  let standing = woken(standing(scratch.db(), DataRoot::new(data.path()), vec![chat]));
  let room = Room {
    identity: Some(crate::integration::common::units::SERVICE_ACCOUNT),
    private_to: Some(OWNERS_NUMBER),
    sealed: false,
  };
  let answering = async || {
    let asked = bmo_receiver::listings::Asked::Wake;
    let (answerers, _) = agents::room_designated(&standing.receiver, ROOM, room, asked).await.unwrap();

    answerers.into_iter().map(|one| one.name).collect::<Vec<_>>()
  };

  assert_eq!(answering().await, [AGENT]);
  standings::record_left(scratch.db(), ROOM, AGENT, ROAD, false, 1).await.unwrap();
  assert!(answering().await.is_empty());
}

fn answer_of_the_supervisor() -> OutgoingReply {
  serde_json::from_value(json!({
    "agent": SUPERVISOR, "chatId": ROOM, "text": "an answer",
  }))
  .unwrap()
}

impl Stood {
  async fn speaking(&self) -> Speaking {
    let receiver = &self.standing.receiver;

    reply::speaking(receiver, ROAD, SUPERVISOR, ROOM, Asked::Send).await.unwrap()
  }
}

// The account's own refusal closes its voice; a refusal of what was sent says nothing of the account.
#[tokio::test]
async fn only_a_refusal_of_the_account_closes_its_voice() {
  let stood = Stood::with(Some(OWN), false).await;

  rows::allow_chat(stood.scratch.db(), ROOM).await.unwrap();
  stood.chat.refusing_sends(400, Some(ErrorCode::Platform));
  send_reply(&stood.standing.receiver, &answer_of_the_supervisor()).await.unwrap_err();
  assert_eq!(stood.speaking().await, Speaking::Own);
  assert_eq!(stood.named().await, [SUPERVISOR]);

  stood.chat.refusing_sends(403, Some(ErrorCode::Forbidden));
  let unsent = send_reply(&stood.standing.receiver, &answer_of_the_supervisor()).await.unwrap_err();

  assert!(unsent.voiceless, "{unsent:?}");
  assert_eq!(stood.speaking().await, Speaking::Voiceless(Voiceless::Refused));
}

#[tokio::test]
async fn an_account_refused_and_no_longer_listed_is_taken_off_and_one_still_listed_keeps_a_closed_voice() {
  let lists = StandInChat::new(ROAD)
    .canning(&[ChatCapability::MemberList])
    .membering(ROOM, vec![member(OWN)]);
  let stood = Stood::on(lists, Some(OWN), false).await;
  let receiver = &stood.standing.receiver;

  standings::record_stood(stood.scratch.db(), ROOM, SUPERVISOR, ROAD, 1).await.unwrap();
  standings::refused(receiver, ROOM, ROAD, SUPERVISOR).await;
  receiver.listings().settled("members", ROAD, &format!("room {ROOM}")).await;
  tokio::time::sleep(Duration::from_millis(100)).await;
  assert_eq!(stood.named().await, [SUPERVISOR]);
  assert_eq!(stood.speaking().await, Speaking::Voiceless(Voiceless::Refused));

  stood.chat.relisting(ROOM, vec![]);
  standings::refused(receiver, ROOM, ROAD, SUPERVISOR).await;
  until_gone(&stood).await;
}

#[tokio::test]
async fn a_supervisor_speaking_as_its_owner_is_taken_off_after_a_refusal_only_where_the_owner_is_not_listed()
 {
  let lists = StandInChat::new(ROAD)
    .canning(&[ChatCapability::MemberList])
    .membering(ROOM, vec![member(OWNERS_NUMBER)]);
  let stood = Stood::on(lists, None, false).await;
  let receiver = &stood.standing.receiver;

  bmo_receiver::roads::avatar::set(stood.scratch.db(), ROOM, true, 0).await.unwrap();
  standings::refused(receiver, ROOM, ROAD, SUPERVISOR).await;
  receiver.listings().settled("members", ROAD, &format!("room {ROOM}")).await;
  tokio::time::sleep(Duration::from_millis(100)).await;
  assert_eq!(stood.named().await, [SUPERVISOR]);

  stood.chat.relisting(ROOM, vec![]);
  standings::refused(receiver, ROOM, ROAD, SUPERVISOR).await;
  until_gone(&stood).await;
}
