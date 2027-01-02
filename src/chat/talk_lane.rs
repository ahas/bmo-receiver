//! A live talk answered apart (docs/messages.md, 「The live talk」): which lane takes a room's words while its
//! talk stands, what the talk's session is told as it opens, and how the talk ends. A talk is answered apart where
//! its supervisor's settings say so; where they say nothing that can be read, the working lane answers it as before.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use receiver_policy::chat_round::{CHAT_ROUND, LiveLane};
use receiver_policy::fill_marks;
use receiver_ports::agency::{Agent, Session};
use receiver_ports::http::PortFailure;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::attach::answered_within;
use super::conversation::Conversations;
use super::first_words;
use super::instructions::{self, Queued, TalkTakes, queue};
use super::lane::Lane;
use super::live;
use super::reply::OutgoingReply;
use super::shape::{Reading, counted};
use super::spoken;
use super::talk_floor;
use super::talk_report::{self, Sending};
use super::talk_review::{self, Kind, Trace};
use super::talk_work;
use super::unsure;
use crate::form::{outgoing, strip_prompt_scaffolding};
use crate::group_talk;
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
async fn supervisor_read(receiver: &Receiver, agent: &str) -> Result<Option<Agent>, PortFailure> {
  let agency = receiver.units().agency.clone();

  answered_within(receiver.answer_within(), "the supervisor's settings", agency.supervisor(agent)).await
}

// One supervisor's talk in a room, answered apart.
#[derive(Clone, Debug)]
struct Apart {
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
  // Whether it is a supervisor's seat in a talk of several, which neither rests nor closes on its own.
  grouped: bool,
  // Whether the session answering may hold news he has not heard.
  unheard: bool,
  // Whether the session in use has been told of this talk.
  told: bool,
  // How often a round of its lane failed since one last succeeded.
  failures: u32,
  // Whether a round of its lane failed and none has answered the talk since.
  unable: bool,
  // Whether words of the room came that no round has answered, while the talk could not.
  missed: bool,
  // The failure its next try waits on, during which its lane opens no round.
  retrying: Option<u32>,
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
  // The first words asked for in it.
  first_words: first_words::Asks,
  // The code of the language its session last said it speaks.
  language: Option<String>,
}

/// What follows a failed round of a talk's lane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
  /// The lane opens the talk's session again, after the wait between tries where `wait`.
  Retry { talk: u64, failures: u32, wait: bool },
  /// The working lane takes the talk.
  Working,
}

// Whether a try the talk waits on may be made.
enum Due {
  Now,
  // The talk was let go and may still come back.
  Later,
  Never,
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
  /// A part not made out, which is no word the talk missed.
  Unmade,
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
  lanes: HashMap<(i64, String), Apart>,
  talks: u64,
}

impl Held {
  fn of(&self, room: i64, agent: &str) -> Option<&Apart> {
    self.lanes.get(&(room, agent.to_owned()))
  }

  fn of_mut(&mut self, room: i64, agent: &str) -> Option<&mut Apart> {
    self.lanes.get_mut(&(room, agent.to_owned()))
  }
}

/// Every talk answered apart, one to a room and supervisor, cloned freely.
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
    match self.held().of(room, agent).filter(|apart| !apart.fallen) {
      Some(apart) if apart.closing && !apart.resting => TalkTakes::Later,
      Some(apart) if !apart.resting => TalkTakes::Now,
      _ => TalkTakes::Never,
    }
  }

  /// The settings of the talk `agent` answers apart in the room, while its lane takes what is handed to it.
  pub fn beside(&self, room: i64, agent: &str) -> Option<Setup> {
    let setup = self.standing_in(room, agent)?;

    (self.takes_rows(room, agent) != TalkTakes::Never).then_some(setup)
  }

  // Whether the `[work]` lines differ from the last the talk's session was told, which they become.
  fn worked(&self, room: i64, agent: &str, lines: &str) -> bool {
    let mut held = self.held();
    let Some(apart) = held.of_mut(room, agent) else { return false };
    let changed = apart.work != lines;

    apart.work = lines.to_owned();

    changed
  }

  /// The rooms where a talk of `agent`'s is answered apart.
  pub fn rooms_of(&self, agent: &str) -> Vec<i64> {
    let held = self.held();
    let theirs = held.lanes.iter().filter(|((_, of), apart)| of == agent && !apart.fallen);

    theirs.map(|((room, _), _)| *room).collect()
  }

  /// The settings of `agent`'s talk in the room, where it is on its own lane or ending from it.
  pub fn standing_in(&self, room: i64, agent: &str) -> Option<Setup> {
    self.held().of(room, agent).filter(|apart| !apart.fallen).map(|apart| apart.setup)
  }

  // The supervisors whose talk stands in the room, however far along.
  fn agents_in(&self, room: i64) -> Vec<String> {
    let held = self.held();

    held
      .lanes
      .keys()
      .filter(|(of, _)| *of == room)
      .map(|(_, agent)| agent.clone())
      .collect()
  }

  /// Whether a talk answered apart stands in the room.
  pub fn stands(&self, room: i64) -> bool {
    self.held().lanes.keys().any(|(of, _)| *of == room)
  }

  /// Whether a talk that is no seat in a talk of several stands in the room.
  pub fn stands_alone(&self, room: i64) -> bool {
    self.held().lanes.iter().any(|((of, _), apart)| *of == room && !apart.grouped)
  }

  /// The rooms whose talk was let go and may still come back.
  pub fn awaited_rooms(&self) -> Vec<i64> {
    let held = self.held();

    let rooms: BTreeSet<i64> = held
      .lanes
      .iter()
      .filter(|(_, apart)| apart.awaited)
      .map(|((room, _), _)| *room)
      .collect();

    rooms.into_iter().collect()
  }

  /// Whether the room's talk was let go by its web and is not yet given up.
  pub fn awaited(&self, room: i64) -> bool {
    self.held().lanes.iter().any(|((of, _), apart)| *of == room && apart.awaited)
  }

  /// Whether `agent`'s talk in the room is on its own lane now: not let go, not resting and not left to the
  /// working lane.
  pub fn answers(&self, room: i64, agent: &str) -> bool {
    self
      .held()
      .of(room, agent)
      .is_some_and(|apart| !(apart.closing || apart.resting || apart.fallen))
  }

  // Whether the room's talk is still the one numbered `talk`, or gone.
  fn current(&self, room: i64, agent: &str, talk: u64) -> bool {
    self.held().of(room, agent).is_none_or(|apart| apart.talk == talk)
  }

  fn began_at(&self, room: i64, agent: &str, first: Option<i64>) {
    if let Some(apart) = self.held().of_mut(room, agent) {
      apart.first = first;
    }
  }

  /// The room's talk session no longer counted as told of the talk, so its next send says what passed since.
  pub fn untold(&self, room: i64, agent: &str) {
    if let Some(apart) = self.held().of_mut(room, agent) {
      apart.told = false;
    }
  }

  // `agent`'s talk in the room set to be answered apart. A talk left to the working lane stays there across its
  // web's reconnects, which name it by the same moment.
  fn stand(&self, room: i64, agent: &str, since: i64, setup: Setup, speaker: i64) -> Stood {
    let mut held = self.held();

    if let Some(apart) = held.of_mut(room, agent)
      && (!apart.fallen || apart.since == since)
    {
      apart.closing = false;
      apart.awaited = false;
      apart.resting = false;
      apart.since = since;
      apart.setup = setup;
      apart.speaker = speaker;

      return Stood::Again(apart.talk, apart.taken);
    }

    held.talks += 1;

    let talk = held.talks;

    held.lanes.insert(
      (room, agent.to_owned()),
      Apart {
        setup,
        talk,
        taken: 0,
        since,
        closes: 0,
        first: None,
        parts: 0,
        grouped: false,
        unheard: false,
        told: false,
        failures: 0,
        unable: false,
        missed: false,
        retrying: None,
        closing: false,
        awaited: false,
        resting: false,
        fallen: false,
        work: String::new(),
        speaker,
        session: None,
        work_items: None,
        first_words: Default::default(),
        language: None,
      },
    );

    Stood::New(talk)
  }

  // The other supervisors' talks in the room taken out, each with what its end needs.
  fn replace_others(&self, room: i64, agent: &str) -> Vec<(String, Ending)> {
    let mut held = self.held();
    let others = held.lanes.extract_if(|(of, one), _| *of == room && one != agent);

    others.map(|((_, agent), apart)| (agent, Ending::of(&apart))).collect()
  }

  // A talk a stopped process left open, its session taken as told of it.
  fn restore(&self, room: i64, left: &Kept, since: i64, speaker: i64, setup: Setup, parts: u32) {
    self.stand(room, &left.agent, since, setup, speaker);

    if let Some(apart) = self.held().of_mut(room, &left.agent) {
      apart.first = left.first;
      apart.parts = parts;
      apart.told = true;
      apart.grouped = left.grouped;
      apart.language = left.language.clone();
    }
  }

  fn group(&self, room: i64, agent: &str) {
    if let Some(apart) = self.held().of_mut(room, agent) {
      apart.grouped = true;
    }
  }

  /// Whether `agent`'s talk in the room is a seat in a talk of several.
  pub fn grouped(&self, room: i64, agent: &str) -> bool {
    self.held().of(room, agent).is_some_and(|apart| apart.grouped)
  }

  /// Whether the talk's lane takes a word of the room's for `agent`; the word counted where it does.
  pub fn takes(&self, room: i64, agent: &str, word: Word) -> Option<Taken> {
    let mut held = self.held();
    let apart = held.of_mut(room, agent)?;
    let written = apart.setup.exchange && !apart.resting;

    let of_the_talk = word != Word::Written;

    if apart.fallen || apart.closing || !(of_the_talk || written) {
      return None;
    }

    let woke = of_the_talk && apart.resting;

    apart.taken += 1;
    apart.missed |= apart.unable && matches!(word, Word::Said | Word::Written);

    if of_the_talk {
      apart.resting = false;
    }

    if matches!(word, Word::Said | Word::Unmade) {
      apart.parts += 1;
    }

    Some(Taken {
      talk: apart.talk,
      count: apart.taken,
      woke,
    })
  }

  /// The note `agent`'s talk in the room owes the session its start answered `resumed` for, none where it has
  /// been told.
  pub fn owed(&self, room: i64, agent: &str, resumed: bool) -> Option<(Owed, Setup)> {
    let held = self.held();
    let apart = held.of(room, agent)?;
    let owed = match (resumed, apart.told) {
      (false, _) => Owed::Full,
      (true, false) => Owed::Since,
      (true, true) => return None,
    };

    Some((owed, apart.setup))
  }

  /// The session `agent`'s talk in the room keeps from its start.
  pub fn session(&self, room: i64, agent: &str) -> Option<Session> {
    self.held().of(room, agent)?.session.clone()
  }

  /// What `agent`'s talk in the room keeps of the first words asked for in it.
  pub(super) fn first_words(&self, room: i64, agent: &str) -> Option<first_words::Asks> {
    self.held().of(room, agent).map(|apart| apart.first_words.clone())
  }

  /// The code of the language the session of `agent`'s talk in the room last said it speaks.
  pub(super) fn language(&self, room: i64, agent: &str) -> Option<String> {
    self.held().of(room, agent)?.language.clone()
  }

  // Whether the talk now speaks another language than it held.
  fn speaks(&self, room: i64, agent: &str, code: &str) -> bool {
    let mut held = self.held();
    let Some(apart) = held.of_mut(room, agent) else { return false };
    let changed = apart.language.as_deref() != Some(code);

    if changed {
      apart.language = Some(code.to_owned());
    }

    changed
  }

  /// The session a start answered, kept for `agent`'s talk in the room.
  pub fn keep_session(&self, room: i64, agent: &str, session: &Session) {
    if let Some(apart) = self.held().of_mut(room, agent) {
      apart.session = Some(session.clone());
    }
  }

  /// A send went into the talk's kept session, so it goes on from here.
  pub fn entered(&self, room: i64, agent: &str) {
    if let Some(session) = self.held().of_mut(room, agent).and_then(|apart| apart.session.as_mut()) {
      session.resumed = true;
    }
  }

  /// The room's talk session to be started again before its next send.
  pub fn forget_session(&self, room: i64, agent: &str) {
    if let Some(apart) = self.held().of_mut(room, agent) {
      apart.session = None;
    }
  }

  /// Every talk session in the room to be started again before its next send.
  pub fn forget_sessions(&self, room: i64) {
    for (_, apart) in self.held().lanes.iter_mut().filter(|((of, _), _)| *of == room) {
      apart.session = None;
    }
  }

  /// The sender number of who speaks in the room's talk.
  fn speaker(&self, room: i64, agent: &str) -> Option<i64> {
    self.held().of(room, agent).map(|apart| apart.speaker)
  }

  pub(super) fn work_items(&self, room: i64, agent: &str) -> Option<Option<String>> {
    self.held().of(room, agent)?.work_items.clone()
  }

  pub(super) fn keep_work_items(&self, room: i64, agent: &str, items: &Option<String>) {
    if let Some(apart) = self.held().of_mut(room, agent) {
      apart.work_items = Some(items.clone());
    }
  }

  /// The room's talk session told of the talk.
  pub fn told(&self, room: i64, agent: &str) {
    if let Some(apart) = self.held().of_mut(room, agent) {
      apart.told = true;
    }
  }

  /// A round of the talk's lane failed, holding words of the room where `words`: a seat in a talk of several keeps
  /// trying, a talk of one is the working lane's after two failures in a row. None where `agent` has no talk apart
  /// in the room.
  pub fn failed(&self, room: i64, agent: &str, words: bool) -> Option<Next> {
    let mut held = self.held();
    let apart = held.of_mut(room, agent)?;

    apart.failures += 1;
    apart.told = false;
    apart.session = None;
    apart.unable = true;
    apart.missed |= words;
    apart.fallen = !apart.grouped && apart.failures > 1;

    // A round failing under its talk's wind-down is tried no more, its words the working lane's.
    let given_up = apart.fallen || (apart.closing && apart.resting);

    apart.retrying = (!given_up).then_some(apart.failures);

    Some(match given_up {
      true => Next::Working,
      false => Next::Retry {
        talk: apart.talk,
        failures: apart.failures,
        wait: apart.failures > 1,
      },
    })
  }

  /// A round answered the talk, holding words of the room where `words`.
  pub fn answered(&self, room: i64, agent: &str, words: bool) {
    if let Some(apart) = self.held().of_mut(room, agent) {
      apart.failures = 0;
      apart.unable = false;
      apart.retrying = None;
      apart.missed &= !words;
    }
  }

  /// Whether `agent`'s talk in the room waits to be tried again.
  pub fn retrying(&self, room: i64, agent: &str) -> bool {
    self.held().of(room, agent).is_some_and(|apart| apart.retrying.is_some())
  }

  /// Whether words came for `agent`'s talk in the room while it could not answer, and none have been answered.
  pub fn missed(&self, room: i64, agent: &str) -> bool {
    self.held().of(room, agent).is_some_and(|apart| apart.missed)
  }

  // Whether what is pushed while `agent`'s talk session opens is read with its first send: a seat's in a talk of
  // several, and any that follows a failure. A talk of one goes as it did while nothing has failed.
  pub(super) fn gathers(&self, room: i64, agent: &str) -> bool {
    self.held().of(room, agent).is_some_and(|apart| apart.grouped || apart.unable)
  }

  /// Whether what `agent` was called for in the room's talk may still be unanswered: its session is not yet told
  /// of the talk, or words came while it could not answer.
  pub fn owes_answer(&self, room: i64, agent: &str) -> bool {
    self.held().of(room, agent).is_some_and(|apart| apart.missed || !apart.told)
  }

  /// Whether `agent`'s talk in the room cannot answer now: a round of it failed and none has succeeded since.
  pub fn unable(&self, room: i64, agent: &str) -> bool {
    self.held().of(room, agent).is_some_and(|apart| apart.unable && !apart.closing)
  }

  // The supervisors whose talk in the room cannot answer now.
  fn unable_in(&self, room: i64) -> Vec<String> {
    let held = self.held();
    let theirs = held
      .lanes
      .iter()
      .filter(|((of, _), apart)| *of == room && apart.unable && !apart.closing);

    theirs.map(|((_, agent), _)| agent.clone()).collect()
  }

  // The try after the failure numbered `failures` taken up, where it is still the one waited on.
  fn due(&self, room: i64, agent: &str, talk: u64, failures: u32) -> Due {
    let mut held = self.held();
    let waited = |apart: &&mut Apart| apart.talk == talk && apart.retrying == Some(failures);
    let Some(apart) = held.of_mut(room, agent).filter(waited) else { return Due::Never };

    // Its talk is over, so no session is opened under its wind-down.
    if apart.closing && apart.resting {
      apart.retrying = None;
      return Due::Never;
    }

    // A talk of one is tried at once though its web let it go, as its reconnect finds the lane either way.
    if apart.closing && apart.grouped {
      return Due::Later;
    }

    apart.retrying = None;

    Due::Now
  }

  // The talk let go by its web, waiting for it: its number, and which letting go of it this is.
  fn closing(&self, room: i64, agent: &str) -> Option<(u64, u64)> {
    let mut held = self.held();
    let apart = held.of_mut(room, agent)?;

    apart.closing = true;
    apart.awaited = true;
    apart.closes += 1;

    Some((apart.talk, apart.closes))
  }

  // The room handed back to the working lane where `still` holds of the talk, with what its end needs.
  fn hand_back(&self, room: i64, agent: &str, still: impl Fn(&Apart) -> bool) -> Option<Ending> {
    let mut held = self.held();
    let apart = held.of_mut(room, agent).filter(|apart| still(apart))?;

    apart.resting = true;
    apart.awaited = false;

    Some(Ending::of(apart))
  }

  fn still_at(&self, room: i64, agent: &str, ending: &Ending) -> bool {
    self.held().of(room, agent).is_none_or(|apart| {
      apart.talk != ending.talk || (apart.taken == ending.taken && (apart.closing || apart.resting))
    })
  }

  /// Whether the session answering `agent`'s talk in the room may hold news he has not heard.
  pub fn unheard(&self, room: i64, agent: &str, unheard: bool) {
    if let Some(apart) = self.held().of_mut(room, agent) {
      apart.unheard = unheard;
    }
  }

  // The talk taken up by its end, so a second end of it hands nothing over again.
  fn summed(&self, room: i64, agent: &str, talk: u64) {
    if let Some(apart) = self.held().of_mut(room, agent).filter(|apart| apart.talk == talk) {
      apart.parts = 0;
      apart.unheard = false;
    }
  }

  fn gone(&self, room: i64, agent: &str, talk: u64) {
    let mut held = self.held();

    if held.of(room, agent).is_some_and(|apart| apart.talk == talk && apart.closing) {
      held.lanes.remove(&(room, agent.to_owned()));
    }
  }

  /// Everything kept of a room's talk forgotten.
  pub fn forget(&self, room: i64) {
    self.held().lanes.retain(|(of, _), _| *of != room);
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
  unable: bool,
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
      unable: apart.unable,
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
  #[serde(default)]
  grouped: bool,
  #[serde(default)]
  language: Option<String>,
}

fn key(room: i64, agent: &str) -> String {
  format!("{KEPT}{room}:{agent}")
}

async fn kept(receiver: &Receiver, room: i64, agent: &str) -> Result<Option<Kept>, Fault> {
  let value = settings::get(receiver.db(), &key(room, agent)).await?;

  Ok(value.and_then(|value| serde_json::from_str(&value).ok()))
}

async fn keep(receiver: &Receiver, room: i64, kept: &Kept) -> Result<(), Fault> {
  let name = key(room, &kept.agent);
  let value = serde_json::to_string(kept).map_err(|why| Fault::new(why.to_string()))?;

  settings::set(receiver.db(), &name, &value).await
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
  rooms.extend(receiver.group_talks().rooms());

  rooms.len()
}

/// What the screens are told of the room's supervisors that cannot answer now.
pub fn told_unable(receiver: &Receiver, room: i64) {
  receiver.news().unable(room, &receiver.talk_lanes().unable_in(room));
}

// The talk's session asked to rest, where no talk of `agent`'s stands in the room again.
async fn rest(receiver: &Receiver, room: i64, agent: &str) {
  if receiver.talk_lanes().held().of(room, agent).is_some() {
    return;
  }

  let session = Lane::live(agent, room).key();

  if let Err(why) = receiver.units().agency.rest_session(&session).await {
    eprintln!("chat {room}: {agent}'s talk session was not put to rest: {why}");
  }
}

/// A talk opened in the room with `agent`, named by its web as begun at `since`: answered apart where its settings say so, its session made ready at once
/// by a round that says nothing.
pub async fn opened(receiver: &Receiver, room: i64, agent: &str, since: i64, speaker: i64) {
  let lanes = receiver.talk_lanes();
  let Some(setup) = Setup::of(receiver, agent).await else {
    closed_now(receiver, room).await;
    return;
  };

  // A talk of one person is one supervisor's: whoever else stood in the room is let go.
  for (before, ending) in lanes.replace_others(room, agent) {
    if let Err(why) = shut(receiver, room, &before).await {
      eprintln!("chat {room}: the replaced talk's end was not written down: {}", why.detail);
    }

    spawn_wind_down(receiver.clone(), room, before, ending);
  }

  let stood = lanes.stand(room, agent, since, setup, speaker);

  told_unable(receiver, room);

  let talk = match stood {
    Stood::New(talk) => talk,
    Stood::Again(talk, taken) => {
      reopened(receiver, room, agent).await;

      if let Err(why) = named_again(receiver, room, agent, since, setup, speaker).await {
        eprintln!("chat {room}: the talk was not written down: {}", why.detail);
      }

      idle_clock(receiver.clone(), room, agent, talk, taken);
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

  idle_clock(receiver.clone(), room, agent, talk, 0);
}

/// The talk's session opened again after a failed round, unless the talk has ended or changed meanwhile: at once,
/// or after the wait between tries and again while its web may still come back.
pub async fn retry(receiver: &Receiver, room: i64, agent: &str, talk: u64, failures: u32, wait: bool) {
  if !wait && !matches!(try_again(receiver, room, agent, talk, failures).await, Due::Later) {
    return;
  }

  let (receiver, agent) = (receiver.clone(), agent.to_owned());

  tokio::spawn(async move {
    loop {
      tokio::time::sleep(receiver.talk_retry_wait()).await;

      if !matches!(try_again(&receiver, room, &agent, talk, failures).await, Due::Later) {
        break;
      }
    }
  });
}

async fn try_again(receiver: &Receiver, room: i64, agent: &str, talk: u64, failures: u32) -> Due {
  let due = receiver.talk_lanes().due(room, agent, talk, failures);
  let conversations = receiver.runner().and_then(|runner| runner.lane(&Lane::live(agent, room).key()));

  if let (Due::Now, Some(conversations)) = (&due, conversations) {
    conversations.instruct(room, policy().opening.clone(), None, None, Vec::new()).await;
  }

  due
}

/// `agent` seated in the room's talk of several numbered `since`: answered apart whatever its settings say of a
/// talk of one, its session made ready at once by a round that says nothing.
pub async fn seated(receiver: &Receiver, room: i64, agent: &str, since: i64, speaker: i64) {
  let exchange = match supervisor_read(receiver, agent).await {
    Ok(found) => {
      found.is_none_or(|found| found.row.get("liveExchange").and_then(Value::as_bool) != Some(false))
    }
    Err(why) => {
      eprintln!("the live talk settings of {agent} could not be read: {why}");
      false
    }
  };
  let setup = Setup { exchange };
  let lanes = receiver.talk_lanes();
  let stood = lanes.stand(room, agent, since, setup, speaker);

  lanes.group(room, agent);

  let written = async {
    if let Stood::New(_) = stood {
      opening_kept(receiver, room, agent, setup, since, speaker).await?;
    }

    let Some(mut record) = kept(receiver, room, agent).await? else {
      return Ok::<_, Fault>(());
    };

    record.open = true;
    record.grouped = true;
    keep(receiver, room, &record).await
  };

  if let Err(why) = written.await {
    eprintln!("chat {room}: the talk was not written down: {}", why.detail);
  }

  let conversations = receiver.runner().and_then(|runner| runner.lane(&Lane::live(agent, room).key()));

  if let Some(conversations) = conversations {
    conversations.instruct(room, policy().opening.clone(), None, None, Vec::new()).await;
  }
}

/// `agent`'s seat in the room's talk of several given up, its session wound down.
pub fn unseated(receiver: &Receiver, room: i64, agent: &str) {
  closed_one(receiver, room, agent.to_owned(), Duration::ZERO);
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
    aloud: false,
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
/// once, where its lane takes the talk and the part is still the last word. Its first words go out ahead of that,
/// asked with the lanes let go, so words that come meanwhile are taken.
pub async fn rested(
  receiver: &Receiver,
  talk: &Arc<live::Talk>,
  name: &str,
  message: i64,
) -> Result<bool, Fault> {
  let (room, agent) = (talk.room, talk.supervisor.as_str());
  let lanes = receiver.talk_lanes();
  let _routing = lanes.routing().await;

  // With no session of the talk's own to tell, the held lines wait no longer.
  let Some(conversations) = own_lane(receiver, room, agent) else {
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

  talk.floor.after_quiet(message, true);
  receiver.news().think_rounds(room, talk.floor.thinks());

  // What he said last was heard out, so words being heard now are newer. Bare agreement brings nothing to answer
  // in a sentence of its own.
  if talk.floor.bare(message) || !first_words::ask(receiver, talk, message, 0) {
    tell_rested(talk, &conversations, message, None).await;

    return Ok(true);
  }

  let (receiver, talk) = (receiver.clone(), talk.clone());
  let going = receiver.sends().going();

  tokio::spawn(async move {
    let _going = going;
    let (room, agent) = (talk.room, talk.supervisor.as_str());
    let said = first_words::said(&receiver, room, agent, message).await;
    let _routing = receiver.talk_lanes().routing().await;

    // Newer words are answered with what they say, and this part among it.
    if !talk.floor.rested(message) {
      return;
    }

    match own_lane(&receiver, room, agent) {
      Some(conversations) => tell_rested(&talk, &conversations, message, said).await,
      None => {
        keep_lines(&receiver, &talk);
        talk.floor.handed();
      }
    }
  });

  Ok(true)
}

// The lane of the talk's own session, where it takes the talk.
fn own_lane(receiver: &Receiver, room: i64, agent: &str) -> Option<Conversations> {
  let lanes = receiver.talk_lanes();

  receiver
    .runner()
    .and_then(|runner| runner.lane(&Lane::live(agent, room).key()))
    .filter(|_| lanes.answers(room, agent) && lanes.beside(room, agent).is_some())
}

// The talk's session told to answer the part it rested on, `said` the first words already heard of that answer.
async fn tell_rested(talk: &live::Talk, conversations: &Conversations, message: i64, said: Option<String>) {
  let head = fill_marks(&policy().rested, &[("message", &message.to_string())]);
  let told = format!("{head}\n{}", live::line_under(Some(talk), said.as_deref()));

  conversations.instruct_now(talk.room, told).await;
  talk.floor.handed();
}

/// The session of `agent`'s talk in the room said it speaks the language `code`.
pub(super) async fn speaks(receiver: &Receiver, room: i64, agent: &str, code: &str) {
  if !receiver.talk_lanes().speaks(room, agent, code) {
    return;
  }

  let written = async {
    let Some(mut record) = kept(receiver, room, agent).await? else { return Ok(()) };

    record.language = Some(code.to_owned());
    keep(receiver, room, &record).await
  };

  if let Err(why) = written.await {
    eprintln!("chat {room}: the talk was not written down: {}", why.detail);
  }
}

/// A stretch of a talk begun again after its end was written down, open once more from where it ended.
pub async fn reopened(receiver: &Receiver, room: i64, agent: &str) {
  let written = async {
    let Some(mut kept) = kept(receiver, room, agent).await? else { return Ok(()) };

    if !kept.open {
      kept.open = true;
      kept.first = kept.seen;
      receiver.talk_lanes().began_at(room, agent, kept.first);
      keep(receiver, room, &kept).await?;
      talk_report::begin(receiver, room, agent, kept.first).await?;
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
  agent: &str,
  since: i64,
  setup: Setup,
  speaker: i64,
) -> Result<(), Fault> {
  let Some(mut kept) = kept(receiver, room, agent).await? else { return Ok(()) };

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
  let before = kept(receiver, room, agent).await?.unwrap_or_default();
  let first = last_line(receiver, room).await?;

  receiver.talk_lanes().began_at(room, agent, first);
  talk_report::begin(receiver, room, agent, first).await?;
  keep(
    receiver,
    room,
    &Kept {
      agent: agent.to_owned(),
      exchange: setup.exchange,
      open: true,
      first,
      seen: before.seen,
      ended_at: before.ended_at,
      since: Some(since),
      speaker: Some(speaker),
      grouped: false,
      language: None,
    },
  )
  .await
}

/// The room's talk let go by its web: it ends once `wait` passes with no reconnect.
pub fn closed(receiver: &Receiver, room: i64, wait: Duration) {
  for agent in receiver.talk_lanes().agents_in(room) {
    closed_one(receiver, room, agent, wait);
  }
}

// `agent`'s talk in the room let go, ended once `wait` passes with no reconnect.
fn closed_one(receiver: &Receiver, room: i64, agent: String, wait: Duration) {
  let Some((talk, close)) = receiver.talk_lanes().closing(room, &agent) else { return };
  let receiver = receiver.clone();

  told_unable(&receiver, room);

  tokio::spawn(async move {
    tokio::time::sleep(wait).await;

    let lanes = receiver.talk_lanes().clone();
    let still = |apart: &Apart| apart.talk == talk && apart.closes == close && apart.closing;
    let Some(ending) = lanes.hand_back(room, &agent, still) else { return };

    wind_down(&receiver, room, &agent, ending).await;
    lanes.gone(room, &agent, talk);
    rest(&receiver, room, &agent).await;
  });
}

// The room's talk ended with no grace: the supervisor no longer answers talks apart, or the talk was let go to make
// room.
async fn closed_now(receiver: &Receiver, room: i64) {
  let lanes = receiver.talk_lanes().clone();

  for agent in lanes.agents_in(room) {
    let Some((talk, _)) = lanes.closing(room, &agent) else { continue };
    let Some(ending) = lanes.hand_back(room, &agent, |apart| apart.talk == talk) else {
      continue;
    };

    told_unable(receiver, room);
    wind_down(receiver, room, &agent, ending).await;
    lanes.gone(room, &agent, talk);
    rest(receiver, room, &agent).await;
  }
}

/// The room's talk ended at once, on its own task.
pub fn dropped(receiver: &Receiver, room: i64) {
  let receiver = receiver.clone();

  tokio::spawn(async move { closed_now(&receiver, room).await });
}

/// The idle clock set on a talk that has taken `taken` words: the room goes back to the working lane where none
/// came meanwhile.
pub fn idle_clock(receiver: Receiver, room: i64, agent: &str, talk: u64, taken: u64) {
  let (_, idle) = receiver.talk_pace();
  let agent = agent.to_owned();

  tokio::spawn(async move {
    tokio::time::sleep(idle).await;

    let still = |apart: &Apart| {
      let held = apart.resting || apart.closing || apart.fallen || apart.grouped;

      apart.talk == talk && apart.taken == taken && !held
    };

    if let Some(ending) = receiver.talk_lanes().hand_back(room, &agent, still) {
      wind_down(&receiver, room, &agent, ending).await;
    }
  });
}

fn spawn_wind_down(receiver: Receiver, room: i64, agent: String, ending: Ending) {
  tokio::spawn(async move {
    wind_down(&receiver, room, &agent, ending).await;
    rest(&receiver, room, &agent).await;
  });
}

// The end of a talk in its one order: the round working is waited on, the words it did not read go to the working
// lane, and the working session is told what was said. Where the talk is over, not merely idle, its session is
// asked to rest after this.
async fn wind_down(receiver: &Receiver, room: i64, agent: &str, ending: Ending) {
  let Some(runner) = receiver.runner() else { return };
  let Some(talking) = runner.lane(&Lane::live(agent, room).key()) else { return };
  let waits_until = now_ms() + policy().round_wait_ms as i64;

  while talking.in_round(room) && now_ms() < waits_until {
    tokio::time::sleep(Duration::from_millis(20)).await;
  }

  let lanes = receiver.talk_lanes();

  // A session that cannot answer is asked no summary.
  let unable = lanes.held().of(room, agent).map_or(ending.unable, |apart| apart.unable);

  // The words the talk did not read, which nothing reports as answered there.
  let handed_on;

  {
    let _routing = lanes.routing().await;

    // A word that came while the round was waited on goes on with the talk.
    if !lanes.still_at(room, agent, &ending) {
      return;
    }

    let unread = talking.drain(room).await;

    handed_on = unread.iter().map(|(word, _)| word.message_id).collect::<Vec<_>>();
    runner.hand_to(agent, room, unread).await;

    // What was waiting for the talk's lane is the working lane's from here.
    if let Err(why) = instructions::to_the_room(receiver.db(), agent, room).await {
      eprintln!("chat {room}: the rows waiting on the talk's lane were not handed on: {}", why.detail);
    }
    lanes.summed(room, agent, ending.talk);

    // Where the talk stood, written before its summary is asked, so a talk reopened meanwhile is told from here.
    if lanes.current(room, agent, ending.talk)
      && let Err(why) = stamped(receiver, room, agent).await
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
    let summary = match unable {
      true => None,
      false => talking.talk_summary(room, &policy().summary_ask).await,
    };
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
  if lanes.current(room, agent, ending.talk) {
    lanes.untold(room, agent);
  }

  // A word after a rest finds the session started again, as the rest may have cooled it.
  if lanes.current(room, agent, ending.talk) && lanes.still_at(room, agent, &ending) {
    lanes.forget_session(room, agent);
  }

  if lanes.current(room, agent, ending.talk)
    && lanes.still_at(room, agent, &ending)
    && let Err(why) = shut(receiver, room, agent).await
  {
    eprintln!("chat {room}: the talk's end was not written down: {}", why.detail);
  }
}

async fn stamped(receiver: &Receiver, room: i64, agent: &str) -> Result<(), Fault> {
  let Some(mut kept) = kept(receiver, room, agent).await? else { return Ok(()) };

  kept.seen = last_line(receiver, room).await?;
  kept.ended_at = Some(now_ms());

  keep(receiver, room, &kept).await
}

// The talk written down as ended: a restart hands nothing of it over.
async fn shut(receiver: &Receiver, room: i64, agent: &str) -> Result<(), Fault> {
  let Some(mut kept) = kept(receiver, room, agent).await? else { return Ok(()) };

  kept.open = false;

  keep(receiver, room, &kept).await
}

// The sounds no part took up, one by one, or each name's count where they are more than are listed.
fn summed_up(sounds: &[live::Unheard]) -> String {
  let span = sounds.iter().map(|sound| sound.at).min().zip(sounds.iter().map(|sound| sound.at).max());

  if let Some((from, to)) = span.filter(|_| sounds.len() > policy().sounds_listed_most) {
    return counted(live::Unmade { count: 0, from, to }, sounds);
  }

  let each = sounds.iter().map(|sound| {
    fill_marks(
      &policy().summary_sound,
      &[("names", &sound.names.join(", ")), ("id", &sound.message_id.to_string())],
    )
  });

  each.collect::<Vec<_>>().join("; ")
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
  talk_report::dropped(receiver, room, agent).await?;

  let mut said = since(receiver, room, first).await?;

  let background = live::background_lines(receiver.db(), room, &said).await?;

  said.retain(|line| !left_out.contains(&line.message_id) && !background.contains(&line.message_id));

  // A sound a part among them names is told under that part alone.
  let named = live::told_by(receiver.db(), &said).await?;

  said.retain(|line| !named.contains(&line.message_id));

  let own = rows::agent_message_ids(receiver.db(), room, &said).await?;
  let speakers = talk_report::speakers_of(&said, &own).collect();
  let text = match summary {
    // The summary's writer was never told of a sound that woke nobody.
    Some(summary) => {
      let mut text = fill_marks(&policy().summary_row, &[("summary", &summary)]);
      let unheard: Vec<live::Unheard> = live::held_sounds(receiver.db(), room, None)
        .await?
        .into_iter()
        .filter(|sound| said.iter().any(|line| line.message_id == sound.message_id))
        .collect();

      if !unheard.is_empty() {
        text.push('\n');
        text.push_str(&fill_marks(&policy().summary_sounds, &[("sounds", &summed_up(&unheard))]));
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
  agent: &str,
  resumed: bool,
  unhanded: &(dyn Fn() -> Vec<i64> + Sync),
) -> Result<Option<String>, Fault> {
  let talk = if receiver.group_talks().seats(room, agent) {
    told_of_the_group(receiver, room, agent, resumed, unhanded).await?
  } else {
    told_of_the_talk(receiver, room, agent, resumed, unhanded).await?
  };
  let Some(setup) = receiver.talk_lanes().standing_in(room, agent) else {
    return Ok(talk);
  };

  // Told with the note whatever it says, and otherwise only where it changed. A state not read costs the talk
  // nothing but its `[work]` lines.
  let work = match talk_work::lines(receiver, room, agent, setup.exchange).await {
    Ok(Some(work)) => work,
    Ok(None) => return Ok(talk),
    Err(why) => {
      eprintln!("chat {room}: where {agent}'s working session stands was not read: {}", why.detail);
      return Ok(talk);
    }
  };
  let changed = receiver.talk_lanes().worked(room, agent, &work);

  Ok(match talk {
    Some(talk) => Some(format!("{talk}\n{work}")),
    None => changed.then_some(work),
  })
}

// A seat's session is told the talk as it stands once, and with each later send what it was given no turn on.
async fn told_of_the_group(
  receiver: &Receiver,
  room: i64,
  agent: &str,
  resumed: bool,
  unhanded: &(dyn Fn() -> Vec<i64> + Sync),
) -> Result<Option<String>, Fault> {
  let opened = match receiver.talk_lanes().owed(room, agent, resumed) {
    Some(_) => group_talk::opening(receiver, room, agent).await,
    None => Vec::new(),
  };
  let heard = group_talk::unheard(receiver, room, agent, unhanded).await?;
  let lines: Vec<String> = opened.into_iter().chain(heard).collect();

  Ok((!lines.is_empty()).then(|| lines.join("\n")))
}

async fn told_of_the_talk(
  receiver: &Receiver,
  room: i64,
  agent: &str,
  resumed: bool,
  unhanded: &(dyn Fn() -> Vec<i64> + Sync),
) -> Result<Option<String>, Fault> {
  let Some((owed, setup)) = receiver.talk_lanes().owed(room, agent, resumed) else {
    return Ok(None);
  };
  let said = policy();
  let before = kept(receiver, room, agent).await?.unwrap_or_default();
  // A session kept with no record of where it last was is told everything.
  let since = before.seen.filter(|_| owed == Owed::Since);
  let chat = room.to_string();
  let opens = if since.is_some() { &said.again } else { &said.own_session };
  let mut lines = vec![fill_marks(opens, &[("room", &chat)])];

  if let Some(speaker) = receiver.talk_lanes().speaker(room, agent) {
    lines.push(fill_marks(&said.opened_by, &[("chat", &chat), ("user", &speaker.to_string())]));
  }

  lines.push(if setup.exchange { said.exchange_on.clone() } else { said.exchange_off.clone() });

  // A part is kept and handed to the room under this lock, so none is read here and missed among those waiting.
  let talk = receiver.live_talks().talk_in(room, agent);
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

  let quiet = unsure::unwoken_sounds(receiver.db(), room, &said_before).await?;

  said_before
    .retain(|message| !unhanded.contains(&message.message_id) && !quiet.contains(&message.message_id));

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
    let Some(Ok(room)) = name.split_once(':').map(|(room, _)| room.parse::<i64>()) else {
      continue;
    };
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

      if left.grouped && receiver.group_talks().seats(room, &left.agent) {
        continue;
      }

      closed_one(receiver, room, left.agent.clone(), receiver.talk_away());
      continue;
    }

    instructions::to_the_room(receiver.db(), &left.agent, room).await?;

    if left.exchange && said >= policy().summary_parts as usize {
      handed_over(receiver, room, &left.agent, left.first, None, &[]).await?;
    } else if left.exchange {
      talk_report::report(receiver, room, &left.agent, Sending::End(&[])).await?;
    }

    stamped(receiver, room, &left.agent).await?;
    shut(receiver, room, &left.agent).await?;
  }

  Ok(())
}
