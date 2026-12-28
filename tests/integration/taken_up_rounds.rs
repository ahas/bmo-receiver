//! A working round is recorded while it works (docs/store.md, `working_round:<round>`), a round whose run is already
//! going is followed to its end with nothing sent, and a kept round is taken up as the service starts
//! (docs/bmo-window.md, 「Quiet instruction」).

use std::sync::Arc;
use std::time::Duration;

use bmo_receiver::chat::around::Around;
use bmo_receiver::chat::ask::Carry;
use bmo_receiver::chat::conversation::kept::write;
use bmo_receiver::chat::conversation::kept::{Kept, read_all};
use bmo_receiver::chat::conversation::{Answering, Asking, Carrying, Follower, GoingRun, Held, Saying};
use bmo_receiver::chat::instructions::{Pass, Queued, Rooms, queue, requeue_interrupted};
use bmo_receiver::chat::lane::Lane;
use bmo_receiver::chat::restart::resume_backlog;
use bmo_receiver::chat::runner::Runner;
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::now_ms;
use bmo_receiver::receiver::Room;
use bmo_receiver::roads::own_program;
use receiver_ports::agency::{Event, Output, Said};
use serde_json::json;

use crate::integration::common::Scratch;
use crate::integration::common::helpers::{said_in, timings, until, until_sends};
use crate::integration::common::session::{StandInSession, no_stages};
use crate::integration::common::units::{
  ADDRESS, AGENT, OWNER, StandInChat, Standing, deployment, registration, unrun, woken,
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

const OTHER: i64 = -7;
// The owner's private chat, which the agent answers.
const HOME: i64 = OWNER;

// A stopped process's leavings on a fresh runner: a round working in `HOME` of the lane's own program, its run
// going at the agency until `ends` says it is over.
struct Left {
  scratch: Scratch,
  _data: tempfile::TempDir,
  standing: Standing,
  chat: Arc<StandInChat>,
  session: Arc<StandInSession>,
  runner: Runner,
  lane: String,
}

const ROUND: &str = "round:-5:1:1";

impl Left {
  async fn new() -> Self {
    let scratch = Scratch::new().await;

    no_stages(scratch.db()).await;

    let data = tempfile::tempdir().unwrap();
    let chat = Arc::new(StandInChat::new("road-a").owners(OWNER).holding(&[HOME, OTHER]));
    let standing = woken(unrun(scratch.db(), DataRoot::new(data.path()), vec![chat.clone()], deployment()));
    let lane = Lane::own(AGENT, HOME).key();
    let session = Arc::new(StandInSession::new(&lane, "sent"));
    let receiver = standing.receiver.clone();
    let runner = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings(), AGENT);

    standing.agency.registering(vec![registration(AGENT, "Agent A", vec![ADDRESS], None)]);
    standing.agency.carrying_on(session.clone());
    *standing.agency.saying.lock().unwrap() = Some(Said::Delivered);
    standing.agency.streams_stay_open.store(true, std::sync::atomic::Ordering::SeqCst);
    standing.agency.streaming(vec![vec![]; 6]);
    receiver.hold_runner(Arc::new(runner.clone()));
    own_program::set(receiver.db(), HOME, true, 1).await.unwrap();

    Self {
      scratch,
      _data: data,
      standing,
      chat,
      session,
      runner,
      lane,
    }
  }

  fn going(&self) {
    let read = Output {
      run: "run-1".to_owned(),
      running: true,
      ..Output::default()
    };

    self.standing.agency.reading(&self.lane, read);
  }

  fn ends(&self) {
    self.standing.agency.keeping(vec![Event {
      kind: "session.changed".to_owned(),
      data: json!({
        "session": self.lane,
        "run": "run-1",
        "end": { "delivery": "taken", "run": "run-1", "outcome": "answered", "answer": "done" },
      }),
      id: Some(11),
      at: Some(11),
    }]);

    let read = Output {
      run: "run-1".to_owned(),
      running: false,
      ..Output::default()
    };

    self.standing.agency.reading(&self.lane, read);
  }

  // A row a stopped process left handed to the lane's session.
  async fn handed_row(&self, words: &str, agent_only: bool) -> i64 {
    let queued = Queued {
      agent_only,
      ..Queued::default()
    };
    let id = queue(self.scratch.db(), AGENT, HOME, words, &queued).await.unwrap();
    let handed =
      r#"UPDATE "instructions" SET "handed_at" = 1, "session" = $2, "attempts" = 1 WHERE "id" = $1"#;

    self.scratch.run(handed, vec![id.into(), self.lane.clone().into()]).await;
    id
  }

  fn record(&self, own_rows: Vec<i64>) -> Kept {
    Kept {
      round: ROUND.to_owned(),
      lane: self.lane.clone(),
      chat_id: HOME,
      room: Room::default(),
      began: 1,
      asked: 1,
      via: "road-a".to_owned(),
      notice: false,
      quiet: false,
      carry_quietly: false,
      session: Some(self.lane.clone()),
      run: Some("run-1".to_owned()),
      mark: Some(10),
      own_rows,
      pushed_rows: vec![],
      roads: vec![],
      own_messages: vec![],
      pushed_messages: vec![],
      read_before: None,
      given_back: 0,
      briefed: None,
      read: vec![],
    }
  }

  // A round that read message 1 of its room and the row `own`, with message 3 of another room pushed into it.
  async fn kept_round(&self, own: i64) {
    self.scratch.message(HOME, 1, OWNER).await;
    self.scratch.message(OTHER, 3, OWNER).await;

    let kept = Kept {
      own_messages: vec![1],
      pushed_messages: vec![(OTHER, 3)],
      ..self.record(vec![own])
    };

    write(self.scratch.db(), &kept).await.unwrap();
  }

  // The room's message reworded to call the agent, and sent now.
  async fn speaks(&self, message_id: i64, words: &str) {
    let reworded =
      r#"UPDATE "messages" SET "text" = $1, "sent_at" = $2 WHERE "chat_id" = $3 AND "message_id" = $4"#;
    let values = vec![
      format!("{ADDRESS} {words}").into(),
      bmo_receiver::now_ms().into(),
      HOME.into(),
      message_id.into(),
    ];

    self.scratch.run(reworded, values).await;
  }

  async fn say(&self, chat_id: i64) -> Result<(), String> {
    let saying = Saying {
      words: "a line".to_owned(),
      send: None,
      reply_to: None,
      via: None,
      spoken: None,
      unread: vec![],
    };
    let runner: &dyn bmo_receiver::receiver::Runner = &self.runner;

    runner.say(AGENT, Some(&self.lane), HOME, chat_id, saying).await.map(drop)
  }

  fn pushed(&self, words: &str) -> usize {
    self
      .standing
      .agency
      .pushes
      .lock()
      .unwrap()
      .iter()
      .map(|push| push.1.matches(words).count())
      .sum()
  }

  // How many of the rows stand settled, and how many pending.
  async fn rows(&self) -> (i64, i64) {
    let settled = r#"SELECT COUNT(*) FROM "instructions" WHERE "delivered_at" IS NOT NULL"#;
    let pending =
      r#"SELECT COUNT(*) FROM "instructions" WHERE "delivered_at" IS NULL AND "handed_at" IS NULL"#;

    (self.scratch.count(settled, vec![]).await, self.scratch.count(pending, vec![]).await)
  }
}

#[tokio::test]
async fn a_round_taken_up_speaks_for_the_same_people_and_is_handed_nothing_it_holds_again() {
  let left = Left::new().await;
  let own = left.handed_row("the row already read", false).await;
  let db = left.scratch.db();

  left.going();
  left.kept_round(own).await;
  left.speaks(1, "the first words").await;
  // Already allowed as the owner's room; the backlog reads it from its mark.
  let unmarked = r#"INSERT INTO "chat_reads" VALUES ($1, 0) ON CONFLICT DO NOTHING"#;

  left.scratch.run(unmarked, vec![HOME.into()]).await;

  let taken = left.runner.take_up_kept().await;

  assert_eq!((taken.rounds, &taken.rows), (1, &vec![own]));

  let answering = bmo_receiver::receiver::Runner::answering(&left.runner, AGENT);

  assert_eq!(answering, [Answering::of(HOME).holding([OWNER])]);

  let conversations = left.runner.of(&left.lane);

  assert!(
    Follower::new(&conversations, HOME).opens_on_relay().await,
    "it holds another room's words"
  );
  left.say(HOME).await.unwrap();
  left.say(OTHER).await.unwrap();

  let said: Vec<i64> = left.chat.sent().iter().map(|sent| sent.room_id).collect();

  assert_eq!(said, [HOME, OTHER]);

  // With nothing but words the round holds unread, the backlog has no room to wait on.
  let held = resume_backlog(&left.standing.receiver, &left.runner);

  tokio::time::timeout(Duration::from_secs(10), held)
    .await
    .expect("the backlog waits")
    .unwrap();
  left.scratch.message(HOME, 2, OWNER).await;
  left.speaks(2, "newer words").await;

  // The pass and the backlog of the start, as the service runs them.
  queue(db, AGENT, HOME, "a row never carried", &Queued::default()).await.unwrap();
  let rooms: Arc<dyn Rooms> = Arc::new(left.runner.clone());

  Pass::new(left.standing.receiver.clone(), rooms).keep(taken.rows);

  let (receiver, runner) = (left.standing.receiver.clone(), left.runner.clone());
  let backlog = tokio::spawn(async move { resume_backlog(&receiver, &runner).await });

  until("the new row and words pushed", || {
    left.pushed("a row never carried") == 1 && left.pushed("newer words") == 1
  })
  .await;
  left.ends();
  recorded(&left.scratch, "the ended round's record gone", <[Kept]>::is_empty).await;
  backlog.await.unwrap().unwrap();

  assert_eq!(left.rows().await, (2, 0));
  assert_eq!((left.pushed("the row already read"), left.pushed("newer words")), (0, 1));
  assert_eq!(left.pushed("the first words"), 0);

  let read = r#"SELECT COUNT(*) FROM "chat_reads" WHERE "chat_id" = $1 AND "last_read_message_id" = 3"#;

  assert_eq!(left.scratch.count(read, vec![OTHER.into()]).await, 1, "the other room's mark moved");
  assert!(left.session.prompts().is_empty(), "{:?}", left.session.prompts());
}

#[tokio::test]
async fn a_round_that_ended_meanwhile_keeps_its_rows_from_the_requeue_while_it_settles() {
  let left = Left::new().await;
  let own = left.handed_row("the row already read", false).await;

  left.ends();
  write(left.scratch.db(), &left.record(vec![own])).await.unwrap();

  let taken = left.runner.take_up_kept().await;

  requeue_interrupted(left.scratch.db(), &taken.rows).await.unwrap();
  recorded(&left.scratch, "the ended round's record gone", <[Kept]>::is_empty).await;

  assert_eq!(left.rows().await, (1, 0));
  assert!(left.session.prompts().is_empty(), "{:?}", left.session.prompts());
}

#[tokio::test]
async fn a_quiet_round_taken_up_still_refuses_a_send_and_settles_as_one() {
  let left = Left::new().await;
  let own = left.handed_row("for the agent alone", true).await;
  let kept = Kept {
    carry_quietly: true,
    quiet: true,
    via: String::new(),
    pushed_rows: vec![own],
    ..left.record(vec![])
  };

  left.going();
  write(left.scratch.db(), &kept).await.unwrap();
  left.runner.take_up_kept().await;

  let conversations = left.runner.of(&left.lane);

  let runner: &dyn bmo_receiver::receiver::Runner = &left.runner;

  assert!(
    runner.in_quiet_round(AGENT, Some(&left.lane), HOME),
    "a send asked into the room is refused"
  );
  left.ends();
  recorded(&left.scratch, "the ended round's record gone", <[Kept]>::is_empty).await;
  until("the room's conversation closed", || !conversations.is_active(HOME)).await;

  assert_eq!(left.rows().await, (1, 0));
  assert!(left.session.prompts().is_empty(), "{:?}", left.session.prompts());
}

#[tokio::test]
async fn a_round_that_had_spoken_is_not_asked_to_answer_again() {
  let left = Left::new().await;
  let spoken = r#"UPDATE "messages" SET "round" = $1 WHERE "message_id" = 5"#;

  left.scratch.message(HOME, 1, OWNER).await;
  left.scratch.message(HOME, 5, OWNER).await;
  left.scratch.run(spoken, vec![ROUND.into()]).await;

  let kept = Kept {
    own_messages: vec![1],
    ..left.record(vec![])
  };

  left.ends();
  write(left.scratch.db(), &kept).await.unwrap();
  left.runner.take_up_kept().await;
  recorded(&left.scratch, "the ended round's record gone", <[Kept]>::is_empty).await;

  let conversations = left.runner.of(&left.lane);

  until("the round over", || conversations.idle()).await;

  assert_eq!(left.rows().await, (0, 0));
  assert!(left.chat.sent().is_empty() && left.session.prompts().is_empty());
}

#[tokio::test]
async fn a_notice_round_taken_up_keeps_which_of_its_lines_are_still_to_be_briefed() {
  let left = Left::new().await;
  let spoken = r#"UPDATE "messages" SET "round" = $1 WHERE "message_id" > 1"#;

  for message_id in [1, 5, 6, 7, 8] {
    left.scratch.message(HOME, message_id, OWNER).await;
  }

  left.scratch.run(spoken, vec![ROUND.into()]).await;

  let kept = Kept {
    notice: true,
    briefed: Some(5),
    read: vec![7],
    ..left.record(vec![])
  };

  left.going();
  write(left.scratch.db(), &kept).await.unwrap();
  left.runner.take_up_kept().await;

  let conversations = left.runner.of(&left.lane);
  let unbriefed = || [5, 6, 7, 8].map(|message_id| conversations.unbriefed_notice_line(HOME, message_id));

  until("the round standing", || conversations.notice_round(HOME)).await;
  assert_eq!(unbriefed(), [false, true, false, true]);

  conversations.read_whole(HOME, 6);
  recorded(&left.scratch, "the line read whole kept", |kept| kept[0].read == [7, 6]).await;
  conversations.summarised(HOME, 8);
  recorded(&left.scratch, "the summary kept", |kept| kept[0].briefed == Some(8)).await;
  assert_eq!(unbriefed(), [false; 4]);

  left.ends();
}

#[tokio::test]
async fn a_round_whose_kept_message_no_longer_reads_is_nobodys_own() {
  let left = Left::new().await;
  let kept = Kept {
    own_messages: vec![99],
    ..left.record(vec![])
  };

  left.going();
  write(left.scratch.db(), &kept).await.unwrap();
  left.runner.take_up_kept().await;

  let answering = bmo_receiver::receiver::Runner::answering(&left.runner, AGENT);

  assert_eq!(answering, [Answering::of(HOME).unattributed()]);
  left.ends();
  recorded(&left.scratch, "the ended round's record gone", <[Kept]>::is_empty).await;
}

#[tokio::test]
async fn a_round_whose_run_is_lost_gives_its_rows_and_words_back_once() {
  let left = Left::new().await;
  let own = left.handed_row("the row already read", false).await;

  left.kept_round(own).await;
  // The agency answers again for the round that takes them next.
  *left.standing.agency.streams.lock().unwrap() = None;
  left.runner.take_up_kept().await;
  recorded(&left.scratch, "the lost round's record gone", <[Kept]>::is_empty).await;

  let conversations = left.runner.of(&left.lane);

  until_sends(&left.runner, &left.session, 1).await;
  until("the other room's round over", || conversations.idle()).await;
  let waiting = r#"SELECT COUNT(*) FROM "instructions" WHERE "id" = $1 AND "delivered_at" IS NULL"#;

  assert_eq!(left.scratch.count(waiting, vec![own.into()]).await, 1, "the row waits again");
  eprintln!(
    "KINDS {:?}",
    left
      .scratch
      .texts(r#"SELECT COALESCE("kind", '-') || '|' || "text" FROM "instructions""#)
      .await
  );

  let rooms: Arc<dyn Rooms> = Arc::new(left.runner.clone());

  Pass::new(left.standing.receiver.clone(), rooms).keep(vec![]);
  until_sends(&left.runner, &left.session, 2).await;

  let prompts = left.session.prompts().join("\n");

  assert_eq!(prompts.matches("the row already read").count(), 1, "{prompts}");
  assert_eq!(prompts.matches("[message:1]").count(), 1, "{prompts}");
  assert_eq!(prompts.matches("[message:3]").count(), 1, "{prompts}");
  assert_eq!(left.scratch.count(waiting, vec![own.into()]).await, 0);
}

#[tokio::test]
async fn a_record_with_no_session_is_let_go_and_one_with_no_run_takes_the_agencys_newest() {
  let left = Left::new().await;
  let unsent = Kept {
    session: None,
    run: None,
    ..left.record(vec![])
  };

  write(left.scratch.db(), &unsent).await.unwrap();

  assert_eq!(left.runner.take_up_kept().await.rounds, 0);
  assert!(records(&left.scratch).await.is_empty());

  let unnamed = Kept {
    run: None,
    ..left.record(vec![])
  };

  write(left.scratch.db(), &unnamed).await.unwrap();

  assert_eq!(left.runner.take_up_kept().await.rounds, 1);
  assert_eq!(*left.standing.agency.rounds_asked.lock().unwrap(), [ROUND]);
}
