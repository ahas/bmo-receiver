//! The loop told to the rooms (docs/receiver.md, 「The event stream」): every room the lane's supervisor answers is
//! told while a send of its is under way and told again as it ends, with nothing of another room in what it hears.

use std::sync::Arc;
use std::time::Duration;

use bmo_receiver::accounts::holds_the_served_alone;
use bmo_receiver::chat::around::Around;
use bmo_receiver::chat::doing::{Doing, DoingTool};
use bmo_receiver::chat::handoff;
use bmo_receiver::chat::instructions::Destination;
use bmo_receiver::chat::instructions::{Queued, Rooms as _, queue};
use bmo_receiver::chat::lane::Lane;
use bmo_receiver::chat::loops;
use bmo_receiver::chat::relays::RELAY_SORT;
use bmo_receiver::chat::runner::Runner;
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::events::Events;
use bmo_receiver::now_ms;
use bmo_receiver::receiver::{Inbound, LoopPace, Room};
use bmo_receiver::relations;
use bmo_receiver::roads::own_program;
use bmo_receiver::roads::{Road, providers};
use bmo_receiver::routes::routes;
use receiver_ports::agency::{Scope, Session, TypedLine};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::integration::common::helpers::{owner_said, timings, until};
use crate::integration::common::session::{StandInSession, agent_says};
use crate::integration::common::units::{
  ADDRESS, AGENT, OWNER, OWNERS_ACCOUNT, StandInChat, Standing, deployment, registration, unrun, woken,
};
use crate::integration::common::{Scratch, kept_private_to};

// A room the console's record holds, with the supervisor's owner its one member.
const TWO: i64 = -20;

// A room the supervisor's loops are not told to by themselves.
const UNLISTED: i64 = -7;
// An hour from now, an end no test reaches.
const LATER_MS: i64 = 3_600_000;

// A group the supervisor answers beside the owner's private chat, and one keeping a program of its own.
const OTHER: i64 = -9;
const OWN: i64 = -5;

const WORDS: &str = "words of the private chat";

struct Rooms {
  scratch: Scratch,
  _data: tempfile::TempDir,
  standing: Standing,
  session: Arc<StandInSession>,
  runner: Runner,
}

impl Rooms {
  async fn new(session: StandInSession) -> Self {
    let scratch = Scratch::new().await;

    crate::integration::common::session::no_stages(scratch.db()).await;

    let data = tempfile::tempdir().unwrap();
    let chat = Arc::new(StandInChat::new("road-a").owners(OWNER).holding(&[OWN]));
    let mut standing = woken(unrun(scratch.db(), DataRoot::new(data.path()), vec![chat], deployment()));

    standing.receiver = standing.receiver.clone().pacing_loops(LoopPace {
      told_gap: Duration::ZERO,
      look: Duration::from_millis(5),
      typed_poll: Duration::from_millis(5),
      typed_wait: Duration::from_secs(10),
    });

    let session = Arc::new(session);
    let receiver = standing.receiver.clone();
    let runner = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings(), AGENT);

    standing.agency.registering(vec![registration(AGENT, "Agent A", vec![ADDRESS], None)]);
    standing.agency.carrying_on(session.clone());
    receiver.hold_runner(Arc::new(runner.clone()));
    own_program::set(receiver.db(), OWN, true, 1).await.unwrap();
    receiver.launches().lock().await.rooms.extend([OWNER, OTHER, OWN]);

    for (at, chat_id) in [OWNER, OTHER, OWN].into_iter().enumerate() {
      scratch
        .run(
          r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via")
             VALUES ($1, $2, 31, 'member', 1760000000, 'earlier words', 'road-a')"#,
          vec![chat_id.into(), (100 + at as i64).into()],
        )
        .await;
    }

    Rooms {
      scratch,
      _data: data,
      standing,
      session,
      runner,
    }
  }

  // The private room of the supervisor's owner kept as his, and a room of the record's with his account in it alone.
  async fn with_room_of_two(self) -> Self {
    kept_private_to(&self.standing.receiver, OWNER, OWNERS_ACCOUNT).await;
    providers::choose(self.scratch.db(), TWO, &[Road::Record.key().to_owned()])
      .await
      .unwrap();
    self.join(OWNERS_ACCOUNT).await;

    self
  }

  async fn join(&self, account: i64) {
    self
      .scratch
      .run(
        r#"INSERT INTO "room_accounts" ("chat_id", "account", "added_by", "added_at") VALUES ($1, $2, $2, 1)"#,
        vec![TWO.into(), account.into()],
      )
      .await;
  }

  async fn alone(&self, chat_id: i64) -> bool {
    holds_the_served_alone(&self.standing.receiver, AGENT, chat_id).await
  }

  // The work last told the room.
  fn work(&self, chat_id: i64) -> Option<Value> {
    self.told(chat_id).pop()?.get("work").cloned()
  }

  // The call a run's log holds, after the words said before it.
  fn logging_a_call(&self) {
    let lines = [
      json!({ "id": 1, "kind": "text", "text": "reading the ledger" }),
      json!({ "id": 2, "kind": "tool", "name": "Bash", "text": "cat ledger.txt", "ref": "call-1" }),
    ];

    self
      .session
      .logged
      .lock()
      .unwrap()
      .extend(lines.map(|line| line.as_object().unwrap().clone()));
  }

  async fn hand(&self, chat_id: i64, message_id: i64, text: &str) {
    let message = Inbound {
      chat_id,
      ..owner_said(message_id, text)
    };
    let room = Room {
      identity: None,
      private_to: (chat_id == OWNER).then_some(OWNER),
      sealed: false,
    };

    bmo_receiver::receiver::Runner::hand(&self.runner, AGENT, &[], &message, room, false, false).await;
  }

  fn told(&self, chat_id: i64) -> Vec<Value> {
    let events = self.standing.heard.events("loop");

    events.into_iter().filter(|event| event["chatId"] == chat_id).collect()
  }

  // The `on` and `here` last told the room.
  fn last(&self, chat_id: i64) -> Option<(bool, bool)> {
    let event = self.told(chat_id).pop()?;

    Some((event["on"].as_bool()?, event["here"].as_bool()?))
  }

  // The `window` last told the room.
  fn window(&self, chat_id: i64) -> Option<bool> {
    self.told(chat_id).pop()?["window"].as_bool()
  }

  // The state and tokens last told the room.
  fn figures(&self, chat_id: i64) -> Option<(String, i64)> {
    let event = self.told(chat_id).pop()?;

    Some((event["state"].as_str()?.to_owned(), event["tokens"].as_i64()?))
  }

  async fn over(&self) {
    until("the round's end", || self.runner.idle() && !self.session.working()).await;
  }

  fn all_off(&self) -> bool {
    [OWNER, OTHER, OWN].iter().all(|room| !matches!(self.last(*room), Some((true, _))))
  }
}

#[tokio::test]
async fn every_room_answered_hears_the_loop_until_it_ends_and_nothing_of_the_working_room() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.").holding_the_first()).await;

  rooms.hand(OWNER, 1, WORDS).await;
  until("the other room told", || rooms.last(OTHER).is_some()).await;

  assert_eq!(rooms.last(OWNER), Some((true, true)));

  let mut other = rooms.told(OTHER).remove(0);
  let timed = other.as_object_mut().unwrap();

  assert!(timed.remove("since").is_some_and(|at| at.is_i64()));
  assert!(timed.remove("movedAt").is_some_and(|at| at.is_i64()));
  assert_eq!(
    other,
    json!({
      "type": "loop",
      "chatId": OTHER,
      "messageId": null,
      "speaker": { "id": null, "name": AGENT },
      "on": true,
      "here": false,
      "alone": false,
      "window": false,
      "state": "thinking",
      "tokens": 0,
    })
  );
  assert!(rooms.told(OWN).is_empty(), "the main lane's loop is not the own-program room's");

  let call = json!({ "id": 1, "kind": "tool", "name": "Bash", "text": "ls", "ref": "call-1" });

  rooms.session.logged.lock().unwrap().push(call.as_object().unwrap().clone());
  until("the call told", || rooms.figures(OTHER).is_some_and(|(state, _)| state == "command")).await;

  assert!(rooms.figures(OTHER).is_some_and(|(_, tokens)| tokens > 0));

  agent_says(&rooms.standing.receiver, AGENT, OWNER, "road-a", "An answer.").await;

  assert!(matches!(rooms.last(OWNER), Some((true, _))), "an answer sent ends no loop");

  rooms.session.let_go();
  rooms.over().await;

  assert_eq!(rooms.last(OWNER).map(|(on, _)| on), Some(false));
  assert_eq!(rooms.last(OTHER).map(|(on, _)| on), Some(false));

  // The own room's loop is its alone.
  let main = (rooms.told(OWNER).len(), rooms.told(OTHER).len());

  rooms.hand(OWN, 2, "words in the room of its own").await;
  until("the own room's loop over", || rooms.last(OWN) == Some((false, true))).await;

  assert_eq!((rooms.told(OWNER).len(), rooms.told(OTHER).len()), main);
}

#[tokio::test]
async fn a_loop_that_fails_or_is_stopped_ends_in_every_room() {
  for session in [
    StandInSession::new("agent-a@main", "Answered.").failing(WORDS),
    StandInSession::new("agent-a@main", "Answered.").ending_with(json!({ "outcome": "stopped" })),
  ] {
    let rooms = Rooms::new(session).await;

    rooms.hand(OWNER, 1, WORDS).await;
    until("the send carried", || !rooms.session.prompts().is_empty()).await;
    rooms.over().await;

    assert!(!rooms.told(OWNER).is_empty());
    assert!(rooms.all_off(), "{:?}", rooms.standing.heard.events("loop"));
  }
}

#[tokio::test]
async fn words_of_another_room_put_into_a_loop_take_here_from_the_working_room() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.").holding_the_first()).await;

  rooms.hand(OWNER, 1, WORDS).await;
  until("the send", || rooms.session.working()).await;
  rooms.hand(OTHER, 2, "words of the other room").await;
  until("the words about to go in", || rooms.last(OWNER) == Some((true, false))).await;

  rooms.session.let_go();
  rooms.over().await;

  assert!(rooms.all_off());
}

#[tokio::test]
async fn a_round_opening_on_another_room_s_relayed_answer_is_never_told_as_here() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.").holding_the_first()).await;
  let relayed = Queued {
    sort: Some(RELAY_SORT),
    ..Queued::default()
  };
  let text = "what another room answered";
  let id = queue(rooms.scratch.db(), AGENT, OWNER, text, &relayed).await.unwrap();

  rooms
    .runner
    .instruct(
      AGENT,
      Destination {
        lane: Default::default(),
        chat_id: OWNER,
      },
      text.to_owned(),
      id,
      None,
      vec![],
    )
    .await;
  until("the send", || rooms.session.working()).await;

  assert!(!rooms.told(OWNER).is_empty());
  assert!(rooms.told(OWNER).iter().all(|event| event["here"] == false));

  rooms.session.let_go();
  rooms.over().await;

  assert!(rooms.all_off());
}

#[tokio::test]
async fn a_loop_ended_before_its_rooms_were_found_leaves_none_on_and_tokens_alone_are_told_once_the_gap_is_over()
 {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.")).await;
  let receiver = &rooms.standing.receiver;
  let lane = Lane::main(AGENT);

  drop(loops::begin(receiver, &lane, OWNER, false));
  // The lookup was spawned and has not run: it finds its loop over.
  tokio::time::sleep(Duration::from_millis(1)).await;

  let looping = loops::begin(receiver, &lane, OWNER, false);

  until("the other room told", || rooms.last(OTHER).is_some()).await;

  assert_eq!(rooms.told(OTHER).len(), 1, "nothing of the loop that had ended");

  looping.saw(seen("thinking", 5));

  assert_eq!(rooms.figures(OTHER), Some(("thinking".to_owned(), 5)), "no gap holds the tokens back");

  drop(looping);

  assert!(rooms.all_off());
}

fn seen(state: &'static str, tokens: i64) -> Doing {
  Doing {
    state,
    tokens,
    ..Doing::default()
  }
}

#[tokio::test]
async fn a_new_state_is_told_within_the_gap_and_the_tokens_of_sends_over_stay_in_the_sum() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.")).await;
  let receiver = rooms.standing.receiver.clone().pacing_loops(LoopPace {
    told_gap: Duration::from_secs(3600),
    look: Duration::from_millis(5),
    typed_poll: Duration::from_millis(5),
    typed_wait: Duration::from_secs(10),
  });
  let lane = Lane::main(AGENT);
  let figures = |state: &str, tokens| Some((state.to_owned(), tokens));
  let first = loops::begin(&receiver, &lane, OWNER, false);

  until("the other room told", || rooms.last(OTHER).is_some()).await;
  first.saw(seen("writing", 10));

  assert_eq!(rooms.figures(OTHER), figures("writing", 10));

  first.saw(seen("writing", 20));
  first.saw(seen("writing", 15));

  assert_eq!(rooms.figures(OTHER), figures("writing", 10), "tokens alone wait for the gap");

  let second = loops::begin(&receiver, &lane, OWNER, false);

  assert_eq!(
    rooms.figures(OTHER),
    figures("thinking", 20),
    "the send that moved last names the state"
  );

  drop(first);
  second.saw(seen("command", 5));

  assert_eq!(rooms.figures(OTHER), figures("command", 25));

  drop(second);

  assert!(rooms.all_off());
  assert_eq!(rooms.figures(OTHER).map(|(_, tokens)| tokens), Some(25));
}

#[tokio::test]
async fn a_room_holding_others_is_told_nothing_of_work_elsewhere_and_the_room_of_two_is_told_it() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.").holding_the_first()).await;
  let rooms = rooms.with_room_of_two().await;

  rooms.logging_a_call();
  rooms.hand(OTHER, 1, "words of the group").await;
  until("the group's own work told", || rooms.work(OTHER).is_some()).await;
  until("the work told the room of two", || rooms.work(OWNER).is_some()).await;

  assert_eq!(rooms.last(OWNER), Some((true, false)));
  assert_eq!(
    rooms.work(OWNER),
    Some(json!({
      "said": "reading the ledger",
      "tools": [{ "name": "Bash", "text": "cat ledger.txt", "state": null }],
    }))
  );
  assert!(rooms.told(OTHER).iter().all(|event| event["alone"] == false));

  rooms.session.let_go();
  rooms.over().await;

  assert!(rooms.all_off());

  let heard = rooms.told(OTHER).len();

  let looping = loops::begin(&rooms.standing.receiver, &Lane::main(AGENT), OWNER, false);

  looping.saw(calling("cat other-ledger.txt"));
  until("the group told of the loop", || rooms.told(OTHER).len() > heard).await;

  let group = rooms.told(OTHER).split_off(heard);

  assert!(group.iter().all(|event| event.get("work").is_none()));
  assert!(!json!(group).to_string().contains("ledger"), "{group:?}");
}

#[tokio::test]
async fn someone_coming_into_a_room_of_two_takes_the_work_from_it() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered."))
    .await
    .with_room_of_two()
    .await;
  let receiver = &rooms.standing.receiver;
  let looping = loops::begin(receiver, &Lane::main(AGENT), TWO, true);

  until("the room judged", || rooms.told(TWO).last().is_some_and(|event| event["alone"] == true)).await;
  looping.saw(calling("cat ledger.txt"));

  assert!(rooms.work(TWO).is_some());

  rooms.join(OWNERS_ACCOUNT + 1).await;
  relations::room_changed(receiver, TWO).await;

  assert_eq!(rooms.work(TWO), None);

  looping.saw(calling("cat other-ledger.txt"));

  assert_eq!(rooms.work(TWO), None);
  assert!(rooms.told(TWO).last().is_some_and(|event| event["alone"] == false));
}

#[tokio::test]
async fn only_the_served_and_the_supervisor_make_a_room_of_two_and_doubt_makes_none() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.")).await;

  let rooms = rooms.with_room_of_two().await;

  assert!(rooms.alone(OWNER).await);
  assert!(rooms.alone(TWO).await);
  assert!(!rooms.alone(OTHER).await);
  assert!(
    !holds_the_served_alone(&rooms.standing.receiver, "agent-b", OWNER).await,
    "a supervisor no one owns serves no one person"
  );

  rooms
    .scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via")
         VALUES ($1, 1, 31, 'member', 1760000000, 'earlier words', 'road-a')"#,
      vec![TWO.into()],
    )
    .await;

  assert!(!rooms.alone(TWO).await, "the console shows the room to whoever has spoken in it");

  rooms
    .scratch
    .run(r#"DELETE FROM "messages" WHERE "chat_id" = $1"#, vec![TWO.into()])
    .await;

  assert!(rooms.alone(TWO).await);

  rooms.standing.web.going_down();

  assert!(!rooms.alone(TWO).await, "who it serves cannot be read");
}

#[tokio::test]
async fn a_handoff_s_send_tells_its_work_to_the_room_of_two_alone() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.").holding_the_first()).await;
  let rooms = rooms.with_room_of_two().await;
  let receiver = rooms.standing.receiver.clone().pacing_loops(LoopPace {
    look: Duration::from_millis(5),
    ..rooms.standing.receiver.loop_pace()
  });

  rooms.logging_a_call();

  let closing = tokio::spawn(async move {
    handoff::close_clean(&receiver, AGENT, "agent-a@main", OTHER).await;
  });

  until("the work told the room of two", || rooms.work(OWNER).is_some()).await;
  until("the group told the state", || {
    rooms.figures(OTHER).is_some_and(|(state, _)| state == "command")
  })
  .await;

  assert!(
    rooms
      .told(OTHER)
      .iter()
      .all(|event| event["here"] == false && event.get("work").is_none())
  );

  rooms.session.let_go();
  closing.await.unwrap();

  assert!(rooms.all_off());
}

fn calling(command: &str) -> Doing {
  Doing {
    state: "command",
    tools: vec![DoingTool {
      name: Some("Bash".to_owned()),
      text: command.to_owned(),
      state: None,
    }],
    ..Doing::default()
  }
}

#[tokio::test]
async fn a_typed_line_s_loop_is_told_from_its_first_sight_until_the_program_is_on_none() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.")).await;
  let hook = axum::http::Request::post("/hooks/typed-line")
    .header("authorization", "Bearer the-token")
    .body(axum::body::Body::from(
      json!({ "point": "typed-line", "ask": { "text": "a line", "sessionId": "s-1" } }).to_string(),
    ))
    .unwrap();

  routes(rooms.standing.receiver.clone(), "the-token").oneshot(hook).await.unwrap();

  assert!(rooms.told(OWNER).is_empty(), "the program is on no typed line yet");

  let session = Session {
    id: "agent-a@main".to_owned(),
    agent: AGENT.to_owned(),
    scope: Scope::Agent,
    resumed: false,
  };
  let state = rooms.session.state().await.unwrap();

  rooms.standing.agency.listing(vec![(session, state)]);
  rooms.standing.agency.writing_block("thinking", 0, 30);
  rooms.standing.agency.typing(Some(TypedLine {
    started_at: 1,
    typed_by: None,
  }));
  until("the typed line's loop", || rooms.last(OWNER) == Some((true, true))).await;
  until("its thought", || rooms.figures(OWNER) == Some(("thinking".to_owned(), 10))).await;
  rooms.standing.agency.writing_block("tool", 1, 60);
  until("its call", || rooms.figures(OWNER) == Some(("working".to_owned(), 30))).await;

  assert_eq!(rooms.work(OWNER), None, "a typed line shows no work");

  rooms.standing.agency.typing(None);
  until("its end", || rooms.last(OWNER) == Some((false, true))).await;
}

#[tokio::test]
async fn a_loop_says_in_each_room_whether_the_window_stands_open_there() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.")).await;
  let receiver = &rooms.standing.receiver;
  let lane = Lane::main(AGENT);
  let until_end = now_ms() + LATER_MS;
  let looping = loops::begin(receiver, &lane, OWNER, false);

  until("the other room told", || rooms.last(OTHER).is_some()).await;

  assert_eq!(rooms.window(OTHER), Some(false));

  loops::window_written(receiver, &lane, OTHER, until_end);

  assert_eq!((rooms.window(OTHER), rooms.window(OWNER)), (Some(true), Some(false)));

  let heard = rooms.told(OTHER).len();

  loops::window_written(receiver, &lane, OTHER, until_end + 1);

  assert_eq!(rooms.told(OTHER).len(), heard, "an end moved later changes nothing a room hears");

  loops::window_written(receiver, &lane, OTHER, 0);

  assert_eq!(rooms.window(OTHER), Some(false));

  loops::window_written(receiver, &lane, OTHER, until_end);
  drop(looping);

  assert_eq!((rooms.last(OTHER).map(|(on, _)| on), rooms.window(OTHER)), (Some(false), Some(true)));
}

#[tokio::test]
async fn a_round_that_has_said_nothing_keeps_its_room_s_window_open_until_it_speaks_or_ends() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.")).await;
  let receiver = &rooms.standing.receiver;
  let looping = loops::begin(receiver, &Lane::main(AGENT), OWNER, false);
  let round = loops::unsaid(receiver, AGENT, OWNER);

  assert_eq!(rooms.window(OWNER), Some(true));

  loops::window_written(receiver, &Lane::main(AGENT), OWNER, 0);

  assert_eq!(rooms.window(OWNER), Some(true), "a closed window leaves it open");

  loops::said(receiver, AGENT, OWNER);

  assert_eq!(rooms.window(OWNER), Some(false), "its first words hand it back to the window");

  drop(round);

  let silent = loops::unsaid(receiver, AGENT, OWNER);

  assert_eq!(rooms.window(OWNER), Some(true));

  drop(silent);

  assert_eq!(rooms.window(OWNER), Some(false), "a round ending unsaid leaves nothing open");
  drop(looping);
}

#[tokio::test]
async fn a_room_with_an_open_window_hears_the_loop_though_no_list_of_answered_rooms_holds_it() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.")).await;
  let receiver = &rooms.standing.receiver;
  let lane = Lane::main(AGENT);
  let looping = loops::begin(receiver, &lane, OWNER, false);

  until("the other room told", || rooms.last(OTHER).is_some()).await;

  assert!(rooms.told(UNLISTED).is_empty());

  loops::window_written(receiver, &lane, UNLISTED, now_ms() + LATER_MS);

  assert_eq!(rooms.window(UNLISTED), Some(true), "opened while the loop runs");

  drop(looping);

  let heard = rooms.told(UNLISTED).len();
  let looping = loops::begin(receiver, &lane, OWNER, false);

  until("the room of the open window told", || rooms.told(UNLISTED).len() > heard).await;

  assert_eq!(rooms.window(UNLISTED), Some(true), "open as the loop begins");

  drop(looping);
}

#[tokio::test]
async fn a_call_s_window_is_told_in_the_loop_of_the_room_called_alone() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.").holding_the_first()).await;
  let room = Room {
    identity: None,
    private_to: Some(OWNER),
    sealed: false,
  };
  let message = Inbound {
    chat_id: OWNER,
    ..owner_said(1, WORDS)
  };

  bmo_receiver::receiver::Runner::hand(&rooms.runner, AGENT, &[], &message, room, true, false).await;
  until("the other room told", || rooms.last(OTHER).is_some()).await;

  assert_eq!((rooms.window(OWNER), rooms.window(OTHER)), (Some(true), Some(false)));

  rooms.session.let_go();
  rooms.over().await;
}

#[tokio::test]
async fn a_screen_opened_late_is_handed_the_window_as_it_stands() {
  let rooms = Rooms::new(StandInSession::new("agent-a@main", "Answered.")).await;
  let events = Arc::new(Events::new());
  let receiver = rooms.standing.receiver.clone().with_news(events.clone());
  let lane = Lane::main(AGENT);
  let standing = || {
    let present = events.present().into_iter();

    present
      .filter(|event| event["type"] == "loop" && event["chatId"] == OWNER)
      .map(|event| event["window"].as_bool())
      .collect::<Vec<_>>()
  };
  let looping = loops::begin(&receiver, &lane, OWNER, false);

  loops::window_written(&receiver, &lane, OWNER, now_ms() + LATER_MS);

  assert_eq!(standing(), [Some(true)]);

  loops::window_written(&receiver, &lane, OWNER, 0);

  assert_eq!(standing(), [Some(false)]);

  drop(looping);

  assert!(standing().is_empty());
}
