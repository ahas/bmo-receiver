//! The turns a person's words give: judged once they are said to the end, and, where nobody is called or talked
//! with, only after nobody has spoken on.

use std::collections::{HashMap, VecDeque};

use receiver_policy::chat_round::{CHAT_ROUND, GroupLane};
use serde_json::Value;

use super::Group;
use super::addressed::{self, Exchange, Forwardness, Line, Seated};
use super::mesh::{self, Kept, LineName};
use super::turns;
use crate::chat::shape::cut_note;
use crate::chat::{live, talk_lane, unsure};
use crate::receiver::wake::{self, agents::Designated};
use crate::receiver::{Inbound, Receiver, Room};
use crate::{all, now_ms};
use receiver_policy::fill_marks;

fn policy() -> &'static GroupLane {
  &CHAT_ROUND.group_lane
}

// A supervisor's turn on words a person said.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Turn {
  Asked,
  Chance,
}

// Who a person last talked with: the seat of the person, the supervisor, the line it was given and when.
#[derive(Clone)]
struct Talked {
  seat: u32,
  agent: String,
  after: i64,
  at: i64,
}

/// What of the talk's words waits to be judged or answered.
#[derive(Default)]
pub(super) struct Waiting {
  // A seat's parts said with more to come.
  pending: HashMap<u32, Vec<Inbound>>,
  talked: Option<Talked>,
  // A supervisor offered words to nobody, which it is talking with only once it has answered.
  offered: Option<Talked>,
  turns: HashMap<String, Turn>,
  // The supervisor a seat's words stopped, until those words are judged.
  stopped: HashMap<u32, String>,
  // What was taken off a stopped supervisor of this server, until its turn says so.
  cuts: HashMap<String, Cutting>,
  stops: u64,
  // Whom other servers' words stopped, by the words' name, until those are judged.
  stopped_far: VecDeque<(LineName, String)>,
  // What was judged here, for a stop told after its words.
  judged: VecDeque<Judged>,
}

/// The parts judged as one and whom they were put to.
struct Judged {
  messages: Vec<i64>,
  asked: Vec<String>,
  // Whether a stop told afterwards gave one of them its turn, so that nobody else is offered the words.
  late: bool,
}

// How many of either are remembered.
const RECENT: usize = 32;

fn remember<T>(recent: &mut VecDeque<T>, one: T) {
  recent.push_back(one);

  if recent.len() > RECENT {
    recent.pop_front();
  }
}

/// Where a supervisor's line was cut, and its lines not to be heard.
#[derive(Default)]
struct Cutting {
  // The line cut and its words.
  cut: Option<(live::Cut, String)>,
  // The messages that bring the supervisor words another server heard, which no turn line of its own follows.
  due: Vec<i64>,
  unheard: Vec<turns::Line>,
  // Which stop it was last taken at, and whether a turn has been handed to the supervisor since.
  stop: u64,
  handed: bool,
}

impl Waiting {
  /// The words being said on `seat` stopped `agent`.
  pub(super) fn stopped(&mut self, seat: u32, agent: String) {
    self.stopped.insert(seat, agent);
  }

  /// `agent` of this server stopped, its waiting `lines` not to be heard; answered with which stop this is.
  pub(super) fn hold(&mut self, agent: &str, lines: Vec<turns::Line>) -> u64 {
    self.stops += 1;

    let cutting = self.cuts.entry(agent.to_owned()).or_default();

    cutting.unheard.extend(lines);
    cutting.stop = self.stops;
    cutting.handed = false;
    self.stops
  }

  /// Where `agent`'s line was cut, and a line of its stopped as it began.
  pub(super) fn cut_off(
    &mut self,
    agent: &str,
    cut: Option<(live::Cut, String)>,
    begun: Option<turns::Line>,
  ) {
    let Some(cutting) = self.cuts.get_mut(agent) else { return };

    cutting.cut = cut.or(cutting.cut.take());

    if let Some(line) = begun {
      cutting.unheard.insert(0, line);
    }
  }

  /// The lines of `agent` let go where no turn has been handed to it since the stop numbered `stop`.
  pub(super) fn unhanded(&mut self, agent: &str, stop: u64) -> Vec<turns::Line> {
    match self.cuts.get(agent) {
      Some(cutting) if cutting.stop == stop && !cutting.handed => self.let_go(agent),
      _ => Vec::new(),
    }
  }

  /// `line` of `agent`'s to wait its turn, unless the agent stands stopped, which keeps it with the unheard ones.
  pub(super) fn unless_cut(&mut self, agent: &str, line: turns::Line) -> Option<turns::Line> {
    match self.cuts.get_mut(agent) {
      Some(cutting) => {
        cutting.unheard.push(line);
        None
      }
      None => Some(line),
    }
  }

  /// The record of `agent`'s stop let go, answered with the lines it held.
  pub(super) fn let_go(&mut self, agent: &str) -> Vec<turns::Line> {
    self.cuts.remove(agent).map(|cutting| cutting.unheard).unwrap_or_default()
  }
}

// The record of `agent`'s stop let go as its turn goes out, its lines never to be said, and what the turn is told of
// it; none where nothing of its was lost.
fn told_cut(receiver: &Receiver, room: i64, agent: &str) -> Option<String> {
  let cutting = receiver.group_talks().with(room, |group| group.words.cuts.remove(agent)).flatten()?;
  let ids: Vec<String> = cutting.unheard.iter().map(|line| line.message.to_string()).collect();

  for line in cutting.unheard {
    talk_lane::stop_spoken_over(receiver, room, line.message);
  }

  let cut = cutting.cut.map(|(cut, words)| cut_note(&cut, Some(&words)));
  let unheard = (!ids.is_empty()).then(|| fill_marks(&policy().unheard, &[("ids", &ids.join(", "))]));
  let notes: Vec<String> = cut.into_iter().chain(unheard).collect();

  (!notes.is_empty()).then(|| format!("{}\n{}", policy().turn_cut, notes.join("\n")))
}

/// What `agent`'s prompt says of its stop where `messages` bring it the words another server heard.
pub fn far_cut_line(receiver: &Receiver, agent: &str, messages: &[Inbound]) -> Option<String> {
  let room = messages.first()?.chat_id;
  let due = receiver
    .group_talks()
    .with(room, |group| Some(group.words.cuts.get(agent)?.due.clone()))
    .flatten()?;

  messages
    .iter()
    .any(|message| due.contains(&message.message_id))
    .then(|| told_cut(receiver, room, agent))?
}

/// The line under the words `agent` was given a turn on, none where it sits in no talk of the room.
pub fn turn_line(receiver: &Receiver, room: i64, agent: &str) -> Option<String> {
  let groups = receiver.group_talks();

  if !groups.seats(room, agent) {
    return None;
  }

  let turn = groups.with(room, |group| group.words.turns.get(agent).copied())?;

  if let Some(line) = told_cut(receiver, room, agent) {
    return Some(line);
  }

  Some(match turn {
    Some(Turn::Chance) => policy().chance.clone(),
    _ => policy().turn.clone(),
  })
}

pub(super) async fn forwardness_of(receiver: &Receiver, agent: &str) -> Forwardness {
  let listed = receiver.agents().await.ok();
  let row = listed.as_ref().and_then(|listed| listed.agents.iter().find(|one| one.name == agent));

  Forwardness::of(row.and_then(|row| row.row.get("liveForwardness")).and_then(Value::as_str))
}

/// A part of `seat`'s person kept in the room as `message`, judged now unless more is coming; `stopped` is the
/// supervisor it stopped.
pub async fn said(
  receiver: &Receiver,
  room: i64,
  seat: u32,
  (message, stopped): (Inbound, Option<String>),
  facts: Room,
  more: bool,
) {
  let groups = receiver.group_talks();
  let ready = groups.with(room, |group| {
    if group.mesh.name_of(message.message_id).is_none()
      && let Some(me) = group.mesh.me().cloned()
    {
      group.mesh.keep(Kept {
        name: (me, message.message_id),
        seat,
        message: message.clone(),
      });
    }

    // A part with no word made out is nobody speaking: what waits for a quiet, and who talks with whom, stand.
    if words_of(&message).is_some() {
      group.parts += 1;
      group.air.person_spoke();

      // Another person speaking ends what the one before was in the middle of with a supervisor.
      if group.words.talked.as_ref().is_some_and(|talked| talked.seat != seat) {
        group.words.talked = None;
      }

      if group.words.offered.as_ref().is_some_and(|talked| talked.seat != seat) {
        group.words.offered = None;
      }
    }

    group.words.pending.entry(seat).or_default().push(message);

    if let Some(agent) = stopped {
      group.words.stopped(seat, agent);
    }

    !more
  });

  if ready == Some(true) {
    judge(receiver, room, seat, facts).await;
  }
}

/// The parts `seat`'s person has said with more to come.
pub(super) fn pending(group: &Group, seat: u32) -> Vec<Inbound> {
  group.words.pending.get(&seat).cloned().unwrap_or_default()
}

/// Another server's words, named as it keeps them, stopped `stops`: told to the deciding server, which gives that
/// supervisor its turn now where the words were judged without it.
pub(super) async fn stopped_elsewhere(
  receiver: &Receiver,
  room: i64,
  words: LineName,
  (line, by): &(LineName, u32),
) {
  let order = receiver.group_talks().with(room, |group| group.order.clone());
  let Some(order) = order else { return };
  let _ordered = order.lock().await;
  let missed = receiver.group_talks().with(room, |group| {
    if !group.mesh.decides() {
      return None;
    }

    let key = match group.mesh.me() == Some(&line.0) {
      true => group.state.seat(*by)?.agent.clone()?,
      false => format!("{}/{by}", line.0),
    };
    let kept = group.mesh.named(&words).map(|kept| kept.message.clone());
    let judged = kept.and_then(|kept| {
      let at = group.words.judged.iter().position(|one| one.messages.contains(&kept.message_id))?;

      Some((kept, at))
    });
    let Some((message, at)) = judged else {
      remember(&mut group.words.stopped_far, (words.clone(), key));
      return None;
    };
    let judged = &mut group.words.judged[at];

    if judged.asked.contains(&key) {
      return None;
    }

    judged.asked.push(key.clone());
    judged.late = true;
    talked_with(group, &key, &words);
    group.words.offered = None;
    Some((key, message))
  });
  let Some((key, message)) = missed.flatten() else { return };
  let Ok(facts) = receiver.roads().room_facts(room).await else { return };

  give(receiver, room, &key, Turn::Asked, &message, &[], facts).await;
}

/// Nobody has spoken since `seat`'s person said a part with more to come: what was waiting is all of it.
pub async fn rested(receiver: &Receiver, room: i64, seat: u32) -> bool {
  let elsewhere = receiver.group_talks().with(room, |group| {
    (!group.mesh.decides()).then(|| {
      group.words.stopped.remove(&seat);
      mesh::rested(group, seat);

      group.words.pending.remove(&seat).unwrap_or_default()
    })
  });

  if let Some(Some(parts)) = elsewhere {
    if parts.iter().all(|part| words_of(part).is_none())
      && let Ok(facts) = receiver.roads().room_facts(room).await
    {
      asked_back(receiver, room, seat, &parts, facts).await;
    }

    return true;
  }

  let Ok(facts) = receiver.roads().room_facts(room).await else { return false };

  judge(receiver, room, seat, facts).await
}

// What a part says: a voice's words where they were made out, a written line's own.
pub(crate) fn words_of(part: &Inbound) -> Option<&str> {
  part
    .transcript
    .as_deref()
    .or_else(|| part.voice_state.is_none().then_some(part.text.as_str()))
}

async fn judge(receiver: &Receiver, room: i64, seat: u32, facts: Room) -> bool {
  let groups = receiver.group_talks();
  let Some(parts) = groups.with(room, |group| group.words.pending.remove(&seat)).flatten() else {
    return false;
  };
  let Some((last, earlier)) = parts.split_last() else { return false };
  let Some((decides, far)) = groups.with(room, |group| (group.mesh.decides(), group.mesh.far())) else {
    return false;
  };

  let stopped = groups.with(room, |group| {
    let named: Vec<LineName> =
      parts.iter().filter_map(|part| group.mesh.name_of(part.message_id)).collect();
    let far = group.words.stopped_far.iter().position(|(words, _)| named.contains(words));
    let far = far.and_then(|at| group.words.stopped_far.remove(at)).map(|(_, key)| key);

    group.words.stopped.remove(&seat).or(far)
  });
  let stopped = stopped.flatten();

  // A last part nobody made out is carried to no server, so that it was the last is told by itself.
  if !decides && words_of(last).is_none() {
    groups.with(room, |group| mesh::rested(group, seat));
  }

  let words = parts.iter().filter_map(words_of).collect::<Vec<_>>().join(" ");

  // No server is told of parts with no word made out, so each answers its own, whoever decides the turns.
  if words.is_empty() {
    return asked_back(receiver, room, seat, &parts, facts).await || !decides;
  }

  if !decides {
    return true;
  }

  let Some(state) = groups.state(room) else { return false };
  let speaker = state.seat(seat).and_then(|seat| seat.account);
  let speaker_there = far
    .iter()
    .find(|one| one.seat == seat)
    .and_then(|one| Some((one.server.clone(), one.theirs.account?)));
  let listed = receiver.agents().await.ok();
  let mut seats = Vec::new();

  for held in state.seats.iter().filter(|seat| seat.sits()) {
    let Some(agent) = &held.agent else { continue };
    let found = listed.as_ref().and_then(|listed| listed.agents.iter().find(|one| &one.name == agent));
    let Some(found) = found else { continue };

    seats.push(Seated {
      agent: Designated::of(found, ""),
      forwardness: Forwardness::of(found.row.get("liveForwardness").and_then(Value::as_str)),
      muted: held.muted,
      speakers_own: speaker.is_some() && held.account == speaker,
    });
  }

  for one in far.iter().filter(|one| one.linked && one.theirs.agent.is_some()) {
    seats.push(Seated {
      agent: Designated::called(one.key(), one.theirs.called.clone()),
      forwardness: Forwardness::of(one.theirs.forwardness.as_deref()),
      muted: one.theirs.muted,
      speakers_own: speaker_there.is_some()
        && one.theirs.account.map(|account| (one.server.clone(), account)) == speaker_there,
    });
  }

  let people: Vec<String> = state
    .people()
    .filter(|one| one.id != seat)
    .map(|one| one.name.clone())
    .chain(
      far
        .iter()
        .filter(|one| one.theirs.agent.is_none() && one.seat != seat)
        .map(|one| one.theirs.name.clone()),
    )
    .collect();
  let exchange = exchanged(receiver, room, seat).await;
  let spoke_last = last_agent_line(receiver, room, state.opened_after, &seats).await;
  let now = now_ms();
  let turns = addressed::turns(
    &Line {
      words: &words,
      people: &people,
      exchange: exchange.as_ref().map(|(agent, at)| Exchange { agent, at: *at }),
      spoke_last: spoke_last.as_deref(),
      stopped: stopped.as_deref(),
      at: now,
      follow_ms: policy().follow_ms,
    },
    &seats,
  );
  let talked = |agent: &String| Talked {
    seat,
    agent: agent.clone(),
    after: last.message_id,
    at: now,
  };

  if let Some(first) = turns.asked.first() {
    groups.with(room, |group| {
      group.words.talked = Some(talked(first));
      group.words.offered = None;
    });
  }

  groups.with(room, |group| {
    let judged = Judged {
      messages: parts.iter().map(|part| part.message_id).collect(),
      asked: turns.asked.clone(),
      late: false,
    };

    remember(&mut group.words.judged, judged);
  });

  // One the words stopped that is asked nothing has its lines back at once.
  if let Some(agent) = stopped.as_ref().filter(|agent| !turns.asked.contains(agent)) {
    super::turns::heard_after_all(receiver, room, agent);
  }

  for agent in &turns.asked {
    give(receiver, room, agent, Turn::Asked, last, earlier, facts).await;
  }

  for agent in &turns.free {
    give(receiver, room, agent, Turn::Chance, last, earlier, facts).await;
  }

  if turns.candidate.is_some() || !turns.pausing.is_empty() {
    let heard = groups.with(room, |group| group.parts).unwrap_or_default();

    groups.with(room, |group| {
      if turns.asked.is_empty() {
        group.words.talked = None;
      }

      group.words.offered = turns.candidate.as_ref().map(talked);
    });
    later(receiver.clone(), room, heard, turns, (last.clone(), earlier.to_vec()), facts);
  }

  true
}

// Parts with no word made out ask only the supervisor here that the seat's person is in the middle of talking with,
// and only where one of them wakes; whether one was asked.
async fn asked_back(receiver: &Receiver, room: i64, seat: u32, parts: &[Inbound], facts: Room) -> bool {
  let waking = match unsure::waking(receiver.db(), room, parts).await {
    Ok(Some(waking)) => waking,
    Ok(None) => return false,
    Err(why) => {
      eprintln!("chat {room}: whether a part not made out wakes anyone was not read: {}", why.detail);
      return false;
    }
  };
  let talking = exchanged(receiver, room, seat)
    .await
    .filter(|(_, at)| now_ms() - at <= policy().follow_ms);
  let Some((agent, _)) = talking else { return false };
  let sits = receiver
    .group_talks()
    .state(room)
    .is_some_and(|state| state.supervisor(&agent).is_some_and(|seat| seat.sits() && !seat.muted));

  if sits {
    hand(receiver, room, &agent, Turn::Asked, waking, &[], facts).await;
  }

  sits
}

// A turn given to the supervisor known by `key`, here or on its own server, and told to every server.
async fn give(
  receiver: &Receiver,
  room: i64,
  key: &str,
  turn: Turn,
  message: &Inbound,
  files: &[Inbound],
  facts: Room,
) {
  let earlier: Vec<i64> = files.iter().map(|file| file.message_id).collect();
  let here = receiver.group_talks().with(room, |group| {
    let local = group.state.supervisor(key).map(|seat| seat.id);
    let to = match local {
      Some(seat) => group.mesh.me().cloned().map(|me| (me, seat)),
      None => group
        .mesh
        .far()
        .into_iter()
        .find(|one| one.key() == key)
        .map(|one| (one.server, one.theirs.seat)),
    };

    if let Some(to) = to {
      mesh::turned(group, to, message.message_id, &earlier, turn == Turn::Chance);
    }

    local.is_some()
  });

  if here == Some(true) {
    hand(receiver, room, key, turn, message, files, facts).await;
  }
}

/// A turn the deciding server gave this server's supervisor on `seat`, taken where it sits there unmuted.
pub(super) async fn given(
  receiver: &Receiver,
  room: i64,
  seat: u32,
  chance: bool,
  (line, earlier): (&Kept, &[Inbound]),
  facts: Room,
) {
  let agent = receiver.group_talks().with(room, |group| {
    let held = group.state.seat(seat).filter(|seat| seat.sits() && !seat.muted)?;
    let agent = held.agent.clone()?;

    if !chance {
      talked_with(group, &agent, &line.name);
    }

    Some(agent)
  });

  if let Some(Some(agent)) = agent {
    let turn = if chance { Turn::Chance } else { Turn::Asked };

    hand(receiver, room, &agent, turn, &line.message, earlier, facts).await;
  }
}

/// The line's speaker is talking with the supervisor known by `key`, so a server that comes to decide knows it.
pub(super) fn talked_with(group: &mut Group, key: &str, line: &LineName) {
  let Some((seat, after)) = group.mesh.spoken(line) else { return };

  group.words.talked = Some(Talked {
    seat,
    agent: key.to_owned(),
    after,
    at: now_ms(),
  });
}

// The turns given where nobody speaks on: waited for while anyone is being heard.
fn later(
  receiver: Receiver,
  room: i64,
  heard: u64,
  turns: addressed::Turns,
  (last, earlier): (Inbound, Vec<Inbound>),
  facts: Room,
) {
  tokio::spawn(async move {
    loop {
      tokio::time::sleep(receiver.ask_wait()).await;

      if receiver.group_talks().state(room).is_none() {
        return;
      }

      if !super::turns::person_speaks(&receiver, room) {
        break;
      }
    }

    let order = receiver.group_talks().with(room, |group| group.order.clone());
    let Some(order) = order else { return };
    let _ordered = order.lock().await;

    let given_late = |group: &mut Group| {
      group.words.judged.iter().any(|one| one.late && one.messages.contains(&last.message_id))
    };

    if receiver.group_talks().with(room, |group| group.parts) != Some(heard)
      || receiver.group_talks().with(room, given_late) != Some(false)
    {
      return;
    }

    // A seat muted or given up while the words waited takes no turn on them.
    let Some(state) = receiver.group_talks().state(room) else { return };
    let far = receiver.group_talks().far(room);
    let hears = |agent: &str| {
      state.supervisor(agent).is_some_and(|seat| seat.sits() && !seat.muted)
        || far.iter().any(|one| one.linked && one.key() == agent && !one.theirs.muted)
    };

    if let Some(agent) = turns.candidate.as_ref().filter(|agent| hears(agent)) {
      give(&receiver, room, agent, Turn::Asked, &last, &earlier, facts).await;
    }

    for agent in turns.pausing.iter().filter(|agent| hears(agent)) {
      give(&receiver, room, agent, Turn::Chance, &last, &earlier, facts).await;
    }
  });
}

async fn hand(
  receiver: &Receiver,
  room: i64,
  agent: &str,
  turn: Turn,
  message: &Inbound,
  files: &[Inbound],
  facts: Room,
) {
  match wake::standing::is_muted(receiver, room, message.sender_id.unwrap_or_default()).await {
    Ok(false) => {}
    Ok(true) => return super::turns::heard_after_all(receiver, room, agent),
    Err(why) => {
      eprintln!("chat {room}: whether the speaker is muted was not read: {why}");
      return super::turns::heard_after_all(receiver, room, agent);
    }
  }

  let owed = receiver.talk_lanes().owes_answer(room, agent);

  receiver.group_talks().with(room, |group| {
    // A call the seat has not answered stays a call, whatever is offered after it.
    if !(owed && turn == Turn::Chance && group.words.turns.get(agent) == Some(&Turn::Asked)) {
      group.words.turns.insert(agent.to_owned(), turn);
    }

    group.air.called(agent);
  });

  let rest_gated = wake::rest::resting(receiver).await.unwrap_or(true);
  // Another server's words are no live part here, so the record waits for the prompt that carries them. Marked
  // before the hand, which composes it.
  let part = live::line_of(receiver.db(), room, message.message_id).await;

  if !matches!(part, Ok(Some(live::Line::Part(_)))) {
    receiver.group_talks().with(room, |group| {
      if let Some(cutting) = group.words.cuts.get_mut(agent) {
        cutting.due.push(message.message_id);
      }
    });
  }

  let handed = wake::hand(receiver, agent, message, files, false, false, facts, rest_gated).await;

  if let Err(why) = handed {
    eprintln!("chat {room}: {agent} was not given its turn on message {}: {why}", message.message_id);
    return super::turns::heard_after_all(receiver, room, agent);
  }

  receiver.group_talks().with(room, |group| {
    if let Some(cutting) = group.words.cuts.get_mut(agent) {
      cutting.handed = true;
    }
  });
}

// The supervisor `seat`'s person is in the middle of talking with, and when either of the two last spoke.
pub(super) async fn exchanged(receiver: &Receiver, room: i64, seat: u32) -> Option<(String, i64)> {
  let groups = receiver.group_talks();
  let (talked, offered) =
    groups.with(room, |group| (group.words.talked.clone(), group.words.offered.clone()))?;

  if let Some(offered) = offered.filter(|offered| offered.seat == seat)
    && let Some(at) = spoke_after(receiver, room, &offered.agent, offered.after).await
  {
    return Some((offered.agent, at));
  }

  let talked = talked.filter(|talked| talked.seat == seat)?;
  let answered = spoke_after(receiver, room, &talked.agent, talked.after).await;

  Some((talked.agent, answered.map_or(talked.at, |at| at.max(talked.at))))
}

// When the supervisor known by `key` last said a line in the room after the one named.
async fn spoke_after(receiver: &Receiver, room: i64, key: &str, after: i64) -> Option<i64> {
  let there = receiver
    .group_talks()
    .with(room, |group| {
      let seat = group.mesh.far().into_iter().find(|one| one.key() == key)?.seat;

      Some(group.mesh.said_after(seat, after))
    })
    .flatten();

  if let Some(at) = there {
    return at;
  }

  let read = all(
    receiver.db(),
    r#"SELECT "sent_at" FROM "messages" WHERE "chat_id" = $1 AND "agent_name" = $2 AND "deleted_at" IS NULL
         AND "rowid" > (SELECT "rowid" FROM "messages" WHERE "chat_id" = $1 AND "message_id" = $3 LIMIT 1)
       ORDER BY "rowid" DESC LIMIT 1"#,
    vec![room.into(), key.into(), after.into()],
  )
  .await;

  read.ok()?.first()?.try_get("", "sent_at").ok()
}

// The seated supervisor whose line is the latest of the talk.
async fn last_agent_line(
  receiver: &Receiver,
  room: i64,
  opened_after: Option<i64>,
  seats: &[Seated],
) -> Option<String> {
  let rows = all(
    receiver.db(),
    r#"SELECT "agent_name", "sent_at" FROM "messages" WHERE "chat_id" = $1 AND "agent_name" IS NOT NULL
         AND "deleted_at" IS NULL
         AND "rowid" > COALESCE((SELECT "rowid" FROM "messages" WHERE "chat_id" = $1 AND "message_id" = $2 LIMIT 1), 0)
       ORDER BY "rowid" DESC LIMIT 20"#,
    vec![room.into(), opened_after.into()],
  )
  .await
  .ok()?;
  let here = rows.iter().find_map(|row| {
    let name = row.try_get::<String>("", "agent_name").ok()?;
    let at = row.try_get::<i64>("", "sent_at").ok()?;

    seats.iter().any(|seat| seat.agent.name == name).then_some((name, at))
  });
  let there = receiver
    .group_talks()
    .with(room, |group| {
      let far = group.mesh.far();
      let sits: Vec<u32> = far
        .iter()
        .filter(|one| seats.iter().any(|seat| seat.agent.name == one.key()))
        .map(|one| one.seat)
        .collect();
      let (latest, at) = group.mesh.latest_of(&sits)?;

      far.iter().find(|one| one.seat == latest).map(|one| (one.key(), at))
    })
    .flatten();

  here.into_iter().chain(there).max_by_key(|(_, at)| *at).map(|(name, _)| name)
}
