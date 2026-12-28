//! A working round is recorded while it works (docs/store.md, `working_round:<round>`), and a round whose run is
//! already going is followed to its end with nothing sent.

use std::sync::Arc;
use std::time::Duration;

use bmo_receiver::chat::around::Around;
use bmo_receiver::chat::ask::Carry;
use bmo_receiver::chat::conversation::kept::{Kept, read_all};
use bmo_receiver::chat::conversation::{Asking, Carrying, Follower, GoingRun, Held};
use bmo_receiver::chat::lane::Lane;
use bmo_receiver::chat::runner::Runner;
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::now_ms;
use bmo_receiver::receiver::Room;
use bmo_receiver::roads::own_program;
use receiver_ports::agency::{Event, Output, Said};
use serde_json::json;

use crate::integration::common::Scratch;
use crate::integration::common::helpers::{said_in, timings, until};
use crate::integration::common::session::{StandInSession, no_stages};
use crate::integration::common::units::{
  ADDRESS, AGENT, OWNER, StandInChat, deployment, registration, unrun, woken,
};

const ROOM: i64 = -5;

async fn records(scratch: &Scratch) -> Vec<Kept> {
  read_all(scratch.db()).await.unwrap()
}

// Waits, bounded, until the records standing are as `holds` says, and answers them.
async fn recorded(scratch: &Scratch, what: &str, holds: impl Fn(&[Kept]) -> bool) -> Vec<Kept> {
  let waited = tokio::time::timeout(Duration::from_secs(20), async {
    loop {
      let standing = records(scratch).await;

      if holds(&standing) {
        return standing;
      }

      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  })
  .await;

  waited.unwrap_or_else(|_| panic!("{what} never came"))
}

#[tokio::test]
async fn a_working_round_is_recorded_with_its_run_and_what_was_pushed_into_it_until_it_ends() {
  let scratch = Scratch::new().await;

  no_stages(scratch.db()).await;

  let data = tempfile::tempdir().unwrap();
  let chat = Arc::new(StandInChat::new("road-a").owners(OWNER).holding(&[ROOM]));
  let standing = woken(unrun(scratch.db(), DataRoot::new(data.path()), vec![chat], deployment()));
  let session = Arc::new(StandInSession::new("agent-a@own", "done").holding_the_first());
  let receiver = standing.receiver.clone();
  let runner = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings(), AGENT);

  standing.agency.registering(vec![registration(AGENT, "Agent A", vec![ADDRESS], None)]);
  standing.agency.carrying_on(session.clone());
  *standing.agency.saying.lock().unwrap() = Some(Said::Delivered);
  receiver.hold_runner(Arc::new(runner.clone()));
  own_program::set(receiver.db(), ROOM, true, 1).await.unwrap();

  let hear = async |message_id: i64, text: &str| {
    let room = Room::default();
    let message = said_in(ROOM, message_id, text);

    bmo_receiver::receiver::Runner::hand(&runner, AGENT, &[], &message, room, false, false).await;
  };

  hear(1, "the first words").await;
  until("the round working", || session.working()).await;
  hear(2, "the words that came meanwhile").await;

  let standing_records = recorded(&scratch, "the pushed message's record", |all| {
    all.iter().any(|one| one.run.is_some() && !one.pushed_messages.is_empty())
  })
  .await;
  let [record] = standing_records.as_slice() else {
    panic!("one round works: {standing_records:?}")
  };

  assert_eq!(record.lane, Lane::own(AGENT, ROOM).key());
  assert_eq!(record.session.as_deref(), Some("agent-a@own"));
  assert_eq!(record.run.as_deref(), Some("run-1"));
  assert_eq!(record.own_messages, [1]);
  assert_eq!(record.pushed_messages, [(ROOM, 2)]);
  assert!(!record.carry_quietly && !record.quiet);

  session.let_go();
  recorded(&scratch, "the ended round's record gone", <[Kept]>::is_empty).await;
}

#[tokio::test]
async fn a_round_whose_run_is_going_is_followed_to_its_end_with_nothing_sent() {
  let scratch = Scratch::new().await;

  no_stages(scratch.db()).await;

  let data = tempfile::tempdir().unwrap();
  let chat = Arc::new(StandInChat::new("road-a").owners(OWNER).holding(&[ROOM]));
  let standing = woken(unrun(scratch.db(), DataRoot::new(data.path()), vec![chat], deployment()));
  let session = Arc::new(StandInSession::new("agent-a@own", "sent again"));
  let receiver = standing.receiver.clone();
  let runner = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings(), AGENT);
  let lane = Lane::own(AGENT, ROOM).key();

  standing.agency.registering(vec![registration(AGENT, "Agent A", vec![ADDRESS], None)]);
  standing.agency.carrying_on(session.clone());
  standing.agency.streaming(vec![vec![]]);
  standing.agency.keeping(vec![Event {
    kind: "session.changed".to_owned(),
    data: json!({
      "session": "agent-a@own",
      "run": "run-1",
      "end": { "delivery": "taken", "run": "run-1", "outcome": "answered", "answer": "the kept answer" },
    }),
    id: Some(11),
    at: Some(11),
  }]);
  standing.agency.reading(
    "agent-a@own",
    Output {
      run: "run-1".to_owned(),
      running: false,
      ..Output::default()
    },
  );

  let asking = Asking {
    chat_id: ROOM,
    session: "agent-a@own".to_owned(),
    prompt: "the words already sent".to_owned(),
    via: None,
    answers: vec![],
    began: now_ms(),
    context: vec![],
    standing: false,
    once: false,
    handoff: false,
    going: Some(GoingRun {
      session: "agent-a@own".to_owned(),
      run: "run-1".to_owned(),
      mark: Some(10),
    }),
  };
  let held = Held {
    lane: lane.clone(),
    chat_id: ROOM,
    session: Some("agent-a@own".to_owned()),
    account: None,
    context_tokens: None,
    replaced: vec![],
    last_consumed_id: None,
  };
  let conversations = runner.of(&lane);
  let follower = Follower::new(&conversations, ROOM);
  let carry = Carry::looking_every(receiver.clone(), timings().look);

  let reply = carry.carry(&asking, &held, &follower).await.unwrap();

  assert_eq!(reply.text, "the kept answer");
  assert!(session.prompts().is_empty(), "{:?}", session.prompts());
}
