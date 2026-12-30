//! A live talk answered apart (docs/messages.md, 「The live talk」): which lane takes a room's words while its
//! talk stands, what the talk's session is told as it opens, and how the talk ends. A talk is answered apart where
//! its supervisor's settings say so; where they say nothing that can be read, the working lane answers it as before.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use receiver_policy::chat_round::{CHAT_ROUND, LiveLane};
use receiver_policy::fill_marks;
use receiver_ports::agency::{Agent, Session};
use receiver_ports::http::PortFailure;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::attach::answered_within;
use super::instructions::{self, Queued, TalkTakes, queue};
use super::lane::Lane;
use super::live;
use super::reply::OutgoingReply;
use super::shape::Reading;
use super::spoken;
use super::talk_floor;
use super::talk_report::{self, Sending};
use super::talk_review::{self, Kind, Trace};
use super::talk_work;
use crate::form::{outgoing, strip_prompt_scaffolding};
use crate::receiver::speech::KeptLine;
use crate::receiver::{Inbound, Receiver, rows};
use crate::roads::providers::Carried;
use crate::store::settings;
use crate::{Fault, now_ms};

// What a room's talk is kept under across a restart.
const KEPT: &str = "live_talk:";

/// What a supervisor's settings say of a talk answered apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setup {
  /// Whether the talk's session and the working session tell each other anything.
  pub exchange: bool,
}

impl Setup {
  /// The supervisor's as the agency answers them, none where its talks go to the working session or the settings
  /// could not be read.
  pub async fn of(receiver: &Receiver, agent: &str) -> Option<Self> {
    let found = match supervisor_read(receiver, agent).await {
      Ok(found) => found?,
      Err(why) => {
        eprintln!("the live talk settings of {agent} could not be read: {why}");
        return None;
      }
    };
    Self::read(&found.row)
  }

  fn read(row: &Map<String, Value>) -> Option<Self> {
    (row.get("liveAnswer").and_then(Value::as_str) == Some("separate")).then(|| Setup {
      exchange: row.get("liveExchange").and_then(Value::as_bool) != Some(false),
    })
  }
}

/// Whether the supervisor's talks are on, answered apart and told of its working session's work.
pub async fn told_of_work(receiver: &Receiver, agent: &str) -> bool {
  match supervisor_read(receiver, agent).await {
    Ok(Some(found)) => {
      found.row.get("liveOn").and_then(Value::as_bool) == Some(true)
        && Setup::read(&found.row).is_some_and(|setup| setup.exchange)
    }
    Ok(None) => false,
    Err(why) => {
      eprintln!("the live talk settings of {agent} could not be read: {why}");
      false
    }
  }
}

// Bounded, since a round waits on what it says.
pub(super) async fn supervisor_read(
  receiver: &Receiver,
  agent: &str,
) -> Result<Option<Agent>, PortFailure> {
  let agency = receiver.units().agency.clone();

  answered_within(receiver.answer_within(), "the supervisor's settings", agency.supervisor(agent)).await
}

// One room's talk answered apart.
#[derive(Clone, Debug)]
struct Apart {
  agent: String,
  setup: Setup,
  // Which talk of the room this is, and how many words it has taken: what a timer set on either is judged by.
  talk: u64,
  taken: u64,
  // The moment its web names it by, the same across that web's reconnects.
  since: i64,
  // How often its web has let it go, so only the latest of those ends it.
  closes: u64,
  // The room's last line as this stretch of it began, none where the room held none.
  first: Option<i64>,
  // The parts he has said in it.
  parts: u32,
  // Whether the session answering may hold news he has not heard.
  unheard: bool,
  // Whether the session in use has been told of this talk.
  told: bool,
  // How often a round of its lane failed.
  failures: u32,
  // Whether its web let it go, which a reconnect while it is waited for takes back.
  closing: bool,
  // Whether that reconnect may still come, whichever lane answers the talk.
  awaited: bool,
  // Whether the room is back on the working lane until he speaks again.
  resting: bool,
  // Whether the working lane took the talk after its own lane failed it.
  fallen: bool,
  // The `[work]` lines the talk's session was last told.
  work: String,
  // The sender number of who speaks in it.
  speaker: i64,
  // The talk's session as its start answered it, which its sends go on until one is refused.
  session: Option<Session>,
  // The line of the items standing for the room as last read, `Some(None)` where there was none; none before a
  // read answered.
  work_items: Option<Option<String>>,
}

/// What a room's talk opening came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Stood {
  /// A talk of the room already answered apart by this supervisor goes on, with its number and the words it has
  /// taken.
  Again(u64, u64),
  /// A talk new to the room, by its number.
  New(u64),
}

/// What a room's word is to its talk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Word {
  /// A part the talk's speaker said.
  Said,
  /// A sound of the talk that woke the room.
  Heard,
  /// A line written in the room.
  Written,
  /// A part or a sound a restart left unread, which the talk's count of parts already holds.
  Left,
}

/// A word the talk's lane took: the talk and the count an idle clock is judged by, and whether it took the room
/// back from a rest.
#[derive(Clone, Copy, Debug)]
pub struct Taken {
  pub talk: u64,
  pub count: u64,
  pub woke: bool,
}

/// The note a talk's session is owed with its next send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owed {
  /// A session new to the talk is told everything.
  Full,
  /// A session kept from the talk before is told what passed since.
  Since,
}

#[derive(Default)]
struct Held {
  rooms: HashMap<i64, Apart>,
  talks: u64,
}

/// Every room's talk answered apart, cloned freely.
#[derive(Clone, Default)]
pub struct Lanes {
  held: Arc<Mutex<Held>>,
  // Held across choosing a lane and queueing on it, and across a room's hand back and drain, so no word lands in a
  // lane already emptied.
  routing: Arc<tokio::sync::Mutex<()>>,
  // Held while a room's report is read, written and marked, so two writers tell no line twice.
  reporting: Arc<tokio::sync::Mutex<()>>,
}

impl Lanes {
  fn held(&self) -> MutexGuard<'_, Held> {
    self.held.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// Held while a word is given its lane and queued there.
  pub async fn routing(&self) -> tokio::sync::MutexGuard<'_, ()> {
    self.routing.lock().await
  }

  /// Held while a room's report is written.
  pub async fn reporting(&self) -> tokio::sync::MutexGuard<'_, ()> {
    self.reporting.lock().await
  }

  /// How the room's talk takes a row addressed to its lane.
  pub fn takes_rows(&self, room: i64, agent: &str) -> TalkTakes {
    match self.held().rooms.get(&room).filter(|apart| apart.agent == agent && !apart.fallen) {
      Some(apart) if apart.closing && !apart.resting => TalkTakes::Later,
      Some(apart) if !apart.resting => TalkTakes::Now,
      _ => TalkTakes::Never,
    }
  }

  /// The settings of the talk `agent` answers apart in the room, while its lane takes what is handed to it.
  pub fn beside(&self, room: i64, agent: &str) -> Option<Setup> {
    let (_, setup) = self.standing_in(room).filter(|(held, _)| held == agent)?;

    (self.takes_rows(room, agent) != TalkTakes::Never).then_some(setup)
  }

  // Whether the `[work]` lines differ from the last the talk's session was told, which they become.
  fn worked(&self, room: i64, lines: &str) -> bool {
    let mut held = self.held();
    let Some(apart) = held.rooms.get_mut(&room) else { return false };
    let changed = apart.work != lines;

    apart.work = lines.to_owned();

    changed
  }

  /// The rooms where a talk of `agent`'s is answered apart.
  pub fn rooms_of(&self, agent: &str) -> Vec<i64> {
    let held = self.held();
    let theirs = held.rooms.iter().filter(|(_, apart)| apart.agent == agent && !apart.fallen);

    theirs.map(|(room, _)| *room).collect()
  }

  /// The supervisor and settings of the room's talk, where one is on its own lane or ending from it.
  pub fn standing_in(&self, room: i64) -> Option<(String, Setup)> {
    let held = self.held();
    let apart = held.rooms.get(&room).filter(|apart| !apart.fallen)?;

    Some((apart.agent.clone(), apart.setup))
  }

  /// Whether a talk answered apart stands in the room.
  pub fn stands(&self, room: i64) -> bool {
    self.held().rooms.contains_key(&room)
  }

  /// The rooms whose talk was let go and may still come back.
  pub fn awaited_rooms(&self) -> Vec<i64> {
    let held = self.held();

    held.rooms.iter().filter(|(_, apart)| apart.awaited).map(|(room, _)| *room).collect()
  }

  /// Whether the room's talk was let go by its web and is not yet given up.
  pub fn awaited(&self, room: i64) -> bool {
    self.held().rooms.get(&room).is_some_and(|apart| apart.awaited)
  }

  /// Whether the room's talk is on its own lane now: not let go, not resting and not left to the working lane.
  pub fn answers(&self, room: i64) -> bool {
    self
      .held()
      .rooms
      .get(&room)
      .is_some_and(|apart| !(apart.closing || apart.resting || apart.fallen))
  }

  // Whether the room's talk is still the one numbered `talk`, or gone.
  fn current(&self, room: i64, talk: u64) -> bool {
    self.held().rooms.get(&room).is_none_or(|apart| apart.talk == talk)
  }

  fn began_at(&self, room: i64, first: Option<i64>) {
    if let Some(apart) = self.held().rooms.get_mut(&room) {
      apart.first = first;
    }
  }

  /// The room's talk session no longer counted as told of the talk, so its next send says what passed since.
  pub fn untold(&self, room: i64) {
    if let Some(apart) = self.held().rooms.get_mut(&room) {
      apart.told = false;
    }
  }

  // The room's talk set to be answered apart by `agent`, and the other supervisor's it took the place of.
  // A talk left to the working lane stays there across its web's reconnects, which name it by the same moment.
  fn stand(
    &self,
    room: i64,
    agent: &str,
    since: i64,
    setup: Setup,
    speaker: i64,
  ) -> (Stood, Option<(String, Ending)>) {
    let mut held = self.held();

    if let Some(apart) = held.rooms.get_mut(&room)
      && apart.agent == agent
      && (!apart.fallen || apart.since == since)
    {
      apart.closing = false;
      apart.awaited = false;
      apart.resting = false;
      apart.since = since;
      apart.setup = setup;
      apart.speaker = speaker;

      return (Stood::Again(apart.talk, apart.taken), None);
    }

    held.talks += 1;

    let talk = held.talks;
    let before = held.rooms.insert(
      room,
      Apart {
        agent: agent.to_owned(),
        setup,
        talk,
        taken: 0,
        since,
        closes: 0,
        first: None,
        parts: 0,
        unheard: false,
        told: false,
        failures: 0,
        closing: false,
        awaited: false,
        resting: false,
        fallen: false,
        work: String::new(),
        speaker,
        session: None,
        work_items: None,
      },
    );

    // The same supervisor's fallen talk left nothing on the lane the new one takes.
    let replaced = before.filter(|apart| apart.agent != agent);

    (Stood::New(talk), replaced.map(|apart| (apart.agent.clone(), Ending::of(&apart))))
  }

  // A talk a stopped process left open, its session taken as told of it.
  fn restore(&self, room: i64, left: &Kept, since: i64, speaker: i64, setup: Setup, parts: u32) {
    self.stand(room, &left.agent, since, setup, speaker);

    if let Some(apart) = self.held().rooms.get_mut(&room) {
      apart.first = left.first;
      apart.parts = parts;
      apart.told = true;
    }
  }

  /// Whether the talk's lane takes a word of the room's for `agent`; the word counted where it does.
  pub fn takes(&self, room: i64, agent: &str, word: Word) -> Option<Taken> {
    let mut held = self.held();
    let apart = held.rooms.get_mut(&room)?;
    let written = apart.setup.exchange && !apart.resting;

    let of_the_talk = word != Word::Written;

    if apart.agent != agent || apart.fallen || apart.closing || !(of_the_talk || written) {
      return None;
    }

    let woke = of_the_talk && apart.resting;

    apart.taken += 1;

    if of_the_talk {
      apart.resting = false;
    }

    if word == Word::Said {
      apart.parts += 1;
    }

    Some(Taken {
      talk: apart.talk,
      count: apart.taken,
      woke,
    })
  }

  /// The note the room's talk owes the session its start answered `resumed` for, none where it has been told.
  pub fn owed(&self, room: i64, resumed: bool) -> Option<(Owed, Setup)> {
    let held = self.held();
    let apart = held.rooms.get(&room)?;
    let owed = match (resumed, apart.told) {
      (false, _) => Owed::Full,
      (true, false) => Owed::Since,
      (true, true) => return None,
    };

    Some((owed, apart.setup))
  }

  /// The session `agent`'s talk in the room keeps from its start.
  pub fn session(&self, room: i64, agent: &str) -> Option<Session> {
    self.held().rooms.get(&room).filter(|apart| apart.agent == agent)?.session.clone()
  }

  /// The session a start answered, kept for `agent`'s talk in the room.
  pub fn keep_session(&self, room: i64, agent: &str, session: &Session) {
    if let Some(apart) = self.held().rooms.get_mut(&room).filter(|apart| apart.agent == agent) {
      apart.session = Some(session.clone());
    }
  }

  /// A send went into the talk's kept session, so it goes on from here.
  pub fn entered(&self, room: i64) {
    if let Some(session) = self.held().rooms.get_mut(&room).and_then(|apart| apart.session.as_mut()) {
      session.resumed = true;
    }
  }

  /// The room's talk session to be started again before its next send.
  pub fn forget_session(&self, room: i64) {
    if let Some(apart) = self.held().rooms.get_mut(&room) {
      apart.session = None;
    }
  }

  /// The sender number of who speaks in the room's talk.
  fn speaker(&self, room: i64) -> Option<i64> {
    self.held().rooms.get(&room).map(|apart| apart.speaker)
  }

  pub(super) fn work_items(&self, room: i64) -> Option<Option<String>> {
    self.held().rooms.get(&room)?.work_items.clone()
  }

  pub(super) fn keep_work_items(&self, room: i64, items: &Option<String>) {
    if let Some(apart) = self.held().rooms.get_mut(&room) {
      apart.work_items = Some(items.clone());
    }
  }

  /// The room's talk session told of the talk.
  pub fn told(&self, room: i64) {
    if let Some(apart) = self.held().rooms.get_mut(&room) {
      apart.told = true;
    }
  }

  /// A round of the talk's lane failed: whether the lane has the one more try, the working lane taking the talk
  /// otherwise. None where no talk stands apart in the room.
  pub fn failed(&self, room: i64) -> Option<bool> {
    let mut held = self.held();
    let apart = held.rooms.get_mut(&room)?;

    apart.failures += 1;
    apart.told = false;
    apart.session = None;
    apart.fallen = apart.failures > 1;

    Some(!apart.fallen)
  }

  // The talk let go by its web, waiting for it: its number, and which letting go of it this is.
  fn closing(&self, room: i64) -> Option<(u64, u64)> {
    let mut held = self.held();
    let apart = held.rooms.get_mut(&room)?;

    apart.closing = true;
    apart.awaited = true;
    apart.closes += 1;

    Some((apart.talk, apart.closes))
  }

  // The room handed back to the working lane where `still` holds of the talk, with what its end needs.
  fn hand_back(&self, room: i64, still: impl Fn(&Apart) -> bool) -> Option<(String, Ending)> {
    let mut held = self.held();
    let apart = held.rooms.get_mut(&room).filter(|apart| still(apart))?;

    apart.resting = true;
    apart.awaited = false;

    Some((apart.agent.clone(), Ending::of(apart)))
  }

  fn still_at(&self, room: i64, ending: &Ending) -> bool {
    self.held().rooms.get(&room).is_none_or(|apart| {
      apart.talk != ending.talk || (apart.taken == ending.taken && (apart.closing || apart.resting))
    })
  }

  /// Whether the session answering `agent`'s talk in the room may hold news he has not heard.
  pub fn unheard(&self, room: i64, agent: &str, unheard: bool) {
    if let Some(apart) = self.held().rooms.get_mut(&room).filter(|apart| apart.agent == agent) {
      apart.unheard = unheard;
    }
  }

  // The talk taken up by its end, so a second end of it hands nothing over again.
  fn summed(&self, room: i64, talk: u64) {
    if let Some(apart) = self.held().rooms.get_mut(&room).filter(|apart| apart.talk == talk) {
      apart.parts = 0;
      apart.unheard = false;
    }
  }

  fn gone(&self, room: i64, talk: u64) {
    let mut held = self.held();

    if held.rooms.get(&room).is_some_and(|apart| apart.talk == talk && apart.closing) {
      held.rooms.remove(&room);
    }
  }

  /// Everything kept of a room's talk forgotten.
  pub fn forget(&self, room: i64) {
    self.held().rooms.remove(&room);
  }
}

// What a talk's end reads of it, as it stood when the room was handed back.
#[derive(Clone, Debug)]
struct Ending {
  setup: Setup,
  talk: u64,
  taken: u64,
  parts: u32,
  unheard: bool,
  first: Option<i64>,
  fallen: bool,
}

impl Ending {
  fn of(apart: &Apart) -> Self {
    Ending {
      setup: apart.setup,
      talk: apart.talk,
      taken: apart.taken,
      parts: apart.parts,
      unheard: apart.unheard,
      first: apart.first,
      fallen: apart.fallen,
    }
  }
}

// A room's talk as it is kept across a restart, and where the talk's session last was in the room.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
  agent: String,
  exchange: bool,
  open: bool,
  /// The room's last line as the talk opened, none where it held none.
  first: Option<i64>,
  /// The room's last line as the talk before this one ended, and when.
  seen: Option<i64>,
  ended_at: Option<i64>,
  /// What a reconnect after a restart is taken back by, absent from a record an earlier release wrote.
  #[serde(default)]
  since: Option<i64>,
  #[serde(default)]
  speaker: Option<i64>,
}

fn key(room: i64) -> String {
  format!("{KEPT}{room}")
}

async fn kept(receiver: &Receiver, room: i64) -> Result<Option<Kept>, Fault> {
  let value = settings::get(receiver.db(), &key(room)).await?;

  Ok(value.and_then(|value| serde_json::from_str(&value).ok()))
}

async fn keep(receiver: &Receiver, room: i64, kept: &Kept) -> Result<(), Fault> {
  let value = serde_json::to_string(kept).map_err(|why| Fault::new(why.to_string()))?;

  settings::set(receiver.db(), &key(room), &value).await
}

async fn last_line(receiver: &Receiver, room: i64) -> Result<Option<i64>, Fault> {
  rows::mark_of(receiver.db(), room, None).await
}

// The room's lines after the one named, every line where none is: the room held none then.
async fn since(receiver: &Receiver, room: i64, after: Option<i64>) -> Result<Vec<Inbound>, Fault> {
  match after {
    Some(after) => rows::messages_after(receiver.db(), room, after, "").await,
    None => rows::recent_messages(receiver.db(), room, u64::MAX, "").await,
  }
}

fn policy() -> &'static LiveLane {
  &CHAT_ROUND.live_lane
}

/// The spans a talk counts as standing by.
pub fn spans(receiver: &Receiver) -> live::Spans {
  let (grace, idle) = receiver.talk_pace();
  let millis = |span: Duration| i64::try_from(span.as_millis()).unwrap_or(i64::MAX);

  live::Spans {
    lease: i64::try_from(policy().lease_ms).unwrap_or(i64::MAX),
    idle: millis(idle),
    grace: millis(grace),
    away: millis(receiver.talk_away()),
  }
}

/// How many rooms a talk stands in at `now`, as a deployment that would cut one asks.
pub fn standing(receiver: &Receiver, now: i64) -> usize {
  let mut rooms = receiver.live_talks().standing_rooms(now, spans(receiver));

  rooms.extend(receiver.talk_lanes().awaited_rooms());

  rooms.len()
}

/// A talk opened in the room with `agent`, named by its web as begun at `since`: answered apart where its settings say so, its session made ready at once
/// by a round that says nothing.
pub async fn opened(receiver: &Receiver, room: i64, agent: &str, since: i64, speaker: i64) {
  let lanes = receiver.talk_lanes();
  let Some(setup) = Setup::of(receiver, agent).await else {
    closed_now(receiver, room).await;
    return;
  };
  let (stood, replaced) = lanes.stand(room, agent, since, setup, speaker);

  if let Some((before, ending)) = replaced {
    spawn_wind_down(receiver.clone(), room, before, ending);
  }

  let talk = match stood {
    Stood::New(talk) => talk,
    Stood::Again(talk, taken) => {
      reopened(receiver, room).await;

      if let Err(why) = named_again(receiver, room, since, setup, speaker).await {
        eprintln!("chat {room}: the talk was not written down: {}", why.detail);
      }

      idle_clock(receiver.clone(), room, talk, taken);
      return;
    }
  };

  if let Err(why) = opening_kept(receiver, room, agent, setup, since, speaker).await {
    eprintln!("chat {room}: the talk was not written down: {}", why.detail);
  }

  let Some(runner) = receiver.runner() else { return };
  let conversations = runner.lane(&Lane::live(agent, room).key());

  if let Some(conversations) = conversations {
    conversations.instruct(room, policy().opening.clone(), None, None, Vec::new()).await;
  }

  idle_clock(receiver.clone(), room, talk, 0);
}

/// Lines told as held unsounded, or as held no more.
pub fn tell_held(receiver: &Receiver, room: i64, lines: &[talk_floor::Held], held: bool) {
  for line in lines {
    receiver
      .news()
      .publish(&crate::events::speech_held(room, line.briefing, line.message, held));
  }
}

/// Held lines the agent gave up: they leave the room, those that sounded meanwhile left there. A draft is recorded
/// as taken back.
pub async fn drop_lines(receiver: &Receiver, talk: &live::Talk, lines: &[talk_floor::Held]) {
  let mut messages = Vec::new();
  let mut unmade = Vec::new();

  for given in talk.floor.give_up(lines) {
    messages.extend(given.message);

    match given.draft {
      Some(draft) => withdrawn(receiver, talk, &draft.reply, given.briefing).await,
      None => unmade.push(given.briefing),
    }
  }

  if !messages.is_empty() {
    take_back(receiver, talk, &messages).await;
  }

  stop_speeches(receiver, talk.room, unmade);
}

/// The speech of a line a person spoke over stopped where it is still being made, apart from the caller.
pub fn stop_spoken_over(receiver: &Receiver, room: i64, message: i64) {
  let receiver = receiver.clone();

  tokio::spawn(async move {
    let Some(engine) = receiver.units().speech_engine().await else {
      return;
    };

    match engine.of_line(room, message, spoken::SPEECH).await {
      Ok(speeches) => {
        let making = speeches.iter().filter(|one| ["waiting", "speaking"].contains(&one.state.as_str()));

        stop_speeches(&receiver, room, making.map(|one| one.id).collect());
      }
      Err(why) => eprintln!("chat {room}: the speech of message {message} was not looked up: {why}"),
    }
  });
}

// Each speech stopped apart from the caller, which may hold the talk's order; a failure is the journal's alone.
fn stop_speeches(receiver: &Receiver, room: i64, briefings: Vec<i64>) {
  if briefings.is_empty() {
    return;
  }

  let receiver = receiver.clone();

  tokio::spawn(async move {
    let Some(engine) = receiver.units().speech_engine().await else {
      return;
    };

    for briefing in briefings {
      if let Err(why) = engine.stop(briefing).await {
        eprintln!("chat {room}: speech {briefing} was not stopped: {why}");
      }
    }
  });
}

async fn take_back(receiver: &Receiver, talk: &live::Talk, messages: &[i64]) {
  let room = talk.room;

  match live::keep_taken_back(receiver.db(), room, messages).await {
    Ok(gone) => {
      for line in gone {
        receiver.news().publish(&crate::events::message_changed(room, line));
        trace_taken_back(receiver, talk, Some(line)).await;
      }
    }
    Err(why) => eprintln!("chat {room}: a held line was not taken back: {}", why.detail),
  }
}

// The talk's trace of a held line given up, numberless where the line never reached the room.
async fn trace_taken_back(receiver: &Receiver, talk: &live::Talk, line: Option<i64>) {
  let outdated = Trace {
    room: talk.room,
    talk: &talk.key,
    line,
    kind: Kind::TakenBack,
    code: "outdated",
    numbers: &[],
  };

  talk_review::trace(receiver.db(), outdated).await;
}

/// A line never sent, spoken by `briefing`, kept in the room's record as taken back and carried to no chat service.
pub async fn withdrawn(receiver: &Receiver, talk: &live::Talk, reply: &OutgoingReply, briefing: i64) {
  let room = reply.chat_id;
  let text = outgoing(&strip_prompt_scaffolding(&reply.text));
  let agent = reply.agent.clone().unwrap_or_else(|| receiver.default_answerer());
  let line = KeptLine {
    chat_id: room,
    text: &text,
    reply_to: reply.reply_to,
    sent: None,
    agent: Some(&agent),
    voice: None,
    line: None,
    files_follow: false,
  };

  match receiver.speech().kept_uncarried(&line, Carried::words(&text)).await {
    Ok(kept) => {
      // Told the line first, so a listener holding the voice knows which message is gone.
      spoken::name_line(receiver, room, briefing, kept.message_id).await;

      take_back(receiver, talk, &[kept.message_id]).await;
    }
    Err(why) => {
      eprintln!("chat {room}: a held line taken back was not recorded: {why}");
      trace_taken_back(receiver, talk, None).await;
    }
  }
}

/// Lines let go: those in the room may sound, and the drafts are sent, in their order. `round` is the round whose
/// end or word let them go.
pub fn let_go(receiver: &Receiver, talk: &Arc<live::Talk>, released: talk_floor::Released) {
  tell_held(receiver, talk.room, &released.lines, false);

  if released.drafts.is_empty() {
    return;
  }

  for draft in &released.drafts {
    if let Some((voiced, _)) = &draft.reply.ready {
      receiver
        .news()
        .publish(&crate::events::speech_held(talk.room, voiced.briefing, None, false));
    }
  }

  send_drafts(receiver, released.drafts, Some(released.round));
}

// The drafts sent on their own task, which the service's stop waits for: `round` let them go, and they go out
// written where nothing did, their talk being over.
fn send_drafts(receiver: &Receiver, drafts: Vec<talk_floor::Draft>, let_go: Option<Option<String>>) {
  let receiver = receiver.clone();
  let going = receiver.sends().going();

  tokio::spawn(async move {
    let _going = going;

    for talk_floor::Draft { mut reply, by } in drafts {
      let Some((runner, origin)) = receiver.runner().zip(reply.origin.clone()) else {
        continue;
      };
      let Some(conversations) = runner.lane(&origin.lane) else { continue };

      match &let_go {
        Some(round) => {
          reply.let_go = Some(talk_floor::Kept {
            by,
            at: now_ms(),
            round: round.clone(),
          });
        }
        None => {
          reply.spoken = None;
          reply.ready = None;
        }
      }

      conversations.send_draft(reply).await;
    }
  });
}

/// The talk over for good: its held lines stay written and its drafts go out written, so none sounds late.
pub fn ended(receiver: &Receiver, talk: &Arc<live::Talk>) {
  let drafts = talk.floor.end();

  if !drafts.is_empty() {
    send_drafts(receiver, drafts, None);
  }
}

/// A talk let go by its web, ended once `wait` passes with no reconnect.
pub fn ends_after_wait(receiver: &Receiver, ticket: u64, wait: Duration) {
  let receiver = receiver.clone();

  tokio::spawn(async move {
    tokio::time::sleep(wait).await;

    if let Some(talk) = receiver.live_talks().ended(ticket) {
      ended(&receiver, &talk);
    }
  });
}

/// Every held line of the talk let go to sound, where no decision on them will come.
pub fn keep_lines(receiver: &Receiver, talk: &Arc<live::Talk>) {
  let_go(receiver, talk, talk.floor.release_all(now_ms(), None));
}

/// Nobody has spoken since the part `message`, told with more to come: the talk's session is told to answer it,
/// once, where its lane takes the talk and the part is still the last word.
pub async fn rested(
  receiver: &Receiver,
  talk: &Arc<live::Talk>,
  name: &str,
  message: i64,
) -> Result<bool, Fault> {
  let (room, agent) = (talk.room, talk.supervisor.as_str());
  let lanes = receiver.talk_lanes();
  let _routing = lanes.routing().await;
  let conversations = receiver
    .runner()
    .and_then(|runner| runner.lane(&Lane::live(agent, room).key()))
    .filter(|_| lanes.answers(room) && lanes.beside(room, agent).is_some());

  // With no session of the talk's own to tell, the held lines wait no longer.
  let Some(conversations) = conversations else {
    if talk.floor.rested(message) {
      keep_lines(receiver, talk);
    }

    return Ok(false);
  };

  let held: Vec<i64> = talk.floor.held().iter().filter_map(|line| line.message).collect();
  let wakes = live::rest(receiver.db(), room, name, message, &held).await?;

  // Before the session is told, so the round that reads it finds the part rested.
  talk.floor.rested(message);

  if !wakes {
    conversations.release_held(room);

    return Ok(false);
  }

  let head = fill_marks(&policy().rested, &[("message", &message.to_string())]);
  let told = format!("{head}\n{}", live::asked_of(Some(talk)));

  talk.floor.after_quiet(message, true);
  receiver.news().think_rounds(room, talk.floor.thinks());
  conversations.instruct_now(room, told).await;
  talk.floor.handed();

  Ok(true)
}

/// A stretch of a talk begun again after its end was written down, open once more from where it ended.
pub async fn reopened(receiver: &Receiver, room: i64) {
  let written = async {
    let Some(mut kept) = kept(receiver, room).await? else { return Ok(()) };

    if !kept.open {
      kept.open = true;
      kept.first = kept.seen;
      receiver.talk_lanes().began_at(room, kept.first);
      keep(receiver, room, &kept).await?;
      talk_report::begin(receiver, room, kept.first).await?;
    }

    Ok::<_, Fault>(())
  };

  if let Err(why) = written.await {
    eprintln!("chat {room}: the talk was not written down: {}", why.detail);
  }

  // Rows that waited out the drop for the talk's lane go now.
  if let Some(pass) = receiver.pass() {
    pass.kick();
  }
}

// A reconnect may name the talk anew, which the record of it follows.
async fn named_again(
  receiver: &Receiver,
  room: i64,
  since: i64,
  setup: Setup,
  speaker: i64,
) -> Result<(), Fault> {
  let Some(mut kept) = kept(receiver, room).await? else { return Ok(()) };

  kept.exchange = setup.exchange;
  kept.since = Some(since);
  kept.speaker = Some(speaker);

  keep(receiver, room, &kept).await
}

async fn opening_kept(
  receiver: &Receiver,
  room: i64,
  agent: &str,
  setup: Setup,
  since: i64,
  speaker: i64,
) -> Result<(), Fault> {
  let before = kept(receiver, room).await?.unwrap_or_default();
  let same = before.agent == agent;
  let first = last_line(receiver, room).await?;

  receiver.talk_lanes().began_at(room, first);
  talk_report::begin(receiver, room, first).await?;
  keep(
    receiver,
    room,
    &Kept {
      agent: agent.to_owned(),
      exchange: setup.exchange,
      open: true,
      first,
      seen: before.seen.filter(|_| same),
      ended_at: before.ended_at.filter(|_| same),
      since: Some(since),
      speaker: Some(speaker),
    },
  )
  .await
}

/// The room's talk let go by its web: it ends once `wait` passes with no reconnect.
pub fn closed(receiver: &Receiver, room: i64, wait: Duration) {
  let Some((talk, close)) = receiver.talk_lanes().closing(room) else { return };
  let receiver = receiver.clone();

  tokio::spawn(async move {
    tokio::time::sleep(wait).await;

    let lanes = receiver.talk_lanes().clone();
    let still = |apart: &Apart| apart.talk == talk && apart.closes == close && apart.closing;
    let Some((agent, ending)) = lanes.hand_back(room, still) else { return };

    wind_down(&receiver, room, &agent, ending).await;
    lanes.gone(room, talk);
  });
}

// The room's talk ended with no grace: the supervisor no longer answers talks apart, or the talk was let go to make
// room.
async fn closed_now(receiver: &Receiver, room: i64) {
  let lanes = receiver.talk_lanes().clone();
  let Some((talk, _)) = lanes.closing(room) else { return };
  let Some((agent, ending)) = lanes.hand_back(room, |apart| apart.talk == talk) else {
    return;
  };

  wind_down(receiver, room, &agent, ending).await;
  lanes.gone(room, talk);
}

/// The room's talk ended at once, on its own task.
pub fn dropped(receiver: &Receiver, room: i64) {
  let receiver = receiver.clone();

  tokio::spawn(async move { closed_now(&receiver, room).await });
}

/// The idle clock set on a talk that has taken `taken` words: the room goes back to the working lane where none
/// came meanwhile.
pub fn idle_clock(receiver: Receiver, room: i64, talk: u64, taken: u64) {
  let (_, idle) = receiver.talk_pace();

  tokio::spawn(async move {
    tokio::time::sleep(idle).await;

    let still = |apart: &Apart| {
      apart.talk == talk && apart.taken == taken && !(apart.resting || apart.closing || apart.fallen)
    };

    if let Some((agent, ending)) = receiver.talk_lanes().hand_back(room, still) {
      wind_down(&receiver, room, &agent, ending).await;
    }
  });
}

fn spawn_wind_down(receiver: Receiver, room: i64, agent: String, ending: Ending) {
  tokio::spawn(async move { wind_down(&receiver, room, &agent, ending).await });
}

// The end of a talk in its one order: the round working is waited on, the words it did not read go to the working
// lane, and the working session is told what was said. The talk's session is left to rest, which asks nothing of
// the agency.
async fn wind_down(receiver: &Receiver, room: i64, agent: &str, ending: Ending) {
  let Some(runner) = receiver.runner() else { return };
  let Some(talking) = runner.lane(&Lane::live(agent, room).key()) else { return };
  let waits_until = now_ms() + policy().round_wait_ms as i64;

  while talking.in_round(room) && now_ms() < waits_until {
    tokio::time::sleep(Duration::from_millis(20)).await;
  }

  let lanes = receiver.talk_lanes();

  // The words the talk did not read, which nothing reports as answered there.
  let handed_on;

  {
    let _routing = lanes.routing().await;

    // A word that came while the round was waited on goes on with the talk.
    if !lanes.still_at(room, &ending) {
      return;
    }

    let unread = talking.drain(room).await;

    handed_on = unread.iter().map(|(word, _)| word.message_id).collect::<Vec<_>>();
    runner.hand_to(agent, room, unread).await;

    // What was waiting for the talk's lane is the working lane's from here.
    if let Err(why) = instructions::to_the_room(receiver.db(), agent, room).await {
      eprintln!("chat {room}: the rows waiting on the talk's lane were not handed on: {}", why.detail);
    }
    lanes.summed(room, ending.talk);

    // Where the talk stood, written before its summary is asked, so a talk reopened meanwhile is told from here.
    if lanes.current(room, ending.talk)
      && let Err(why) = stamped(receiver, room).await
    {
      eprintln!("chat {room}: where the talk ended was not written down: {}", why.detail);
    }
  }

  // The working session answered what a fallen talk had left, and what the talk answered before has gathered.
  let tells = ending.setup.exchange && !ending.fallen;

  // News he has not heard is handed on by the summary, however short the talk.
  let sums = ending.parts >= policy().summary_parts || ending.unheard;

  // A talk too short to sum up leaves only what was said of it to report.
  if tells
    && !sums
    && let Err(why) = talk_report::report(receiver, room, agent, Sending::End(&handed_on)).await
  {
    eprintln!("chat {room}: the talk was not reported to {agent}'s working session: {}", why.detail);
  }

  if tells && sums {
    let summary = talking.talk_summary(room, &policy().summary_ask).await;
    let summed = summary.is_some();

    match handed_over(receiver, room, agent, ending.first, summary, &handed_on).await {
      // The talk's floor lives on past an idle rest, so news handed on is not handed on twice.
      Ok(()) => {
        if summed && let Some(talk) = receiver.live_talks().floor_in(room, agent) {
          talk.floor.news_handed_on();
        }
      }
      Err(why) => {
        eprintln!("chat {room}: the talk was not handed to {agent}'s working session: {}", why.detail);
      }
    }
  }

  // What passed on the working lane since is told the session with its next send.
  if lanes.current(room, ending.talk) {
    lanes.untold(room);
  }

  // A word after a rest finds the session started again, as the rest may have cooled it.
  if lanes.current(room, ending.talk) && lanes.still_at(room, &ending) {
    lanes.forget_session(room);
  }

  if lanes.current(room, ending.talk)
    && lanes.still_at(room, &ending)
    && let Err(why) = shut(receiver, room).await
  {
    eprintln!("chat {room}: the talk's end was not written down: {}", why.detail);
  }
}

async fn stamped(receiver: &Receiver, room: i64) -> Result<(), Fault> {
  let Some(mut kept) = kept(receiver, room).await? else { return Ok(()) };

  kept.seen = last_line(receiver, room).await?;
  kept.ended_at = Some(now_ms());

  keep(receiver, room, &kept).await
}

// The talk written down as ended: a restart hands nothing of it over.
async fn shut(receiver: &Receiver, room: i64) -> Result<(), Fault> {
  let Some(mut kept) = kept(receiver, room).await? else { return Ok(()) };

  kept.open = false;

  keep(receiver, room, &kept).await
}

// The working session's one row of a talk: its summary, or the talk's lines where none was written.
async fn handed_over(
  receiver: &Receiver,
  room: i64,
  agent: &str,
  first: Option<i64>,
  summary: Option<String>,
  left_out: &[i64],
) -> Result<(), Fault> {
  // The one row of a talk's end carries what had gathered to be reported.
  talk_report::dropped(receiver, room).await?;

  let mut said = since(receiver, room, first).await?;

  let background = live::background_lines(receiver.db(), room, &said).await?;

  said.retain(|line| !left_out.contains(&line.message_id) && !background.contains(&line.message_id));

  let own = rows::agent_message_ids(receiver.db(), room, &said).await?;
  let speakers = talk_report::speakers_of(&said, &own).collect();
  let text = match summary {
    // The summary's writer was never told of a sound that woke nobody.
    Some(summary) => {
      let mut text = fill_marks(&policy().summary_row, &[("summary", &summary)]);
      let unheard: Vec<String> = live::held_sounds(receiver.db(), room, None)
        .await?
        .into_iter()
        .filter(|sound| said.iter().any(|line| line.message_id == sound.message_id))
        .map(|sound| {
          fill_marks(
            &policy().summary_sound,
            &[("names", &sound.names.join(", ")), ("id", &sound.message_id.to_string())],
          )
        })
        .collect();

      if !unheard.is_empty() {
        text.push('\n');
        text.push_str(&fill_marks(&policy().summary_sounds, &[("sounds", &unheard.join("; "))]));
      }

      text
    }
    None => {
      let lines = Reading { receiver }.lines(&said).await?;

      fill_marks(&policy().lines_row, &[("lines", &lines.join("\n"))])
    }
  };
  let queued = Queued {
    publisher: Some(&policy().tag),
    ..Queued::default()
  };

  let row = queue(receiver.db(), agent, room, &text, &queued).await?;

  instructions::spoken_by(receiver.db(), row, &speakers).await?;

  if let Some(pass) = receiver.pass() {
    pass.kick();
  }

  Ok(())
}

/// The note the talk's session of the room is owed with the send its start answered `resumed` for. `unhanded` names
/// the words yet to be handed to it as words, which the note's lines leave out.
pub async fn note(
  receiver: &Receiver,
  room: i64,
  resumed: bool,
  unhanded: &(dyn Fn() -> Vec<i64> + Sync),
) -> Result<Option<String>, Fault> {
  let talk = told_of_the_talk(receiver, room, resumed, unhanded).await?;
  let Some((agent, setup)) = receiver.talk_lanes().standing_in(room) else {
    return Ok(talk);
  };

  // Told with the note whatever it says, and otherwise only where it changed. A state not read costs the talk
  // nothing but its `[work]` lines.
  let work = match talk_work::lines(receiver, room, &agent, setup.exchange).await {
    Ok(Some(work)) => work,
    Ok(None) => return Ok(talk),
    Err(why) => {
      eprintln!("chat {room}: where {agent}'s working session stands was not read: {}", why.detail);
      return Ok(talk);
    }
  };
  let changed = receiver.talk_lanes().worked(room, &work);

  Ok(match talk {
    Some(talk) => Some(format!("{talk}\n{work}")),
    None => changed.then_some(work),
  })
}

async fn told_of_the_talk(
  receiver: &Receiver,
  room: i64,
  resumed: bool,
  unhanded: &(dyn Fn() -> Vec<i64> + Sync),
) -> Result<Option<String>, Fault> {
  let Some((owed, setup)) = receiver.talk_lanes().owed(room, resumed) else {
    return Ok(None);
  };
  let said = policy();
  let before = kept(receiver, room).await?.unwrap_or_default();
  // A session kept with no record of where it last was is told everything.
  let since = before.seen.filter(|_| owed == Owed::Since);
  let chat = room.to_string();
  let opens = if since.is_some() { &said.again } else { &said.own_session };
  let mut lines = vec![fill_marks(opens, &[("room", &chat)])];

  if let Some(speaker) = receiver.talk_lanes().speaker(room) {
    lines.push(fill_marks(&said.opened_by, &[("chat", &chat), ("user", &speaker.to_string())]));
  }

  lines.push(if setup.exchange { said.exchange_on.clone() } else { said.exchange_off.clone() });

  // A part is kept and handed to the room under this lock, so none is read here and missed among those waiting.
  let talk = receiver
    .talk_lanes()
    .standing_in(room)
    .and_then(|(agent, _)| receiver.live_talks().talk_in(room, &agent));
  let ordered = match &talk {
    Some(talk) => Some(talk.order.lock().await),
    None => None,
  };
  let mut said_before = match since {
    Some(seen) => self::since(receiver, room, Some(seen)).await?,
    None => rows::recent_messages(receiver.db(), room, said.recent_lines, "").await?,
  };
  let unhanded = unhanded();

  drop(ordered);
  said_before.retain(|message| !unhanded.contains(&message.message_id));

  let room_lines = Reading { receiver }.lines(&said_before).await?;

  if !room_lines.is_empty() {
    lines.push(if since.is_some() { said.since_head.clone() } else { said.lines_head.clone() });
    lines.extend(room_lines);
  }

  // The note as it stands: nothing waits on the working session to write a fresher one.
  if setup.exchange
    && let Some((note, written_at)) =
      super::situation::read_at(receiver.db(), room, &receiver.deployment().words).await?
    && since.is_none_or(|_| before.ended_at.is_none_or(|ended| written_at > ended))
  {
    lines.push(said.note_head.clone());
    lines.push(note);
  }

  Ok(Some(lines.join("\n")))
}

/// The talks a stopped process left open, each awaiting its reconnect as long as one whose connection was lost.
/// One whose record cannot be taken back is told to its working session by its lines and closed.
pub async fn recover(receiver: &Receiver) -> Result<(), Fault> {
  for (name, value) in settings::named(receiver.db(), KEPT).await? {
    let Ok(room) = name.parse::<i64>() else { continue };
    let Ok(left) = serde_json::from_str::<Kept>(&value) else { continue };

    if !left.open {
      continue;
    }

    let after = since(receiver, room, left.first).await?;
    let own = rows::agent_message_ids(receiver.db(), room, &after).await?;
    let sounds = live::sound_lines(receiver.db(), room, &after).await?;
    let said = after
      .iter()
      .filter(|message| !own.contains(&message.message_id) && !sounds.contains(&message.message_id))
      .count();

    if let (Some(since), Some(speaker)) = (left.since, left.speaker) {
      let setup = Setup {
        exchange: left.exchange,
      };
      let parts = u32::try_from(said).unwrap_or(u32::MAX);

      receiver.talk_lanes().restore(room, &left, since, speaker, setup, parts);
      closed(receiver, room, receiver.talk_away());
      continue;
    }

    instructions::to_the_room(receiver.db(), &left.agent, room).await?;

    if left.exchange && said >= policy().summary_parts as usize {
      handed_over(receiver, room, &left.agent, left.first, None, &[]).await?;
    } else if left.exchange {
      talk_report::report(receiver, room, &left.agent, Sending::End(&[])).await?;
    }

    stamped(receiver, room).await?;
    shut(receiver, room).await?;
  }

  Ok(())
}
