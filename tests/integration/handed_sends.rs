//! Words handed to the room's supervisor (docs/messages.md, 「Words handed to the room's supervisor」): a send
//! holding words asked in its agent's own round goes straight into the room its round works in or any other room
//! the agent answers, and a send holding no words goes out in the round; every other — words for another
//! supervisor's room, a command at a shell outside any round, an agent outside its round, a job, a spoken talk —
//! is queued as an order for the room's supervisor, and nothing reaches the room on that call.

use bmo_app_testing::alone;
use std::sync::{Arc, Mutex};

use axum::{Router, http::StatusCode};
use bmo_chat_client::{ChatCapability, ChatSend, ErrorCode};
use receiver_ports::gate::SituationEvent;
use sea_orm::ConnectionTrait;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::integration::common::Scratch;
use crate::integration::common::helpers::{asked, member};
use crate::integration::common::units::{
  ADDRESS, AGENT, OWNER, SENDER, StandInChat, Standing, deployment, registration, standing, unrun_over,
};
use bmo_receiver::chat::conversation::BoxFuture;
use bmo_receiver::chat::instructions::{Addressed, Destination, Rooms, deliver_pending};
use bmo_receiver::chat::relays;
use bmo_receiver::chat::reply::{Speaking, speaking};
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::listings::Asked as Listing;
use bmo_receiver::receiver::wake::agents;
use bmo_receiver::roads::Roads;
use bmo_receiver::routes::routes;
use bmo_receiver::verbs::asked_sends::shell_asker;
use room_calls::sends::{Act, Asked, SayInput};

const TOKEN: &str = "the-token";
const ROOM: i64 = -100;
const OTHER: i64 = -200;
const GROUP: i64 = -300;
// Another person's one-to-one with the service.
const SOMEONES: i64 = -400;
// That person's sender, and their account, which owns `OUTSIDER`.
const PERSON: i64 = 77;
const PERSONS_ACCOUNT: i64 = 2;
// Two supervisors standing in `GROUP` by their accounts, and one that does not answer it.
const CALLED: &str = "agent-b";
const OUTSIDER: &str = "agent-c";
const DEFAULT_ACCOUNT: i64 = 7_001;
// The account keeping the machine whole, which the web unit names its administrator.
const KEEPER: i64 = 1;
// The service's own account in the rooms it holds.
const SERVICE_ACCOUNT: i64 = 7_000;
const CALLED_ACCOUNT: i64 = 7_002;

// A receiver over a scratch database, its rounds standing as working everywhere, reaching one road that holds
// the room, with the default answerer registered. The default answerer answers `ROOM`, the owner's one-to-one;
// the road's other rooms are group rooms nobody answers.
async fn stood() -> (Scratch, Router, Arc<StandInChat>, Standing, TempDir) {
  stood_answering(&[]).await
}

// The same, with each room in `also_answered` the owner's one-to-one too, so the default answerer answers it.
async fn stood_answering(also_answered: &[i64]) -> (Scratch, Router, Arc<StandInChat>, Standing, TempDir) {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let mut road = StandInChat::new("road-a").holding(&[ROOM, OTHER]).owners(OWNER);

  for &room in also_answered {
    road = road.privating(room, OWNER);
  }

  let road = Arc::new(road);
  let standing = standing(scratch.db(), DataRoot::new(data.path()), [road.clone()].to_vec());
  let mut agent = registration(AGENT, SENDER, [ADDRESS].to_vec(), None);

  agent.row.insert("role".to_owned(), json!("chat"));
  standing.agency.registering([agent].to_vec());

  let port = routes(standing.receiver.clone(), TOKEN);

  (scratch, port, road, standing, data)
}

fn say(asker: Value, text: &str) -> Value {
  json!({ "asker": asker, "tool": "say", "input": { "text": text } })
}

// The orders queued, each its agent, room, sort and words.
async fn orders(scratch: &Scratch) -> Vec<(String, i64, String, String)> {
  let rows = scratch
    .db()
    .query_all(sea_orm::Statement::from_string(
      sea_orm::DbBackend::Postgres,
      r#"SELECT "agent", "chat_id", "sort", "text" FROM "instructions" ORDER BY "id""#,
    ))
    .await
    .unwrap();

  rows
    .iter()
    .map(|row| {
      (
        row.try_get::<String>("", "agent").unwrap(),
        row.try_get::<i64>("", "chat_id").unwrap(),
        row.try_get::<Option<String>>("", "sort").unwrap().unwrap_or_default(),
        row.try_get::<String>("", "text").unwrap(),
      )
    })
    .collect()
}

#[tokio::test]
async fn a_say_a_command_asks_outside_any_round_becomes_an_order_for_the_rooms_supervisor() {
  let Some(_run) = alone(
    module_path!(),
    "a_say_a_command_asks_outside_any_round_becomes_an_order_for_the_rooms_supervisor",
  ) else {
    return;
  };

  // SAFETY: this process runs this one test alone, so no other thread reads the environment.
  unsafe {
    std::env::remove_var("BMO_AGENT_PLACE");
    std::env::remove_var("BMO_RUN_AGENT");
    std::env::remove_var("BMO_TASK_LOCKED");
  }

  let (scratch, port, road, _standing, _data) = stood().await;
  let asker = shell_asker(ROOM, None, None, "room say");

  assert_eq!(asker.agent_name, None, "the test runs outside any agent's round");

  let body = serde_json::to_value(Asked {
    asker,
    act: Act::Say(SayInput {
      chat: None,
      via: None,
      text: "The build is green.".to_owned(),
      reply: false,
      reply_to: None,
      as_is: vec![],
      about: None,
      urgent: false,
    }),
  })
  .unwrap();
  let (status, answer) = asked(&port, "/sends", body).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert_eq!(answer["refusal"], Value::Null, "{answer:?}");
  assert!(answer["handed"].as_i64().is_some(), "{answer:?}");
  assert!(
    answer["lines"][0]
      .as_str()
      .is_some_and(|line| line.starts_with(&format!("Handed to {AGENT}"))),
    "{answer:?}"
  );
  assert!(road.sent().is_empty(), "nothing reached the room");

  let orders = orders(&scratch).await;

  assert_eq!(orders.len(), 1, "{orders:?}");

  let (agent, room, sort, text) = &orders[0];

  assert_eq!((agent.as_str(), *room, sort.as_str()), (AGENT, ROOM, "handed"));
  assert_eq!(
    text,
    "a process outside any agent's round, through bmo room say: a line: The build is green."
  );
}

#[tokio::test]
async fn words_asked_in_the_agents_own_round_into_its_room_go_straight_there_and_are_handed_to_none() {
  let (scratch, port, road, standing, _data) = stood().await;
  let round = json!({ "room": ROOM, "agentName": AGENT, "by": format!("chat:{ROOM}") });

  let (status, answer) = asked(&port, "/sends", say(round, "Checking the card now.")).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert_eq!(answer["handed"], Value::Null, "{answer:?}");
  assert_eq!(answer["refusal"], Value::Null, "the round's own room takes its words: {answer:?}");
  assert!(road.sent().is_empty(), "the stand-in conversations carry the round, not the road");
  assert!(orders(&scratch).await.is_empty(), "nothing was handed");

  let says = standing.taken.says();

  assert_eq!(says.len(), 1, "{says:?}");
  assert_eq!((says[0].agent.as_str(), says[0].round_chat, says[0].chat_id), (AGENT, ROOM, ROOM));
  assert_eq!(says[0].words, "Checking the card now.", "{says:?}");
}

#[tokio::test]
async fn words_asked_in_a_round_into_another_room_are_handed_to_that_rooms_supervisor_and_nothing_goes_out()
{
  let (scratch, port, road, _standing, _data) = stood().await;
  let round = json!({ "room": OTHER, "agentName": AGENT, "by": format!("chat:{ROOM}") });

  let (status, answer) = asked(&port, "/sends", say(round, "The plan for Saturday stands.")).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert_eq!(answer["refusal"], Value::Null, "{answer:?}");
  assert!(answer["handed"].as_i64().is_some(), "{answer:?}");
  assert!(road.sent().is_empty(), "the other room's round writes and reviews the words");

  let orders = orders(&scratch).await;

  assert_eq!(orders.len(), 1, "{orders:?}");
  assert_eq!((orders[0].1, orders[0].2.as_str()), (OTHER, "handed"), "{orders:?}");
  assert!(orders[0].3.contains("a line: The plan for Saturday stands."), "{orders:?}");
}

#[tokio::test]
async fn words_asked_in_a_round_for_another_room_the_same_agent_answers_go_straight_there() {
  let (scratch, port, _road, standing, _data) = stood_answering(&[OTHER]).await;
  let round = json!({ "room": OTHER, "agentName": AGENT, "by": format!("chat:{ROOM}") });

  let (status, answer) = asked(&port, "/sends", say(round, "The plan for Saturday stands.")).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert_eq!(answer["handed"], Value::Null, "{answer:?}");
  assert_eq!(answer["refusal"], Value::Null, "{answer:?}");
  assert!(orders(&scratch).await.is_empty(), "nothing was handed");

  let says = standing.taken.says();

  assert_eq!(says.len(), 1, "{says:?}");
  assert_eq!((says[0].agent.as_str(), says[0].round_chat, says[0].chat_id), (AGENT, ROOM, OTHER));
  assert_eq!(says[0].words, "The plan for Saturday stands.", "{says:?}");
}

#[tokio::test]
async fn a_caption_in_the_agents_own_round_goes_straight_there_and_what_holds_no_words_is_carried() {
  let (scratch, port, road, standing, _data) = stood().await;
  let round = json!({ "room": ROOM, "agentName": AGENT, "by": format!("chat:{ROOM}") });
  let photo = json!({
    "asker": round,
    "tool": "photo",
    "input": { "pictures": [{ "url": "https://example.com/a.png" }], "caption": "Here is the chart." },
  });

  let (status, answer) = asked(&port, "/sends", photo).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert_eq!(
    answer["refusal"],
    Value::Null,
    "the round's own caption goes with its picture: {answer:?}"
  );
  assert!(road.sent().is_empty(), "the stand-in conversations carry the round, not the road");

  let says = standing.taken.says();

  assert_eq!(says.len(), 1, "{says:?}");
  assert_eq!(says[0].words, "Here is the chart.", "the caption is the words the round said");

  let sticker = json!({ "asker": round, "tool": "sticker", "input": { "emoji": "👍" } });
  let (status, answer) = asked(&port, "/sends", sticker).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert_eq!(answer["handed"], Value::Null, "{answer:?}");
  assert!(orders(&scratch).await.is_empty(), "nothing was handed");
  assert!(
    road.sent().iter().all(|sent| sent.room_id == ROOM),
    "a send of no words is carried in its round"
  );
}

#[tokio::test]
async fn a_line_handed_with_an_answer_wanted_relays_nothing_until_its_round_sends() {
  let (scratch, port, _road, _standing, _data) = stood().await;
  let round = json!({ "room": OTHER, "agentName": AGENT, "by": format!("chat:{ROOM}") });
  let body =
    json!({ "asker": round, "tool": "say", "input": { "text": "Is Saturday still on?", "reply": true } });

  let (status, answer) = asked(&port, "/sends", body).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");

  let order = answer["handed"].as_i64().unwrap();
  let waiting = |scratch: &Scratch| {
    let db = scratch.db().clone();

    async move {
      db.query_all(sea_orm::Statement::from_string(
        sea_orm::DbBackend::Postgres,
        format!(r#"SELECT "reply_to", "order_id" FROM "say_relays" WHERE "chat_id" = {OTHER}"#),
      ))
      .await
      .unwrap()
      .iter()
      .map(|row| {
        (
          row.try_get::<i64>("", "reply_to").unwrap(),
          row.try_get::<Option<i64>>("", "order_id").unwrap(),
        )
      })
      .collect::<Vec<_>>()
    }
  };

  assert_eq!(waiting(&scratch).await, [(ROOM, Some(order))].to_vec(), "the relay waits on the order");

  relays::arm(scratch.db(), OTHER, &[order]).await.unwrap();

  assert_eq!(
    waiting(&scratch).await,
    [(ROOM, None)].to_vec(),
    "the round that sent it armed the relay"
  );
}

#[tokio::test]
async fn a_jobs_send_is_handed_even_while_the_round_works() {
  let (scratch, port, road, _standing, _data) = stood().await;
  let job = json!({ "room": ROOM, "agentName": AGENT, "by": format!("chat:{ROOM}"), "job": true, "from": "bmo pin" });
  let body = json!({ "asker": job, "tool": "pin", "input": { "message": 7 } });

  let (status, answer) = asked(&port, "/sends", body).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert!(answer["handed"].as_i64().is_some(), "{answer:?}");
  assert!(road.sent().is_empty(), "nothing reached the room");

  let text = &orders(&scratch).await[0].3;

  assert!(text.contains("a job's run, through bmo pin"), "{text}");
  assert!(text.contains("the send tool's pin entry, asked with:"), "{text}");
  assert!(text.contains("\"message\":7"), "{text}");
}

#[tokio::test]
async fn a_spoken_talk_is_handed_as_its_words_wherever_it_is_asked() {
  let (scratch, port, road, standing, _data) = stood().await;
  let speak = |asker: Value| {
    json!({
      "asker": asker,
      "tool": "talk",
      "input": { "voice": "voice-a", "text": "Three items closed.", "spoken": "Three items closed, spoken." },
    })
  };
  let round = json!({ "room": ROOM, "agentName": AGENT, "by": format!("chat:{ROOM}") });

  let (status, answer) = asked(&port, "/sends", speak(round)).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert!(
    answer["handed"].as_i64().is_some(),
    "a spoken talk is asked by its words alone and goes to the room's supervisor: {answer:?}"
  );

  standing.taken.standing_idle();

  let (status, answer) = asked(&port, "/sends", speak(json!({ "room": ROOM, "from": "bmo talk" }))).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert!(answer["handed"].as_i64().is_some(), "{answer:?}");
  assert!(road.sent().is_empty(), "nothing was synthesised or sent");

  let text = &orders(&scratch).await[0].3;

  assert!(text.contains("a voice note in the voice voice-a"), "{text}");
  assert!(text.contains("Its written words, what the room reads: Three items closed."), "{text}");
  assert!(
    text.contains("Its spoken words, what the voice says: Three items closed, spoken."),
    "{text}"
  );
}

/// Rooms keeping whom each row was handed to.
#[derive(Default)]
struct Delivered(Mutex<Vec<(String, i64)>>);

impl Rooms for Delivered {
  fn instruct(
    &self,
    agent: &str,
    to: Destination,
    _text: String,
    _id: i64,
    _via: Option<String>,
    _events: Vec<SituationEvent>,
  ) -> BoxFuture<'_, ()> {
    self.0.lock().unwrap().push((agent.to_owned(), to.chat_id));
    Box::pin(async {})
  }

  fn is_active(&self, _agent: &str, _lane: Addressed, _chat_id: i64) -> bool {
    false
  }

  fn busy(&self, _agent: &str) -> bool {
    false
  }

  fn road_rests(&self, _agent: &str) -> BoxFuture<'_, bool> {
    Box::pin(async { false })
  }
}

// A send made after its turn closed goes back to the supervisor that sent it, and is delivered to it; one from a
// supervisor that does not answer the room goes to `voice`, the room's. `recorded` is none where the members are
// listed, else the accounts whose words are all a room never listed has to be read by.
async fn a_late_send_returns_to_its_supervisor(recorded: Option<&[i64]>, voice: &str) {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let road = Arc::new(
    StandInChat::new("road-a")
      .holding(&[GROUP])
      .owners(OWNER)
      .canning(&[ChatCapability::MemberList])
      .membering(GROUP, vec![member(DEFAULT_ACCOUNT, "Agent A"), member(CALLED_ACCOUNT, "Agent B")]),
  );

  if let Some(recorded) = recorded {
    road.denying_members(503, ErrorCode::NotReady, "The stand-in is not ready.");

    for (message, &account) in (1_i64..).zip(recorded) {
      scratch
        .run(
          r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via")
             VALUES ($1, $2, $3, 'tester', 0, 'hello', 'road-a')"#,
          vec![GROUP.into(), message.into(), account.into()],
        )
        .await;
    }
  }

  let standing = standing(scratch.db(), DataRoot::new(data.path()), [road].to_vec());
  let mut agents = Vec::new();

  for (name, account) in [(AGENT, Some(DEFAULT_ACCOUNT)), (CALLED, Some(CALLED_ACCOUNT)), (OUTSIDER, None)]
  {
    let mut agent = registration(name, name, vec![name], None);

    agent.row.insert("role".to_owned(), json!("chat"));

    if let Some(number) = account {
      let accounts = json!([{ "service": "road-a", "number": number.to_string() }]);

      agent.row.insert("accounts".to_owned(), accounts);
    }

    agents.push(agent);
  }

  standing.agency.registering(agents);
  standing.taken.standing_idle();

  let port = routes(standing.receiver.clone(), TOKEN);

  for name in [CALLED, OUTSIDER] {
    let (status, answer) =
      asked(&port, "/sends", say(json!({ "room": GROUP, "agentName": name }), "Done.")).await;

    assert_eq!(status, StatusCode::OK, "{answer:?}");
    assert!(answer["handed"].as_i64().is_some(), "{answer:?}");
  }

  let taken: Vec<String> = orders(&scratch).await.into_iter().map(|order| order.0).collect();

  assert_eq!(taken, [CALLED, voice]);

  let delivered = Delivered::default();

  deliver_pending(&standing.receiver, &delivered, &mut 0, bmo_receiver::now_ms(), 0)
    .await
    .unwrap();

  let mut to = delivered.0.lock().unwrap().clone();

  to.sort();
  let mut expected = [(voice.to_owned(), GROUP), (CALLED.to_owned(), GROUP)].to_vec();

  expected.sort();
  assert_eq!(to, expected);
}

#[tokio::test]
async fn a_send_after_its_turn_returns_to_its_supervisor_in_a_listed_room() {
  a_late_send_returns_to_its_supervisor(None, AGENT).await;
}

#[tokio::test]
async fn a_send_after_its_turn_returns_to_its_supervisor_in_a_room_never_listed() {
  a_late_send_returns_to_its_supervisor(Some(&[DEFAULT_ACCOUNT, CALLED_ACCOUNT]), AGENT).await;
}

#[tokio::test]
async fn an_outsiders_send_reaches_the_only_supervisor_a_room_never_listed_is_read_to_hold() {
  a_late_send_returns_to_its_supervisor(Some(&[CALLED_ACCOUNT]), CALLED).await;
}

// A receiver that keeps no answer about a room, so a service hushed is silent at once: it holds `OTHER`, the
// owner's one-to-one, `GROUP`, where the second supervisor stands by its account, and `SOMEONES`, another
// person's one-to-one, where that account is the service's own.
async fn stood_to_hush() -> (Scratch, Router, Arc<StandInChat>, Standing, TempDir) {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let road = Arc::new(
    StandInChat::new("road-a")
      .holding(&[ROOM, GROUP])
      .privating(OTHER, OWNER)
      .privating(SOMEONES, PERSON)
      .owners(OWNER)
      .agent_in(OTHER, SERVICE_ACCOUNT)
      .agent_in(SOMEONES, CALLED_ACCOUNT)
      .canning(&[ChatCapability::Document]),
  );
  let standing =
    unrun_over(scratch.db(), DataRoot::new(data.path()), vec![road.clone()], deployment(), |chats| {
      Roads::keeping_for(chats, std::time::Duration::ZERO)
        .waiting_within(std::time::Duration::from_millis(150))
        .passing_by_for(std::time::Duration::from_secs(60))
    });

  standing.receiver.hold_runner(standing.taken.clone());

  let mut default = registration(AGENT, SENDER, [ADDRESS].to_vec(), None);

  default.row.insert("role".to_owned(), json!("chat"));
  default.row.insert("ownerAccount".to_owned(), json!(KEEPER));
  default.row.insert(
    "accounts".to_owned(),
    json!([{ "service": "road-a", "number": SERVICE_ACCOUNT.to_string() }]),
  );

  let mut called = registration(CALLED, CALLED, vec![CALLED], None);

  called.row.insert("role".to_owned(), json!("chat"));
  called.row.insert("ownerAccount".to_owned(), json!(KEEPER));
  called.row.insert(
    "accounts".to_owned(),
    json!([{ "service": "road-a", "number": CALLED_ACCOUNT.to_string() }]),
  );
  let mut owned = registration(OUTSIDER, OUTSIDER, vec![OUTSIDER], None);

  owned.row.insert("role".to_owned(), json!("chat"));
  owned.row.insert("ownerAccount".to_owned(), json!(PERSONS_ACCOUNT));
  standing.agency.registering([default, called, owned].to_vec());
  standing.web.linking(PERSON, PERSONS_ACCOUNT.to_string());
  standing.web.admin(KEEPER.to_string());

  for (room, sender) in [(OTHER, OWNER), (GROUP, CALLED_ACCOUNT), (SOMEONES, CALLED_ACCOUNT)] {
    scratch
      .run(
        r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via")
           VALUES ($1, 1, $2, 'tester', 0, 'hello', 'road-a')"#,
        vec![room.into(), sender.into()],
      )
      .await;
    standing.receiver.roads().room_facts(room).await.unwrap();
  }

  let port = routes(standing.receiver.clone(), TOKEN);

  (scratch, port, road, standing, data)
}

async fn silenced(road: &StandInChat, standing: &Standing, room: i64) {
  road.hush();
  assert_eq!(standing.receiver.roads().room_of("road-a", room).await.unwrap(), None);
}

fn a_file(round_of: &str, room: i64, data: &TempDir, caption: Option<&str>) -> Value {
  let path = data.path().join("report.txt");

  std::fs::write(&path, b"notes\n").unwrap();

  let mut input = json!({ "files": [{ "path": path.to_string_lossy() }] });

  if let Some(caption) = caption {
    input["caption"] = json!(caption);
  }

  json!({
    "asker": { "room": room, "agentName": round_of, "by": format!("chat:{ROOM}") },
    "tool": "file",
    "input": input,
  })
}

#[tokio::test]
async fn an_agent_speaks_in_the_services_voice_while_the_service_is_silent() {
  let (_scratch, _port, road, standing, _data) = stood_to_hush().await;

  silenced(&road, &standing, OTHER).await;

  let spoke = speaking(&standing.receiver, "road-a", AGENT, OTHER, Listing::Send).await.unwrap();

  assert!(matches!(spoke, Speaking::Service(_)), "{spoke:?}");
}

#[tokio::test]
async fn a_file_for_another_room_goes_out_while_its_service_is_silent_and_is_kept_once() {
  let (scratch, port, road, standing, data) = stood_to_hush().await;
  let kept = || scratch.texts(r#"SELECT "text" FROM "messages" WHERE "chat_id" = -200"#);

  silenced(&road, &standing, OTHER).await;
  road.refusing_sends(400, Some(ErrorCode::BadRequest));

  let (status, answer) = asked(&port, "/sends", a_file(AGENT, OTHER, &data, None)).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert!(answer["refusal"].as_str().is_some(), "{answer:?}");
  assert_eq!(kept().await.len(), 1, "what did not go is not kept");

  road.taking_sends_again();

  let (status, answer) = asked(&port, "/sends", a_file(AGENT, OTHER, &data, None)).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert_eq!(answer["refusal"], Value::Null, "{answer:?}");

  let sent = road.sent();

  assert_eq!(sent.len(), 1, "{sent:?}");
  assert!(matches!(sent[0].send, ChatSend::Document { .. }), "{sent:?}");
  assert_eq!(sent[0].speaker, None, "{sent:?}");
  assert_eq!(kept().await.len(), 2);
}

#[tokio::test]
async fn an_account_holding_supervisors_captioned_file_goes_straight_while_the_service_is_silent() {
  let (scratch, port, road, standing, data) = stood_to_hush().await;

  silenced(&road, &standing, GROUP).await;

  let (status, answer) = asked(&port, "/sends", a_file(CALLED, GROUP, &data, Some("The report."))).await;

  assert_eq!(status, StatusCode::OK, "{answer:?}");
  assert_eq!(answer["handed"], Value::Null, "{answer:?}");
  assert!(orders(&scratch).await.is_empty(), "nothing was handed");

  let says = standing.taken.says();

  assert_eq!(says.len(), 1, "{says:?}");
  assert_eq!((says[0].agent.as_str(), says[0].chat_id), (CALLED, GROUP));
}

#[tokio::test]
async fn the_services_own_account_answers_no_one_elses_one_to_one_while_the_service_is_silent() {
  let (_scratch, _port, road, standing, _data) = stood_to_hush().await;

  silenced(&road, &standing, SOMEONES).await;

  let room = standing.receiver.roads().room_facts(SOMEONES).await.unwrap();
  let (answering, _) = agents::room_designated(&standing.receiver, SOMEONES, room, Listing::Send)
    .await
    .unwrap();
  let answering: Vec<String> = answering.into_iter().map(|one| one.name).collect();

  assert!(!answering.iter().any(|name| name == CALLED), "{answering:?}");
}

#[tokio::test]
async fn a_file_for_another_persons_one_to_one_is_handed_whether_or_not_the_service_is_silent() {
  let (scratch, port, road, standing, data) = stood_to_hush().await;
  let caption = Some("The report.");

  for hushed in [false, true] {
    if hushed {
      silenced(&road, &standing, SOMEONES).await;
    }

    let (status, answer) = asked(&port, "/sends", a_file(AGENT, SOMEONES, &data, caption)).await;

    assert_eq!(status, StatusCode::OK, "{answer:?}");
    assert!(answer["handed"].as_i64().is_some(), "silent {hushed}: {answer:?}");
  }

  let to: Vec<String> = orders(&scratch).await.into_iter().map(|order| order.0).collect();

  // The two orders say the same, so the second stands as the first.
  assert_eq!(to, [OUTSIDER]);
  assert!(road.sent().is_empty() && standing.taken.says().is_empty(), "nothing reached the room");
}
