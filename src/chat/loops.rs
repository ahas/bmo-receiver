//! Which lanes run a send now, told to every room the lane's supervisor answers (docs/receiver.md, 「The event
//! stream」). The work itself, its progress line and calls, goes to a room only while all of it is that room's own,
//! or where the room holds the supervisor and the person it serves alone; outside that work, no other room's number
//! goes to any. Each event says whether the supervisor's window stands open in its room, or a round
//! the room called has yet to say anything there, and a room where it does is
//! told beside the answered ones.

use super::lane::agent_of;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use receiver_policy::kept::KEPT;
use receiver_ports::agency::Scope;
use serde_json::json;

use super::doing::{Doing, TypedBlocks};
use super::lane::Lane;
use crate::kept::Kept;
use crate::listings::Asked;
use crate::now_ms;
use crate::receiver::{News, Receiver, reads, wake};
use crate::roads::program_room;

/// What a room may hear of a lane at work: the room it works in and what it does there, or only that it is busy.
pub enum Seen {
  Open(i64, Doing),
  Elsewhere,
}

/// The loops under way, shared by every clone of a receiver. Each change is told under the one lock it is made
/// under, so no `on` can follow the `off` that ended its loop.
pub struct Loops {
  held: Mutex<Held>,
  rooms: Kept<String, Vec<i64>>,
  watching_typed: AtomicBool,
}

#[derive(Default)]
struct Held {
  lanes: HashMap<String, Running>,
  // Numbers each send as it begins and each movement of one, so the later of two is the greater.
  count: u64,
  // When each room's people last changed, by that count, so no judgment begun before is taken.
  changed: HashMap<i64, u64>,
  windows: Windows,
}

// The windows standing open, by supervisor and then room, each with the time it closes in epoch milliseconds,
// and the rooms whose round has said nothing yet, by supervisor.
#[derive(Default)]
struct Windows {
  until: HashMap<String, BTreeMap<i64, i64>>,
  unsaid: HashSet<(String, i64)>,
}

impl Windows {
  fn open(&self, agent: &str, room: i64) -> bool {
    self.unsaid.contains(&(agent.to_owned(), room))
      || self
        .until
        .get(agent)
        .and_then(|rooms| rooms.get(&room))
        .is_some_and(|until| *until > now_ms())
  }

  fn open_rooms(&self, agent: &str) -> Vec<i64> {
    let mut rooms: BTreeSet<i64> =
      self.until.get(agent).into_iter().flat_map(BTreeMap::keys).copied().collect();

    rooms.extend(self.unsaid.iter().filter(|(owed, _)| owed == agent).map(|(_, room)| *room));

    rooms.into_iter().filter(|room| self.open(agent, *room)).collect()
  }

  // Zero closes the window.
  fn set(&mut self, agent: &str, room: i64, until: i64) {
    if until > 0 {
      self.until.entry(agent.to_owned()).or_default().insert(room, until);
    } else if let Some(rooms) = self.until.get_mut(agent) {
      rooms.remove(&room);
    }
  }

  fn restore(&mut self, agent: &str, room: i64, until: i64) {
    let kept = self.until.entry(agent.to_owned()).or_default().entry(room).or_insert(until);

    *kept = until.max(*kept);
  }

  fn end(&mut self, agent: &str, room: i64, until: i64) {
    if let Some(rooms) = self.until.get_mut(agent)
      && rooms.get(&room) == Some(&until)
    {
      rooms.remove(&room);
    }
  }
}

// One lane's loop, from its first send to the end of its last.
struct Running {
  // The number of the send that began it, by which a lookup tells its loop from a later one.
  began: u64,
  since: i64,
  moved_at: i64,
  told_at: Instant,
  sends: BTreeMap<u64, Working>,
  // What the sends already over wrote.
  ended_tokens: i64,
  // The rooms told of this loop.
  told: BTreeMap<i64, Told>,
  // What the rooms were last told of the loop all together.
  told_doing: Doing,
}

#[derive(Clone, Copy, Default)]
struct Told {
  // The `here` last told the room.
  here: bool,
  // Whether the room is judged to hold the supervisor and the person it serves alone.
  alone: bool,
  // The `window` last told the room.
  window: bool,
}

struct Working {
  chat_id: i64,
  mixed: bool,
  doing: Doing,
  moved: u64,
}

impl Running {
  // Whether all the lane does now is this room's, with no other room's words in it.
  fn here(&self, room: i64) -> bool {
    self.sends.values().all(|send| send.chat_id == room && !send.mixed)
  }

  // What the send that moved last does, with the tokens of every send of the loop.
  fn doing(&self) -> Doing {
    let last = self.sends.values().max_by_key(|send| send.moved);
    let tokens = self.ended_tokens + self.sends.values().map(|send| send.doing.tokens).sum::<i64>();

    Doing {
      tokens,
      ..last.map(|send| send.doing.clone()).unwrap_or_default()
    }
  }

  // Whether the loop does something else than the rooms were last told, its tokens aside.
  fn changed(&self) -> bool {
    let now = self.doing();
    let told = &self.told_doing;

    (now.state, &now.said, &now.tools) != (told.state, &told.said, &told.tools)
  }

  fn event(&self, agent: &str, room: i64, on: bool, told: Told) -> (String, serde_json::Value) {
    let doing = self.doing();
    let mut event = json!({
      "type": "loop",
      "chatId": room,
      "messageId": null,
      "speaker": { "id": null, "name": agent },
      "on": on,
      "since": self.since,
      "movedAt": self.moved_at,
      "here": told.here,
      "alone": told.alone,
      "window": told.window,
      "state": doing.state,
      "tokens": doing.tokens,
    });

    if on && (told.here || told.alone) && (doing.said.is_some() || !doing.tools.is_empty()) {
      event["work"] = json!({ "said": doing.said, "tools": doing.tools });
    }

    (format!("loop:{room}:{agent}"), event)
  }

  fn tell(&mut self, news: &dyn News, windows: &Windows, agent: &str, room: i64) {
    let here = self.here(room);
    let told = self.told.entry(room).or_default();

    told.here = here;
    told.window = windows.open(agent, room);

    let told = *told;
    let (key, event) = self.event(agent, room, true, told);

    news.tell_present(&key, &event);
  }

  fn tell_all(&mut self, news: &dyn News, windows: &Windows, agent: &str) {
    self.told_at = Instant::now();
    self.told_doing = self.doing();

    for room in self.told.keys().copied().collect::<Vec<_>>() {
      self.tell(news, windows, agent, room);
    }
  }

  // Every room told again where the loop does something else, else those whose `here` has changed.
  fn retell_changed(&mut self, news: &dyn News, windows: &Windows, agent: &str) {
    if self.changed() {
      self.tell_all(news, windows, agent);

      return;
    }

    let changed: Vec<i64> = self
      .told
      .iter()
      .filter(|(room, told)| self.here(**room) != told.here)
      .map(|(room, _)| *room)
      .collect();

    for room in changed {
      self.tell(news, windows, agent, room);
    }
  }

  // The rooms whose window opened or closed since they were last told.
  fn retell_windows(&mut self, news: &dyn News, windows: &Windows, agent: &str) {
    let changed: Vec<i64> = self
      .told
      .iter()
      .filter(|(room, told)| windows.open(agent, **room) != told.window)
      .map(|(room, _)| *room)
      .collect();

    for room in changed {
      self.tell(news, windows, agent, room);
    }
  }
}

impl Default for Loops {
  fn default() -> Self {
    Self {
      held: Mutex::default(),
      rooms: Kept::new(Duration::from_secs(KEPT.loop_rooms_seconds)),
      watching_typed: AtomicBool::new(false),
    }
  }
}

impl Loops {
  /// What `room` may hear of what the lane does, none where the lane is at rest.
  pub fn doing_of(&self, lane: &str, room: i64) -> Option<Seen> {
    let held = self.held();
    let running = held.lanes.get(lane)?;
    let last = running.sends.values().max_by_key(|send| send.moved)?;
    let alone = running.told.get(&room).is_some_and(|told| told.alone);

    Some(match alone || running.here(room) {
      true => Seen::Open(last.chat_id, running.doing()),
      false => Seen::Elsewhere,
    })
  }

  /// What every working lane of `agent` does now but `except`: the lane's room and what it does there, unjudged,
  /// so the caller judges each room before telling it.
  pub fn working(&self, agent: &str, except: &str) -> Vec<(i64, Doing)> {
    let held = self.held();
    let others = held.lanes.iter().filter(|(lane, _)| lane.as_str() != except && agent_of(lane) == agent);
    let mut working: Vec<(i64, Doing)> = others
      .filter_map(|(_, running)| {
        let last = running.sends.values().max_by_key(|send| send.moved)?;

        Some((last.chat_id, running.doing()))
      })
      .collect();

    working.sort_by_key(|(room, _)| *room);

    working
  }

  fn held(&self) -> MutexGuard<'_, Held> {
    self.held.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// Another room's words about to go into the lane's send of this room.
  pub fn mixed(&self, news: &dyn News, lane: &str, chat_id: i64) {
    let mut held = self.held();
    let Held { lanes, windows, .. } = &mut *held;
    let Some(running) = lanes.get_mut(lane) else { return };

    for send in running.sends.values_mut().filter(|send| send.chat_id == chat_id) {
      send.mixed = true;
    }

    running.retell_changed(news, windows, Lane::of_key(lane).agent());
  }

  fn change_windows(&self, news: &dyn News, agent: &str, change: impl FnOnce(&mut Windows)) {
    let mut held = self.held();
    let Held { lanes, windows, .. } = &mut *held;

    change(windows);

    for (_, running) in lanes.iter_mut().filter(|(lane, _)| agent_of(lane) == agent) {
      running.retell_windows(news, windows, agent);
    }
  }
}

/// A window written by a conversation of the lane, open until `until` or closed at zero: told at once to the rooms
/// it changes for, and a room it opens in joins the lane's running loop.
pub fn window_written(receiver: &Receiver, lane: &Lane, room: i64, until: i64) {
  let news = receiver.news_shared();
  let agent = lane.agent();

  receiver
    .loops()
    .change_windows(news.as_ref(), agent, |windows| windows.set(agent, room, until));

  let joined = {
    let mut held = receiver.loops().held();
    let Held { lanes, windows, .. } = &mut *held;

    lanes
      .get_mut(&lane.key())
      .filter(|running| windows.open(agent, room) && !running.told.contains_key(&room))
      .map(|running| {
        running.tell(news.as_ref(), windows, agent, room);
        running.began
      })
  };

  if let Some(began) = joined {
    tokio::spawn(judge(receiver.clone(), lane.clone(), began, vec![room]));
  }
}

/// A window read as the receiver starts; a later end already known stands.
pub fn window_restored(receiver: &Receiver, agent: &str, room: i64, until: i64) {
  receiver
    .loops()
    .change_windows(receiver.news(), agent, |windows| windows.restore(agent, room, until));
}

/// The end `until` of a window reached; a window moved to another end stays open.
pub fn window_ended(receiver: &Receiver, agent: &str, room: i64, until: i64) {
  receiver
    .loops()
    .change_windows(receiver.news(), agent, |windows| windows.end(agent, room, until));
}

/// Every window of the supervisor closed at once, its rows taken.
pub fn windows_closed(receiver: &Receiver, agent: &str) {
  receiver.loops().change_windows(receiver.news(), agent, |windows| {
    windows.until.remove(agent);
  });
}

/// A round the room called, from its start until it says something or ends: its room's window stands open.
pub struct Unsaid {
  receiver: Receiver,
  agent: String,
  room: i64,
}

impl Drop for Unsaid {
  fn drop(&mut self) {
    said(&self.receiver, &self.agent, self.room);
  }
}

/// A round of `agent` begun on words the room called it with.
pub fn unsaid(receiver: &Receiver, agent: &str, room: i64) -> Unsaid {
  receiver.loops().change_windows(receiver.news(), agent, |windows| {
    windows.unsaid.insert((agent.to_owned(), room));
  });

  Unsaid {
    receiver: receiver.clone(),
    agent: agent.to_owned(),
    room,
  }
}

/// The round of `agent` in the room has said something: its window is the room's own from here.
pub fn said(receiver: &Receiver, agent: &str, room: i64) {
  receiver.loops().change_windows(receiver.news(), agent, |windows| {
    windows.unsaid.remove(&(agent.to_owned(), room));
  });
}

/// One send's part of its lane's loop, which ends for every room told of it as the lane's last part is dropped.
pub struct Looping {
  loops: Arc<Loops>,
  news: Arc<dyn News>,
  lane: Lane,
  send: u64,
  gap: Duration,
}

impl Looping {
  /// What the send is seen to do: the rooms are told at once where the loop does something else, and at most once
  /// a gap where its tokens alone moved.
  pub fn saw(&self, seen: Doing) {
    let mut held = self.loops.held();

    held.count += 1;

    let moved = held.count;
    let Held { lanes, windows, .. } = &mut *held;
    let Some(running) = lanes.get_mut(&self.lane.key()) else { return };
    let Some(send) = running.sends.get_mut(&self.send) else { return };
    let doing = Doing {
      tokens: seen.tokens.max(send.doing.tokens),
      said: seen.said.or_else(|| send.doing.said.clone()),
      ..seen
    };

    if doing != send.doing {
      send.doing = doing;
      send.moved = moved;
      running.moved_at = now_ms();
    }

    let due = running.doing().tokens != running.told_doing.tokens && running.told_at.elapsed() >= self.gap;

    if due || running.changed() {
      running.tell_all(self.news.as_ref(), windows, self.lane.agent());
    }
  }
}

impl Drop for Looping {
  fn drop(&mut self) {
    let key = self.lane.key();
    let mut held = self.loops.held();
    let Held { lanes, windows, .. } = &mut *held;
    let Some(running) = lanes.get_mut(&key) else { return };

    if let Some(send) = running.sends.remove(&self.send) {
      running.ended_tokens += send.doing.tokens;
    }

    if !running.sends.is_empty() {
      running.retell_changed(self.news.as_ref(), windows, self.lane.agent());

      return;
    }

    for (room, told) in &running.told {
      let told = Told {
        window: windows.open(self.lane.agent(), *room),
        ..*told
      };
      let (key, event) = running.event(self.lane.agent(), *room, false, told);

      self.news.end_present(&key, &event);
    }

    lanes.remove(&key);
  }
}

/// A send of the lane working in a room, from now until what this answers is dropped, `mixed` where another room's
/// words are already in it. The working room is told at
/// once; the other rooms of a loop just begun are looked up beside the send, which never waits for them.
pub fn begin(receiver: &Receiver, lane: &Lane, chat_id: i64, mixed: bool) -> Looping {
  let loops = receiver.loops().clone();
  let news = receiver.news_shared();
  let (send, began, fresh, unjudged) = {
    let mut held = loops.held();

    held.count += 1;

    let send = held.count;
    let now = now_ms();
    let Held { lanes, windows, .. } = &mut *held;
    let running = lanes.entry(lane.key()).or_insert_with(|| Running {
      began: send,
      since: now,
      moved_at: now,
      told_at: Instant::now(),
      sends: BTreeMap::new(),
      ended_tokens: 0,
      told: BTreeMap::new(),
      told_doing: Doing::default(),
    });

    running.sends.insert(
      send,
      Working {
        chat_id,
        mixed,
        doing: Doing::default(),
        moved: send,
      },
    );
    running.retell_changed(news.as_ref(), windows, lane.agent());

    let unjudged = !running.told.contains_key(&chat_id);

    if unjudged {
      running.tell(news.as_ref(), windows, lane.agent(), chat_id);
    }

    (send, running.began, running.began == send, unjudged)
  };

  if unjudged {
    tokio::spawn(judge(receiver.clone(), lane.clone(), began, vec![chat_id]));
  }

  if fresh && lane.live_room().is_none() {
    tokio::spawn(tell_answered(receiver.clone(), lane.clone(), send));
  }

  Looping {
    loops,
    news,
    lane: lane.clone(),
    send,
    gap: receiver.loop_pace().told_gap,
  }
}

async fn tell_answered(receiver: Receiver, lane: Lane, began: u64) {
  let mut rooms = answered_rooms(&receiver, &lane).await;
  let windowed = receiver.loops().held().windows.open_rooms(lane.agent());

  for room in windowed {
    if rooms.contains(&room) {
      continue;
    }

    match Lane::of_room(receiver.db(), lane.agent(), room).await {
      Ok(on) if on == lane => rooms.push(room),
      Ok(_) => {}
      Err(why) => eprintln!("chat {room}: its lane was not read for an open window: {}", why.detail),
    }
  }

  let news = receiver.news_shared();
  let added: Vec<i64> = {
    let mut held = receiver.loops().held();
    let Held { lanes, windows, .. } = &mut *held;
    let Some(running) = lanes.get_mut(&lane.key()).filter(|running| running.began == began) else {
      return;
    };
    let added: Vec<i64> = rooms.into_iter().filter(|room| !running.told.contains_key(room)).collect();

    for room in &added {
      running.tell(news.as_ref(), windows, lane.agent(), *room);
    }

    added
  };

  judge(receiver, lane, began, added).await;
}

// How many rooms of a loop are judged at once, so one asked of a slow chat service holds no other back.
const JUDGED_AT_ONCE: usize = 8;

// Each room of the loop begun as `began` judged, and told again where it holds the supervisor and its person alone.
async fn judge(receiver: Receiver, lane: Lane, began: u64, rooms: Vec<i64>) {
  futures_util::stream::iter(rooms)
    .for_each_concurrent(JUDGED_AT_ONCE, |room| judge_room(&receiver, &lane, began, room))
    .await;
}

// A verdict read while the room's people changed is not taken.
async fn judge_room(receiver: &Receiver, lane: &Lane, began: u64, room: i64) {
  let asked = receiver.loops().held().count;

  if !crate::accounts::holds_the_served_alone(receiver, lane.agent(), room).await {
    return;
  }

  let news = receiver.news_shared();
  let mut held = receiver.loops().held();

  if held.changed.get(&room).is_some_and(|at| *at > asked) {
    return;
  }

  let Held { lanes, windows, .. } = &mut *held;
  let Some(running) = lanes.get_mut(&lane.key()).filter(|running| running.began == began) else {
    return;
  };

  if let Some(told) = running.told.get_mut(&room) {
    told.alone = true;
    running.tell(news.as_ref(), windows, lane.agent(), room);
  }
}

/// The loops telling a room whose people are changing, the room told the work no longer as it holds them alone.
pub struct Withdrawn {
  room: i64,
  loops: Vec<(Lane, u64)>,
}

/// A room's people about to be read anew: told at once, in every loop, as holding more than the two, until
/// [`Withdrawn::judge_again`] finds otherwise.
pub fn withdraw(receiver: &Receiver, room: i64) -> Withdrawn {
  let news = receiver.news_shared();
  let mut held = receiver.loops().held();

  held.count += 1;

  let at = held.count;
  let mut loops = Vec::new();

  held.changed.insert(room, at);

  let Held { lanes, windows, .. } = &mut *held;

  for (key, running) in lanes {
    let lane = Lane::of_key(key);
    let Some(told) = running.told.get_mut(&room) else { continue };

    loops.push((lane.clone(), running.began));

    if told.alone {
      told.alone = false;
      running.tell(news.as_ref(), windows, lane.agent(), room);
    }
  }

  Withdrawn { room, loops }
}

impl Withdrawn {
  /// The room judged again for each loop that tells it, beside the caller.
  pub fn judge_again(self, receiver: &Receiver) {
    for (lane, began) in self.loops {
      tokio::spawn(judge(receiver.clone(), lane, began, vec![self.room]));
    }
  }
}

// The rooms whose rounds go on the lane and that its supervisor answers, kept for a span where every one of them
// could be judged. An own lane has other rooms than its own only where rooms are linked to it.
async fn answered_rooms(receiver: &Receiver, lane: &Lane) -> Vec<i64> {
  let key = lane.key();

  if let Some(rooms) = receiver.loops().rooms.get(&key) {
    return rooms;
  }

  let all = match lane.own_room() {
    Some(home) => program_room::linked_to(receiver.db(), home).await.map(|mut rooms| {
      if !rooms.is_empty() {
        rooms.push(home);
      }

      rooms
    }),
    None => reads::rooms(receiver.db()).await,
  };
  let all = match all {
    Ok(all) => all,
    Err(why) => {
      eprintln!("{key}: the rooms to tell of its loop were not read: {}", why.detail);

      return Vec::new();
    }
  };
  let mut rooms = Vec::new();
  let mut whole = true;

  for room in all {
    let answered = match Lane::of_room(receiver.db(), lane.agent(), room).await {
      Ok(on) if on != *lane => continue,
      Ok(_) => wake::agents::takes(receiver, lane.agent(), room, Asked::By("a running loop"))
        .await
        .map_err(|why| why.to_string()),
      Err(why) => Err(why.detail),
    };

    match answered {
      Ok(true) => rooms.push(room),
      Ok(false) => {}
      Err(why) => {
        eprintln!("chat {room}: whether {key} answers it was not read for its loop: {why}");
        whole = false;
      }
    }
  }

  if whole {
    receiver.loops().rooms.keep(key, rooms.clone());
  }

  rooms
}

/// The loop of a line a person typed into the default answerer's program, which no send of the receiver's carries:
/// read off the agency until the program is on no typed line. One watch runs at a time.
pub fn watch_typed(receiver: &Receiver) {
  if receiver.loops().watching_typed.swap(true, Ordering::SeqCst) {
    return;
  }

  let receiver = receiver.clone();

  tokio::spawn(async move {
    typed_until_over(&receiver).await;
    receiver.loops().watching_typed.store(false, Ordering::SeqCst);
  });
}

// The line is asked of the receiver before the program starts on it, so the first sight of it is waited for.
async fn typed_until_over(receiver: &Receiver) {
  let agent = receiver.default_answerer();
  let Some(room) = crate::accounts::agents_private_room(receiver, &agent).await else {
    return;
  };
  let pace = receiver.loop_pace();
  let deadline = Instant::now() + pace.typed_wait;
  let mut looping = None;
  let mut session = None;
  let mut blocks = TypedBlocks::default();

  loop {
    match receiver.units().agency.typed_line(&agent).await {
      Ok(Some(_)) => {
        let looping = looping.get_or_insert_with(|| begin(receiver, &Lane::main(&agent), room, false));

        if session.is_none() {
          session = agents_session(receiver, &agent).await;
        }

        if let Some(session) = &session
          && let Ok(block) = receiver.units().agency.open_block(session).await
        {
          looping.saw(blocks.seen(block));
        }
      }
      _ if looping.is_some() || Instant::now() >= deadline => return,
      _ => {}
    }

    tokio::select! {
      () = tokio::time::sleep(pace.typed_poll) => {}
      () = receiver.stopped() => return,
    }
  }
}

// The session across rooms the agent's typed lines go into, where the agency lists one.
async fn agents_session(receiver: &Receiver, agent: &str) -> Option<String> {
  let sessions = receiver.units().agency.sessions().await.ok()?;

  sessions
    .into_iter()
    .find(|session| session.agent == agent && session.scope == Scope::Agent)
    .map(|session| session.id)
}
