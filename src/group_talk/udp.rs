//! A person's seat heard over UDP (`crate::sound_udp`): its offer answered, its microphone taken off the first
//! line, and every other seat's sound written to a line of its own. A seat with no line for another hears it over
//! its websocket, as it does everything while no packet of its comes.

use std::sync::Arc;
use std::time::Duration;

use receiver_policy::chat_round::CHAT_ROUND;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::{Group, sound, talk_name};
use crate::now_ms;
use crate::receiver::Receiver;
use crate::sound_udp::{Heard, Link, Owner, Reach};

// The RTP clock of Opus, in ticks a millisecond.
const TICKS_PER_MS: u64 = 48;

// The silence past which a line's clock follows the time passed, and the drift of a source's own clock past which
// it is read anew.
const PAUSE_TICKS: u64 = 200 * TICKS_PER_MS;
const DRIFT_TICKS: i64 = 1000 * TICKS_PER_MS as i64;

/// What a seat's websocket says of its sound over UDP.
#[derive(Debug, Deserialize)]
#[serde(tag = "udp", rename_all = "lowercase")]
pub enum Word {
  /// Whether this road stands, and the STUN servers to ask.
  Ask,
  Offer {
    sdp: String,
  },
  /// Its sound over UDP does not reach it: the websocket alone from now.
  Off,
}

pub(super) struct Ear {
  link: Link,
  pub lines: Lines,
  connected: bool,
  // When its microphone was last heard over UDP, while which its websocket's frames are passed to nobody.
  spoke: Option<Instant>,
  mark: Arc<()>,
}

/// The audio lines of a connection this side writes to, each one seat's, with its clock.
pub(super) struct Lines {
  lines: Vec<Line>,
  born: Instant,
}

struct Line {
  number: usize,
  seat: Option<u32>,
  // Whether its listener was last told that the line's seat carries a voice.
  voiced: bool,
  // Where the line's clock stands, and what is added to its source's own time.
  end: u64,
  offset: Option<i64>,
}

fn recent(past: Duration) -> bool {
  past <= Duration::from_millis(CHAT_ROUND.group_lane.udp_heard_ms)
}

impl Ear {
  /// Whether its sound goes over UDP now.
  pub(super) fn hears(&self) -> bool {
    self.connected && self.link.heard_within(Duration::from_millis(CHAT_ROUND.group_lane.udp_heard_ms))
  }

  pub(super) fn spoke_lately(&self) -> bool {
    self.spoke.is_some_and(|at| recent(at.elapsed()))
  }

  pub(super) fn spoke(&mut self) {
    self.spoke = Some(Instant::now());
  }

  /// A frame of `length` ticks written to the line `at`, `source` its time at the one who sent it, where it
  /// came with one.
  pub(super) fn send(&mut self, at: usize, source: Option<u64>, length: u64, opus: Arc<[u8]>) {
    let (number, time) = self.lines.timed(at, source, length);

    self.link.write(number, time, opus);
  }
}

impl Lines {
  pub(super) fn new(numbers: Vec<usize>) -> Self {
    let lines = numbers
      .into_iter()
      .map(|number| Line {
        number,
        seat: None,
        voiced: false,
        end: 0,
        offset: None,
      })
      .collect();

    Self {
      lines,
      born: Instant::now(),
    }
  }

  /// The line `from` is heard on: its own, else a free one or one of a seat that is `seated` no longer; and
  /// whether it carries `from` only now.
  pub(super) fn of(&mut self, from: u32, seated: impl Fn(u32) -> bool) -> Option<(usize, bool)> {
    let held = self.lines.iter().position(|line| line.seat == Some(from));
    let free = || self.lines.iter().position(|line| line.seat.is_none());
    let left = || self.lines.iter().position(|line| line.seat.is_some_and(|seat| !seated(seat)));
    let at = held.or_else(free).or_else(left)?;
    let line = &mut self.lines[at];
    let fresh = line.seat != Some(from);

    if fresh {
      (line.seat, line.offset, line.voiced) = (Some(from), None, false);
    }

    Some((at, fresh))
  }

  /// The number of the line `at` among the connection's and the RTP time of the next frame on it.
  pub(super) fn timed(&mut self, at: usize, source: Option<u64>, length: u64) -> (usize, u64) {
    let now = self.born.elapsed().as_millis() as u64 * TICKS_PER_MS;
    let line = &mut self.lines[at];

    (line.number, line.timed(now, source, length))
  }

  /// Keeps what is told of `from`'s voice on its line; whether that changed.
  pub(super) fn mark(&mut self, from: u32, on: bool) -> bool {
    let line = self.lines.iter_mut().find(|line| line.seat == Some(from) && line.voiced != on);

    line.map(|line| line.voiced = on).is_some()
  }

  /// Each line that carries a seat, by its number, with that seat.
  pub(super) fn held(&self) -> impl Iterator<Item = (usize, u32)> + '_ {
    self.lines.iter().filter_map(|line| Some((line.number, line.seat?)))
  }

  /// The number of the line `at` among the connection's.
  pub(super) fn number(&self, at: usize) -> usize {
    self.lines[at].number
  }
}

impl Line {
  // A source's own spacing is kept, so that the listener's buffer hears its losses and jitter as they were;
  // sound with no time of its own runs on from the last, and past a pause starts from now.
  fn timed(&mut self, now: u64, source: Option<u64>, length: u64) -> u64 {
    let time = match source {
      Some(source) => {
        let kept = self
          .offset
          .map(|offset| source.saturating_add_signed(offset))
          .filter(|time| time.abs_diff(now) <= DRIFT_TICKS as u64);

        kept.unwrap_or_else(|| {
          let time = now.max(self.end);

          self.offset = Some(time as i64 - source as i64);
          time
        })
      }
      None => {
        self.offset = None;

        if now > self.end + PAUSE_TICKS { now } else { self.end }
      }
    };

    self.end = self.end.max(time + length);

    time
  }
}

/// What a seat is answered to its ask: that the road stands and whom to ask, or that none does.
pub fn ready(receiver: &Receiver) -> Value {
  match receiver.sound_udp() {
    Some(road) => json!({ "udp": "ready", "stun": road.stun() }),
    None => none(),
  }
}

fn none() -> Value {
  json!({ "udp": "none" })
}

/// The offer of `seat` answered, its connection held for the seat while it sits.
pub async fn offer(receiver: &Receiver, room: i64, talk: i64, seat: u32, account: i64, sdp: &str) -> Value {
  let Some(road) = receiver.sound_udp() else { return none() };
  let member = receiver
    .group_talks()
    .state(room)
    .is_some_and(|state| state.seat(seat).is_some_and(|seat| seat.guest.is_none()));
  let owner = Owner {
    talk: talk_name(room, talk, seat),
    seat: seat.to_string(),
    server: false,
  };
  let reach = if member { Reach::Member } else { Reach::Outsider };
  let accepted = match road.accept(owner, reach, sdp).await {
    Ok(accepted) => accepted,
    Err(why) => {
      eprintln!("chat {room}: seat {seat} is not heard over UDP: {why}");
      return none();
    }
  };
  let mark = Arc::new(());
  let ear = Ear {
    link: accepted.link,
    lines: Lines::new(accepted.receiving),
    connected: false,
    spoke: None,
    mark: mark.clone(),
  };
  let held = receiver.group_talks().with(room, |group| {
    let sits = group.state.id == talk && group.state.seat(seat).is_some_and(|seat| seat.sits());

    if sits {
      group.udp.insert(seat, ear);
    }

    sits
  });

  if held != Some(true) {
    return none();
  }

  tokio::spawn(hear(receiver.clone(), room, talk, seat, account, mark, accepted.heard));

  json!({ "udp": "answer", "sdp": accepted.answer })
}

/// The seat's sound over UDP let go.
pub fn off(receiver: &Receiver, room: i64, seat: u32) {
  receiver.group_talks().with(room, |group| group.udp.remove(&seat));
}

// The seat's ear, while it is still the one `mark` names.
fn marked<'a>(group: &'a mut Group, seat: u32, mark: &Arc<()>) -> Option<&'a mut Ear> {
  group.udp.get_mut(&seat).filter(|ear| Arc::ptr_eq(&ear.mark, mark))
}

// What the seat's connection tells, until it closes.
async fn hear(
  receiver: Receiver,
  room: i64,
  talk: i64,
  seat: u32,
  account: i64,
  mark: Arc<()>,
  mut heard: mpsc::Receiver<Heard>,
) {
  let name = talk_name(room, talk, seat);
  let mut paced = sound::Paced::default();

  while let Some(heard) = heard.recv().await {
    match heard {
      Heard::Connected => {
        receiver.group_talks().with(room, |group| {
          if let Some(ear) = marked(group, seat, &mark) {
            ear.connected = true;
          }
        });
      }
      // The first line is the microphone's; the others only take.
      Heard::Frame {
        line: 0,
        time,
        opus,
      } => {
        let Some(millis) = sound::lasting(&opus) else { continue };

        if !paced.admits(millis) {
          continue;
        }

        receiver.live_talks().touch(&name, account, now_ms());
        sound::spread_opus(&receiver, room, seat, time, &opus);
      }
      Heard::Frame { .. } => {}
    }
  }

  receiver.group_talks().with(room, |group| {
    if marked(group, seat, &mark).is_some() {
      group.udp.remove(&seat);
    }
  });
}
