//! The default answerer's road closed by the rest (docs/receiver.md; docs/wake.md, 「Who reaches the
//! session」; docs/bmo-window.md, 「Quiet instruction」; docs/messages.md, 「Backlog」): the owner's words in
//! his own chat wait with no send and no failure and are answered once the rest lifts, words that wake a
//! supervisor on an open road in a room other than the owner's still start that supervisor's round, and a
//! quiet instruction for the rested road waits for it rather than failing in rounds and being let go. The
//! same holds of a road closed while the deployment does not rest, and of a round that comes back closed.

use std::sync::Arc;
use std::time::Duration;

use bmo_receiver::chat::around::Around;
use bmo_receiver::chat::conversation::Timings;
use bmo_receiver::chat::instructions::{Queued, deliver_pending, queue};
use bmo_receiver::chat::restart::{backlog_since, lift_rest_if_due, resume_backlog_since};
use bmo_receiver::chat::runner::Runner;
use bmo_receiver::chat::talk::{TalkFailure, TalkRequest};
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::now_ms;
use bmo_receiver::receiver::wake::rest::Closings;
use bmo_receiver::receiver::{Context, Inbound, Room, rows};
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_ports::agency::{Closing, Rest, RestKind};
use serde_json::json;

use crate::integration::common::Scratch;
use crate::integration::common::helpers::until;
use crate::integration::common::session::{StandInSession, no_stages};
use crate::integration::common::units::{
  ADDRESS, AGENT, OWNER, StandInChat, Standing, deployment, registration, unrun, woken,
};

/// The supervisor on an open road, owned by the person's account.
const SUPERVISOR: &str = "agent-b";

/// The person whose own BMO the supervisor is, and the account the account model links them to.
const PERSON: i64 = 9601;
const ACCOUNT: i64 = 96;

/// The person's private room with their own BMO, and a group room naming the supervisor.
const PRIVATE: i64 = -161;
const GROUP: i64 = -162;

/// The owner's words in his own chat, whose round the default answerer's session fails.
const ASKED: &str = "is anyone there";

fn said(chat_id: i64, message_id: i64, sender: i64, text: &str) -> Inbound {
  Inbound {
    chat_id,
    message_id,
    sender_id: Some(sender),
    sender_name: "tester".into(),
    sent_at: (1_760_000_000 + message_id) * 1_000,
    text: text.into(),
    image_path: None,
    image_state: None,
    transcript: None,
    voice_seconds: None,
    voice_state: None,
    reply_to_message_id: None,
    quoted_passage: None,
    via: "road-a".into(),
    mode: Some("bot-account".into()),
    via_reader: None,
    agents_own: None,
    reader_account: None,
    album: None,
  }
}

fn room(private_to: Option<i64>) -> Room {
  Room {
    identity: None,
    private_to,
    sealed: false,
  }
}

/// The receiver's own wake and conversations over the stand-in units, with the rest standing and only the
/// supervisor's road answering through it.
struct Rested {
  scratch: Scratch,
  _data: tempfile::TempDir,
  standing: Standing,
  session: Arc<StandInSession>,
  runner: Runner,
}

impl Rested {
  async fn new() -> Self {
    Self::trying_closed_after(Duration::from_secs(60), Duration::from_secs(60)).await
  }

  // The same, an agent a round came back closed for tried again after `retry`, and a lane reopening a
  // room's words after `reopen`.
  async fn trying_closed_after(retry: Duration, reopen: Duration) -> Self {
    let scratch = Scratch::new().await;

    no_stages(scratch.db()).await;

    let data = tempfile::tempdir().unwrap();

    let chat = Arc::new(
      StandInChat::new("road-a")
        .owners(OWNER)
        .holding(&[PRIVATE, GROUP])
        .privating(PRIVATE, PERSON),
    );

    // The owner's account answers its rooms, so a supervisor with no account of its own there answers in it.
    chat.moding(bmo_chat_client::ChatVoice::HumanAvatar, bmo_chat_client::ChatModeStanding::Active);
    let mut standing = woken(unrun(scratch.db(), DataRoot::new(data.path()), vec![chat], deployment()));

    standing.receiver = standing.receiver.retrying_closed_after(retry).reopening_after(reopen);

    let session = Arc::new(StandInSession::new("session-a", "Here."));
    let receiver = standing.receiver.clone();
    let timings = Timings {
      queue: Duration::from_millis(1),
      window: Some(Duration::from_secs(60)),
      look: Duration::from_millis(5),
      ..Timings::of_policy()
    };
    let runner = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings, AGENT);
    let mut supervisor = registration(SUPERVISOR, "Agent B", vec![SUPERVISOR], None);

    supervisor.row.insert("ownerAccount".to_owned(), json!(ACCOUNT));
    standing
      .agency
      .registering(vec![registration(AGENT, "Agent A", vec![ADDRESS], None), supervisor]);
    standing.agency.carrying_on(session.clone());
    standing.agency.at_rest(Rest {
      resting: true,
      until: Some(4_102_444_800),
      kind: Some(RestKind::Limit),
    });
    standing.agency.answering_on_their_roads(vec![SUPERVISOR.to_owned()]);
    standing.web.linking(PERSON, ACCOUNT.to_string());
    receiver.hold_runner(Arc::new(runner.clone()));
    // Each room's first launch is paced behind the last on the real clock; these rooms count as launched, so the
    // supervisor's round is not held behind the default answerer's.
    receiver.launches().lock().await.rooms.extend([OWNER, PRIVATE, GROUP]);

    // The supervisor answers both rooms in its owner's account, which takes their avatar switch on.
    for chat_id in [PRIVATE, GROUP] {
      rows::allow_chat(scratch.db(), chat_id).await.unwrap();
      bmo_receiver::roads::avatar::set(scratch.db(), chat_id, true, 0).await.unwrap();
    }

    scratch
      .run(
        r#"INSERT INTO "room_supervisors" ("chat_id", "supervisor") VALUES ($1, $2)"#,
        vec![GROUP.into(), SUPERVISOR.into()],
      )
      .await;

    Rested {
      scratch,
      _data: data,
      standing,
      session,
      runner,
    }
  }

  async fn say(&self, message: Inbound, room: Room) {
    self.standing.receiver.message(&message, &Context::default(), room).await.unwrap();
  }

  // The deployment resting no more, every road open until one is closed.
  fn stops_resting(&self) {
    self.standing.agency.at_rest(Rest {
      resting: false,
      until: None,
      kind: None,
    });
  }

  // The sends whose prompt holds `words`.
  fn sends_holding(&self, words: &str) -> usize {
    self.session.prompts().iter().filter(|prompt| prompt.contains(words)).count()
  }

  // Each send from now on ends closed, before or after its words went out.
  fn ending_closed(&self, sent: bool) {
    self.session.end_as(Some(json!({
      "outcome": "failed",
      "reason": "nothing answers",
      "failure": { "kind": "closed", "why": "limit", "until": null, "sent": sent,
        "reason": "nothing answers" },
    })));
  }

  async fn count(&self, table: &str, whose: &str) -> i64 {
    self
      .scratch
      .count(&format!(r#"SELECT COUNT(*) FROM "{table}" WHERE {whose}"#), vec![])
      .await
  }

  fn went_out(&self, chat_id: i64) -> bool {
    self.session.rooms().contains(&Some(chat_id))
  }

  // The owner's words in his own chat while the rest closes the default answerer's road: no send goes out, no
  // round fails, and the words stay unread.
  async fn held_in_the_owners_chat(&self) {
    rows::set_last_read(self.scratch.db(), OWNER, 0).await.unwrap();
    self.say(said(OWNER, 1, OWNER, ASKED), room(Some(OWNER))).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    assert!(!self.went_out(OWNER), "no send went out in the owner's chat");
    assert!(self.standing.heard.events("run-failed").is_empty(), "no round failed");
    assert!(
      !rows::is_read(self.scratch.db(), OWNER, 1).await.unwrap(),
      "the owner's words stay unread"
    );
  }

  // The row's standing as `handed|failures|let go`.
  async fn row(&self, id: i64) -> Vec<String> {
    self
      .scratch
      .texts(&format!(
        r#"SELECT (CASE WHEN "handed_at" IS NULL THEN 'pending' ELSE 'handed' END) || '|' || "failures" || '|' || COALESCE("let_go", '-') FROM "instructions" WHERE "id" = {id}"#
      ))
      .await
  }
}

#[tokio::test]
async fn a_persons_words_in_their_own_supervisors_room_start_its_round_while_the_default_road_rests() {
  let rested = Rested::new().await;

  rested.held_in_the_owners_chat().await;
  rested.say(said(PRIVATE, 2, PERSON, "are you there"), room(Some(PERSON))).await;

  until("the supervisor's send in the private room", || rested.went_out(PRIVATE)).await;
}

#[tokio::test]
async fn the_owners_words_in_a_group_room_naming_a_supervisor_start_its_round_while_the_default_road_rests()
{
  let rested = Rested::new().await;

  rested.held_in_the_owners_chat().await;
  // A chat service's group room is never answered alone, so the owner's words call the supervisor by name.
  rested
    .say(said(GROUP, 2, OWNER, &format!("{SUPERVISOR}, what is planned for today")), room(None))
    .await;

  until("the supervisor's send in the group room", || rested.went_out(GROUP)).await;
}

#[tokio::test]
async fn an_instruction_for_a_rested_road_waits_for_it_uncounted_and_goes_once_the_road_answers() {
  let rested = Rested::new().await;
  let receiver = &rested.standing.receiver;
  let text = "a notice for the owner";
  // The default answerer answers that room as its owner, so only the rest holds the row.
  bmo_receiver::roads::avatar::set(receiver.db(), OWNER, true, 1).await.unwrap();

  let id = queue(receiver.db(), AGENT, OWNER, text, &Queued::default()).await.unwrap();
  let mut last = 0;

  deliver_pending(receiver, &rested.runner, &mut last, now_ms(), 0).await.unwrap();

  assert_eq!(rested.row(id).await, ["pending|0|-"], "the rested road's row waits, uncounted");
  assert!(rested.session.prompts().is_empty());

  rested.standing.agency.answering_on_their_roads(vec![AGENT.to_owned()]);
  deliver_pending(receiver, &rested.runner, &mut last, now_ms(), 0).await.unwrap();

  until("the row's send", || rested.session.prompts().iter().any(|prompt| prompt.contains(text))).await;
}

// A console talk is a round of the owner's chat on the default answerer's session: while the rest closes that
// road it is refused as resting before any send goes out, and once the road answers it goes out.
#[tokio::test]
async fn a_talk_while_the_rest_closes_the_default_road_is_refused_as_resting_with_no_send() {
  let rested = Rested::new().await;
  let talk = TalkRequest {
    head: vec!["A document".to_owned()],
    messages: vec![],
    said: "what does this say".to_owned(),
    room: None,
  };
  let conversations = rested.runner.default_answerer();

  assert_eq!(conversations.talk(&talk).await, Err(TalkFailure::Resting));
  assert!(rested.session.prompts().is_empty(), "no send went out");

  rested.standing.agency.answering_on_their_roads(vec![AGENT.to_owned()]);

  assert_ne!(conversations.talk(&talk).await, Err(TalkFailure::Resting));
  assert!(!rested.session.prompts().is_empty(), "the send went out");
}

// The words the rest held in the owner's chat are answered once it lifts, by the backlog reaching back to the
// moment the rest first held a word, however long ago; nothing lifts while the deployment still rests.
#[tokio::test]
async fn the_owners_words_wait_through_the_rest_and_are_answered_once_it_lifts() {
  let rested = Rested::new().await;
  let receiver = &rested.standing.receiver;

  rested.held_in_the_owners_chat().await;

  assert_eq!(lift_rest_if_due(receiver).await.unwrap(), None, "nothing lifts while the rest stands");

  rested.standing.agency.at_rest(Rest {
    resting: false,
    until: None,
    kind: None,
  });
  rested
    .standing
    .agency
    .answering_on_their_roads(vec![AGENT.to_owned(), SUPERVISOR.to_owned()]);
  *rested.standing.agency.passed.lock().unwrap() = Some(RestKind::Limit);

  let since = lift_rest_if_due(receiver).await.unwrap().expect("the rest lifted");

  *rested.standing.agency.passed.lock().unwrap() = None;

  assert_eq!(
    since,
    said(OWNER, 1, OWNER, ASKED).sent_at,
    "the backlog reaches back to the held words"
  );

  resume_backlog_since(receiver, &rested.runner, since).await.unwrap();

  until("the owner's held words answered", || {
    rested.session.prompts().iter().any(|prompt| prompt.contains(ASKED))
  })
  .await;
  assert_eq!(lift_rest_if_due(receiver).await.unwrap(), None, "the lift is answered once");
}

#[test]
fn a_lifted_rests_backlog_reaches_back_to_the_earlier_of_the_held_words_and_its_while() {
  let now = 1_800_000_000_000;
  let within = now - CHAT_ROUND.backlog.within_minutes * 60_000;

  assert_eq!(backlog_since(None, now), within);
  assert_eq!(backlog_since(Some(within - 1), now), within - 1);
  assert_eq!(backlog_since(Some(now - 1), now), within);
}

#[tokio::test]
async fn rows_wait_uncounted_on_a_closed_road_with_no_rest_and_go_once_each_in_their_order() {
  let rested = Rested::new().await;
  let receiver = &rested.standing.receiver;
  let texts = ["the first notice", "the second notice"];

  rested.stops_resting();
  rested.standing.agency.closing_road(AGENT, "limit", None);
  bmo_receiver::roads::avatar::set(receiver.db(), OWNER, true, 1).await.unwrap();

  let first = queue(receiver.db(), AGENT, OWNER, texts[0], &Queued::default()).await.unwrap();
  let second = queue(receiver.db(), AGENT, OWNER, texts[1], &Queued::default()).await.unwrap();
  let mut last = 0;

  deliver_pending(receiver, &rested.runner, &mut last, now_ms(), 0).await.unwrap();

  assert_eq!(rested.row(first).await, ["pending|0|-"]);
  assert_eq!(rested.row(second).await, ["pending|0|-"]);
  assert!(rested.session.prompts().is_empty(), "no send went out");

  rested.standing.agency.opening_road(AGENT);
  deliver_pending(receiver, &rested.runner, &mut last, now_ms(), 0).await.unwrap();

  until("both rows sent", || rested.sends_holding(texts[1]) > 0 && rested.runner.idle()).await;

  let sent = rested.session.prompts().concat();

  assert_eq!(texts.map(|text| sent.matches(text).count()), [1, 1]);
  assert!(sent.find(texts[0]) < sent.find(texts[1]), "in their order");
}

#[tokio::test]
async fn a_row_whose_rounds_come_back_closed_is_kept_past_the_failure_limit_and_nothing_is_said() {
  for sent in [false, true] {
    let rested = Rested::trying_closed_after(Duration::ZERO, Duration::from_secs(60)).await;
    let receiver = &rested.standing.receiver;
    let text = "a notice for the owner";
    let rounds = usize::try_from(CHAT_ROUND.instructions.failure_limit).unwrap() + 2;

    rested.stops_resting();
    rested.ending_closed(sent);
    bmo_receiver::roads::avatar::set(receiver.db(), OWNER, true, 1).await.unwrap();

    let id = queue(receiver.db(), AGENT, OWNER, text, &Queued::default()).await.unwrap();
    let mut last = 0;

    for round in 1..=rounds {
      deliver_pending(receiver, &rested.runner, &mut last, now_ms(), 0).await.unwrap();
      until("the closed round's send", || {
        rested.sends_holding(text) >= round && rested.runner.idle()
      })
      .await;
      tokio::time::timeout(Duration::from_secs(10), async {
        while rested.row(id).await != ["pending|0|-"] {
          tokio::time::sleep(Duration::from_millis(5)).await;
        }
      })
      .await
      .expect("the row comes back uncounted");
    }

    assert_eq!(rested.count("instructions", r#""kind" = 'failure-order'"#).await, 0, "sent {sent}");
    assert_eq!(rested.count("messages", "TRUE").await, 0, "the room hears nothing, sent {sent}");
  }
}

#[tokio::test]
async fn words_a_closed_round_never_sent_are_answered_once_the_road_takes_them() {
  let rested = Rested::trying_closed_after(Duration::from_millis(100), Duration::from_millis(400)).await;
  let receiver = &rested.standing.receiver;

  rested.stops_resting();
  rested.ending_closed(false);
  bmo_receiver::roads::avatar::set(receiver.db(), OWNER, true, 1).await.unwrap();
  rows::set_last_read(rested.scratch.db(), OWNER, 0).await.unwrap();
  rested.say(said(OWNER, 1, OWNER, ASKED), room(Some(OWNER))).await;

  until("the closed round", || rested.sends_holding(ASKED) == 1 && rested.runner.idle()).await;

  assert!(!rows::is_read(rested.scratch.db(), OWNER, 1).await.unwrap(), "the words stay unread");

  rested.session.end_as(None);

  until("the lane's own next round", || rested.sends_holding(ASKED) == 2 && rested.runner.idle()).await;

  let since = lift_rest_if_due(receiver).await.unwrap().expect("the held words are taken up");

  resume_backlog_since(receiver, &rested.runner, since).await.unwrap();

  tokio::time::sleep(Duration::from_millis(100)).await;
  assert_eq!(lift_rest_if_due(receiver).await.unwrap(), None);
  assert_eq!(rested.sends_holding(ASKED), 2, "one closed send and one answered");
}

#[tokio::test]
async fn words_held_from_two_agents_are_served_as_each_ones_own_road_opens() {
  let rested = Rested::new().await;
  let receiver = &rested.standing.receiver;
  let theirs = "are you there";

  rested.stops_resting();
  rested.standing.agency.closing_road(AGENT, "limit", None);
  rested.standing.agency.closing_road(SUPERVISOR, "own-closed", None);
  bmo_receiver::roads::avatar::set(receiver.db(), OWNER, true, 1).await.unwrap();
  rows::set_last_read(rested.scratch.db(), OWNER, 0).await.unwrap();
  rows::set_last_read(rested.scratch.db(), PRIVATE, 0).await.unwrap();
  rested.say(said(OWNER, 1, OWNER, ASKED), room(Some(OWNER))).await;
  rested.say(said(PRIVATE, 2, PERSON, theirs), room(Some(PERSON))).await;
  tokio::time::sleep(Duration::from_millis(50)).await;

  assert_eq!(lift_rest_if_due(receiver).await.unwrap(), None, "both roads are closed");

  rested.standing.agency.opening_road(SUPERVISOR);

  let since = lift_rest_if_due(receiver).await.unwrap().expect("one road opened");

  assert_eq!(since.min(said(PRIVATE, 2, PERSON, theirs).sent_at), since);
  resume_backlog_since(receiver, &rested.runner, since).await.unwrap();

  until("the supervisor's words answered", || {
    rested.sends_holding(theirs) == 1 && rested.runner.idle()
  })
  .await;
  assert_eq!(rested.sends_holding(ASKED), 0, "the closed road's words wait");
  assert_eq!(lift_rest_if_due(receiver).await.unwrap(), None, "the closed road brings no lift again");

  rested.standing.agency.opening_road(AGENT);

  let since = lift_rest_if_due(receiver).await.unwrap().expect("the other road opened");

  resume_backlog_since(receiver, &rested.runner, since).await.unwrap();

  until("the owner's words answered", || {
    rested.sends_holding(ASKED) == 1 && rested.runner.idle()
  })
  .await;
  assert_eq!(rested.sends_holding(theirs), 1, "served once");
}

#[tokio::test]
async fn a_row_of_an_agent_just_found_closed_waits_out_its_retry() {
  let rested = Rested::new().await;
  let receiver = &rested.standing.receiver;
  let text = "a notice for the owner";

  rested.stops_resting();
  rested.ending_closed(false);
  bmo_receiver::roads::avatar::set(receiver.db(), OWNER, true, 1).await.unwrap();

  let id = queue(receiver.db(), AGENT, OWNER, text, &Queued::default()).await.unwrap();
  let mut last = 0;

  deliver_pending(receiver, &rested.runner, &mut last, now_ms(), 0).await.unwrap();
  until("the closed round", || rested.sends_holding(text) == 1 && rested.runner.idle()).await;
  deliver_pending(receiver, &rested.runner, &mut last, now_ms(), 0).await.unwrap();
  tokio::time::sleep(Duration::from_millis(50)).await;

  assert_eq!(rested.sends_holding(text), 1, "not tried again yet");
  assert_eq!(rested.row(id).await, ["pending|0|-"]);
}

#[test]
fn the_wait_for_a_closed_agent_doubles_and_never_passes_the_closings_end() {
  let closings = Closings::trying_after(Duration::from_secs(1));
  let closed = |until| Closing {
    why: "limit".to_owned(),
    until,
  };

  closings.note(AGENT, closed(None), 0);
  assert!(closings.holds(AGENT, 999) && !closings.holds(AGENT, 1_000));

  closings.note(AGENT, closed(None), 1_000);
  assert!(closings.holds(AGENT, 2_999) && !closings.holds(AGENT, 3_000));

  closings.note(AGENT, closed(Some(4)), 3_000);
  assert!(closings.holds(AGENT, 3_999) && !closings.holds(AGENT, 4_000));

  closings.clear(AGENT);
  assert!(closings.known(AGENT, 0).is_none());
}
