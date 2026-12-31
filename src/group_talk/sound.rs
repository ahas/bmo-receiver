//! The sound shared between the seats of a talk: a frame goes to every listening seat but the one it came from,
//! each listener held back only by its own queue.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use receiver_policy::chat_round::CHAT_ROUND;
use tokio::sync::Notify;
use tokio::time::Instant;

use super::echo::goes_on;
use super::{Group, mesh, talk_name};

use crate::now_ms;
use crate::receiver::Receiver;

/// What a listener is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Out {
  /// The speaking seat, the frame's number among that seat's, the sampling rate and 16-bit samples, each number
  /// little-endian. The number's highest bit says the frame carries a voice.
  Sound(Vec<u8>),
  Note(String),
}

struct Queued {
  from: u32,
  millis: u64,
  // The seat whose words in progress this tells, of which only the latest waits.
  words_of: Option<u32>,
  out: Out,
}

#[derive(Default)]
struct Queue {
  waiting: VecDeque<Queued>,
  // How much sound waits, which alone is bounded: a note is never dropped.
  millis: u64,
  closed: bool,
  // Closed once what waits has gone.
  ending: bool,
}

/// One seat's ear on the talk.
#[derive(Default)]
pub struct Listener {
  queue: Mutex<Queue>,
  came: Notify,
}

impl Listener {
  fn queue(&self) -> MutexGuard<'_, Queue> {
    self.queue.lock().unwrap_or_else(PoisonError::into_inner)
  }

  pub(super) fn hear(&self, from: u32, millis: u64, out: Out) {
    {
      let mut queue = self.queue();

      queue.millis += millis;
      queue.waiting.push_back(Queued {
        from,
        millis,
        words_of: None,
        out,
      });

      while queue.millis > CHAT_ROUND.group_lane.sound_held_ms {
        let Some(oldest) = queue.waiting.iter().position(|one| one.millis > 0) else { break };

        if let Some(dropped) = queue.waiting.remove(oldest) {
          queue.millis -= dropped.millis;
        }
      }
    }

    self.came.notify_one();
  }

  /// A note for this seat alone.
  pub fn note(&self, note: String) {
    self.hear(0, 0, Out::Note(note));
  }

  // What `seat` is saying, in place of an earlier telling of it still waiting.
  fn say(&self, seat: u32, note: String) {
    {
      let mut queue = self.queue();
      let out = Out::Note(note);

      match queue.waiting.iter_mut().find(|one| one.words_of == Some(seat)) {
        Some(waiting) => waiting.out = out,
        None => queue.waiting.push_back(Queued {
          from: 0,
          millis: 0,
          words_of: Some(seat),
          out,
        }),
      }
    }

    self.came.notify_one();
  }

  // The sound of `from` not yet sent dropped.
  fn purge(&self, from: u32) {
    let mut queue = self.queue();

    queue.waiting.retain(|one| one.from != from || one.millis == 0);
    queue.millis = queue.waiting.iter().map(|one| one.millis).sum();
  }

  pub fn close(&self) {
    self.queue().closed = true;
    self.came.notify_one();
  }

  /// Closed once what waits now has been sent.
  pub(super) fn end(&self) {
    self.queue().ending = true;
    self.came.notify_one();
  }

  /// The next thing to send, none once the listener is closed.
  pub async fn next(&self) -> Option<Out> {
    loop {
      {
        let mut queue = self.queue();

        if queue.closed {
          return None;
        }

        if let Some(next) = queue.waiting.pop_front() {
          queue.millis -= next.millis;

          return Some(next.out);
        }

        if queue.ending {
          return None;
        }
      }

      self.came.notified().await;
    }
  }
}

/// `seat` listening from now, in place of any earlier connection of its own.
pub fn listen(receiver: &Receiver, room: i64, seat: u32) -> Option<Arc<Listener>> {
  receiver.group_talks().with(room, |group| {
    let listener = Arc::new(Listener::default());

    if let Some(before) = group.listeners.insert(seat, listener.clone()) {
      before.close();
      hush(group, seat);
    }

    listener
  })
}

pub fn unlisten(receiver: &Receiver, room: i64, seat: u32, listener: &Arc<Listener>) {
  let gone = receiver.group_talks().with(room, |group| {
    let own = group.listeners.get(&seat).is_some_and(|held| Arc::ptr_eq(held, listener));

    if own {
      group.listeners.remove(&seat);
      hush(group, seat);
      group.voiced.remove(&seat);
    }

    own.then_some(group.state.id)
  });

  // A connection that is gone tells no end of what was being heard on it.
  if let Some(Some(talk)) = gone
    && let Some(seated) = receiver.live_talks().named(&talk_name(room, talk, seat))
  {
    seated.floor.unheard();
  }
}

/// What a seat is saying now.
pub(super) struct Saying {
  // Since when it has been saying this utterance, in epoch milliseconds.
  began: i64,
  // All of it as the seat sent it.
  heard: String,
  // Empty where it only repeats what the talk heard.
  pub(super) words: String,
}

/// The latest of `words` that are shown.
pub(super) fn shown(words: &str) -> String {
  let words = words.trim();
  let past = words.chars().count().saturating_sub(CHAT_ROUND.group_lane.words_most);

  words.chars().skip(past).collect()
}

/// What the person on this server's seat is saying now, none of it kept, empty once they say nothing.
pub fn say(receiver: &Receiver, room: i64, seat: u32, words: &str) {
  receiver.group_talks().with(room, |group| {
    let seated = group
      .state
      .seats
      .iter()
      .any(|one| one.id == seat && one.agent.is_none() && !one.muted && !one.out);

    if !seated {
      return;
    }

    let heard = words.trim();
    let words = shown(heard);

    if words.is_empty() {
      return hush(group, seat);
    }

    let now = now_ms();
    // A seat that never said it stopped may have begun another utterance, which is not the earlier one.
    let began = group
      .saying
      .get(&seat)
      .filter(|one| goes_on(&one.heard, heard))
      .map_or(now, |one| one.began);
    // Only one who began no later is repeated, so whoever spoke first is never held back.
    let earlier = group
      .saying
      .iter()
      .filter(|(other, one)| **other != seat && one.began <= began)
      .map(|(_, one)| one.words.as_str());
    let words = match group.echoes.hears(seat, &words, (began, now), earlier) {
      true => String::new(),
      false => words,
    };
    let before = group.saying.get(&seat).map_or("", |one| one.words.as_str());

    if before != words {
      show(group, seat, &words);
    }

    let heard = heard.to_owned();

    group.saying.insert(
      seat,
      Saying {
        began,
        heard,
        words,
      },
    );
  });
}

/// `seat` saying nothing from now.
pub(super) fn hush(group: &mut Group, seat: u32) {
  if group.saying.remove(&seat).is_some_and(|one| !one.words.is_empty()) {
    show(group, seat, "");
  }
}

/// What `seat` is saying told to every listening seat, a guest's hearing of its own alone.
pub(super) fn show(group: &Group, seat: u32, words: &str) {
  let note = serde_json::json!({ "seat": seat, "words": words }).to_string();
  let guest = |ear: u32| group.state.seats.iter().any(|one| one.id == ear && one.guest.is_some());

  for (&ear, listener) in &group.listeners {
    if ear == seat || !guest(ear) {
      listener.say(seat, note.clone());
    }
  }
}

/// How long a frame's sound lasts, none where it is no frame a seat may send.
pub fn framed(rate: u32, samples: &[u8]) -> Option<u64> {
  if !(8_000..=48_000).contains(&rate) || samples.is_empty() || !samples.len().is_multiple_of(2) {
    return None;
  }

  let millis = samples.len() as u64 / 2 * 1000 / u64::from(rate);

  (millis <= CHAT_ROUND.group_lane.frame_most_ms).then_some(millis.max(1))
}

/// How far ahead of the clock a seat's sound has run.
pub struct Paced {
  began: Instant,
  said_ms: u64,
}

impl Default for Paced {
  fn default() -> Self {
    Paced {
      began: Instant::now(),
      said_ms: 0,
    }
  }
}

impl Paced {
  /// Whether `millis` more of sound is taken, which it is while the seat is not too far ahead.
  pub fn admits(&mut self, millis: u64) -> bool {
    let ahead = CHAT_ROUND.group_lane.sound_ahead_ms;
    let elapsed = self.began.elapsed().as_millis() as u64;

    self.said_ms = self.said_ms.max(elapsed.saturating_sub(ahead));

    if self.said_ms + millis > elapsed + ahead {
      return false;
    }

    self.said_ms += millis;

    true
  }
}

/// The bit of a frame's number that says it carries a voice.
pub const VOICED: u32 = 1 << 31;

/// A frame of `from`'s handed to every listener here but its own.
pub(super) fn shared(group: &mut Group, from: u32, rate: u32, samples: &[u8], voiced: bool) {
  let number = group.frames.entry(from).or_default();
  let mut frame = Vec::with_capacity(12 + samples.len());

  let mark = if voiced { VOICED } else { 0 };

  for part in [from, *number | mark, rate] {
    frame.extend_from_slice(&part.to_le_bytes());
  }

  *number = number.wrapping_add(1) & !VOICED;
  frame.extend_from_slice(samples);

  let millis = (samples.len() as u64 / 2 * 1000 / u64::from(rate.max(1))).max(1);

  for (_, listener) in group.listeners.iter().filter(|(seat, _)| **seat != from) {
    listener.hear(from, millis, Out::Sound(frame.clone()));
  }
}

/// A frame of this server's seat `from` spread to the other seats here and on the other servers, dropped where
/// the seat is muted or given up.
pub fn spread(receiver: &Receiver, room: i64, from: u32, rate: u32, samples: &[u8], voiced: bool) {
  receiver.group_talks().with(room, |group| {
    if !group.state.seats.iter().any(|seat| seat.id == from && !seat.muted && !seat.out) {
      return;
    }

    let millis = (samples.len() as u64 / 2 * 1000 / u64::from(rate.max(1))).max(1);

    if voiced {
      group.voiced.insert(from);
    } else {
      group.voiced.remove(&from);
    }

    shared(group, from, rate, samples, voiced);
    mesh::spread(group, from, rate, samples, millis);
  });
}

/// This server's seats whose sound carries a voice now.
pub(super) fn own_voiced(group: &Group) -> Vec<u32> {
  let sounds = |id: u32| group.state.seats.iter().any(|seat| seat.id == id && !seat.muted && !seat.out);

  group.voiced.iter().copied().filter(|&id| sounds(id)).collect()
}

/// The seats whose sound carries a voice now, here and on the other servers, by their numbers here.
pub fn voiced(receiver: &Receiver, room: i64) -> Vec<u32> {
  receiver
    .group_talks()
    .with(room, |group| own_voiced(group).into_iter().chain(group.mesh.far_voiced()).collect())
    .unwrap_or_default()
}

/// The sound of `seat` not yet sent to anyone dropped, as its line was stopped.
pub fn purge(receiver: &Receiver, room: i64, seat: u32) {
  receiver.group_talks().with(room, |group| {
    for listener in group.listeners.values() {
      listener.purge(seat);
    }
  });
}

// A supervisor's line as a seat is told of it: whether it sounds; how far it has and how long it is, where
// known; and, as it stops, whether it was said to its end.
pub(super) fn line_note(
  seat: u32,
  message: Option<i64>,
  on: bool,
  reach: Option<(u64, Option<u64>)>,
  whole: Option<bool>,
) -> serde_json::Value {
  let mut note = serde_json::json!({ "seat": seat, "messageId": message, "on": on });

  if let Some((at_ms, of_ms)) = reach {
    note["atMs"] = at_ms.into();
    note["ofMs"] = of_ms.into();
  }

  if let Some(whole) = whole {
    note["whole"] = whole.into();
  }

  note
}

/// Who sits in the room's talk here and on the other servers, who of them is muted or deafened, and which people
/// are being heard: what a seat's socket is told whenever it changes.
pub fn standing(receiver: &Receiver, room: i64) -> Option<String> {
  let state = receiver.group_talks().state(room)?;
  let (far, far_heard) =
    receiver.group_talks().with(room, |group| (group.mesh.far(), group.mesh.far_heard()))?;
  let talks = receiver.live_talks();
  let heard = |seat: u32| {
    talks
      .named(&talk_name(room, state.id, seat))
      .is_some_and(|talk| talk.floor.speaks_since().is_some())
  };
  let speaking: Vec<u32> = state
    .people()
    .filter(|seat| !seat.out && !seat.muted && heard(seat.id))
    .map(|seat| seat.id)
    .chain(far_heard)
    .collect();
  let seats: Vec<serde_json::Value> = state
    .seats
    .iter()
    .filter(|seat| !seat.out)
    .map(|seat| {
      let unable = seat.agent.as_ref().is_some_and(|agent| receiver.talk_lanes().unable(room, agent));

      (seat.id, seat.muted, seat.deafened, unable)
    })
    .chain(far.iter().map(|far| (far.seat, far.theirs.muted, far.theirs.deafened, far.theirs.unable)))
    .map(|(seat, muted, deafened, unable)| {
      serde_json::json!({ "seat": seat, "muted": muted, "deafened": deafened, "unable": unable })
    })
    .collect();

  Some(serde_json::json!({ "seats": seats, "speaking": speaking }).to_string())
}

/// A note told to every listening seat.
pub fn tell(receiver: &Receiver, room: i64, note: &serde_json::Value) {
  receiver.group_talks().with(room, |group| told(group, note));
}

pub(super) fn told(group: &mut Group, note: &serde_json::Value) {
  for listener in group.listeners.values() {
    listener.hear(0, 0, Out::Note(note.to_string()));
  }
}
