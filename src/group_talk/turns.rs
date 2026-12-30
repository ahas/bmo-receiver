//! The supervisors' voices, one at a time in the order they were called: none begins while a person is being
//! heard, and only so many follow one another before a person speaks.

use std::collections::HashMap;
use std::time::Duration;

use receiver_policy::chat_round::{CHAT_ROUND, GroupLane};
use tokio::sync::watch;

use super::{mesh, sound, talk_name, voice};
use crate::chat::{live, talk_lane};
use crate::receiver::Receiver;

fn policy() -> &'static GroupLane {
  &CHAT_ROUND.group_lane
}

/// A supervisor's line waiting to be heard.
#[derive(Clone, Debug)]
pub struct Line {
  pub seat: u32,
  pub agent: String,
  pub briefing: i64,
  pub message: i64,
  pub words: String,
  order: u64,
}

struct Playing {
  seat: u32,
  message: i64,
  // When its latest first sound went out, none before.
  since: Option<i64>,
  // Whether it has given way to a person and waits to be said again, so that nothing of it counts as heard.
  made_way: bool,
  stop: watch::Sender<bool>,
}

#[derive(Default)]
pub(super) struct Air {
  waiting: Vec<Line>,
  playing: Option<Playing>,
  // Whether a task plays the room's lines.
  player: bool,
  // How many lines have been heard since a person last spoke.
  run: u32,
  calls: u64,
  called: HashMap<String, u64>,
}

impl Air {
  /// `agent` given a turn, which orders its lines.
  pub(super) fn called(&mut self, agent: &str) {
    self.calls += 1;
    self.called.insert(agent.to_owned(), self.calls);
  }

  // Where `agent`'s lines stand among the waiting ones: by when it was last called, after those where it never was.
  fn order_of(&self, agent: &str) -> u64 {
    self.called.get(agent).copied().unwrap_or(u64::MAX)
  }

  /// A person's words were kept, so the supervisors may follow one another again.
  pub(super) fn person_spoke(&mut self) {
    self.run = 0;
  }

  /// A supervisor's line heard, counted among those since a person last spoke.
  pub(super) fn heard_one(&mut self) {
    self.run += 1;
  }

  /// Whether a line waits that may be played.
  pub(super) fn wants(&self) -> bool {
    !self.waiting.is_empty() && self.run < policy().supervisor_lines_most
  }

  pub(super) fn plays(&self) -> bool {
    self.playing.is_some()
  }
}

/// What the voice server orders its making by for a line `agent` is about to say in the room's talk: the talk's
/// name, one for every supervisor, and the speech of each waiting line it is heard before. None where the talk hears
/// no line of the agent's.
pub fn making_order(receiver: &Receiver, room: i64, agent: &str) -> Option<(String, Vec<i64>)> {
  let order = receiver.group_talks().with(room, |group| {
    group.state.supervisor(agent).filter(|seat| !seat.out && !seat.muted)?;

    let mine = group.air.order_of(agent);
    let behind = group.air.waiting.iter().filter(|line| line.order > mine);

    Some((format!("{room}-g{}", group.state.id), behind.map(|line| line.briefing).collect()))
  });

  order.flatten()
}

/// `agent`'s line `message`, voiced by `briefing`, to be heard in the room's talk in its turn.
pub fn queue(receiver: &Receiver, room: i64, agent: &str, briefing: i64, message: i64, words: &str) {
  let starts = receiver.group_talks().with(room, |group| {
    let seat = group.state.supervisor(agent).filter(|seat| !seat.out && !seat.muted)?.id;
    let order = group.air.order_of(agent);

    group.air.waiting.push(Line {
      seat,
      agent: agent.to_owned(),
      briefing,
      message,
      words: words.to_owned(),
      order,
    });

    Some((!std::mem::replace(&mut group.air.player, true), group.state.id))
  });

  if let Some(Some((true, talk))) = starts {
    tokio::spawn(player(receiver.clone(), room, talk));
  }
}

/// Whether a person seated in the room's talk is being heard.
pub(super) fn person_speaks(receiver: &Receiver, room: i64) -> bool {
  let Some(state) = receiver.group_talks().state(room) else { return false };
  let talks = receiver.live_talks();

  state
    .people()
    .filter(|seat| !seat.muted)
    .filter_map(|seat| talks.named(&talk_name(room, state.id, seat.id)))
    .any(|talk| talk.floor.speaks_since().is_some())
    || receiver.group_talks().with(room, |group| group.mesh.far_hears()) == Some(true)
}

enum Next {
  Play(Line, watch::Receiver<bool>),
  Wait,
  Done,
}

fn next(receiver: &Receiver, room: i64, talk: i64) -> Next {
  let speaks = person_speaks(receiver, room);
  let next = receiver.group_talks().with(room, |group| {
    if group.state.id != talk {
      return Next::Done;
    }

    let air = &mut group.air;
    let Some(first) = (0..air.waiting.len()).min_by_key(|&at| air.waiting[at].order) else {
      air.player = false;

      return Next::Done;
    };

    if speaks || air.run >= policy().supervisor_lines_most || !group.mesh.takes_floor() {
      return Next::Wait;
    }

    let line = air.waiting.remove(first);
    let (stop, stopped) = watch::channel(false);

    air.playing = Some(Playing {
      seat: line.seat,
      message: line.message,
      since: None,
      made_way: false,
      stop,
    });

    Next::Play(line, stopped)
  });

  next.unwrap_or(Next::Done)
}

async fn player(receiver: Receiver, room: i64, talk: i64) {
  loop {
    match next(&receiver, room, talk) {
      Next::Play(line, stopped) => {
        voice::play(&receiver, room, &line, stopped).await;

        receiver.group_talks().with(room, |group| group.air.playing = None);
      }
      Next::Wait => tokio::time::sleep(Duration::from_millis(policy().turn_look_ms)).await,
      Next::Done => return,
    }
  }
}

/// The first sound of the line playing went out at `at`, which counts it among those heard the first time.
pub(super) fn sounding(receiver: &Receiver, room: i64, at: i64) {
  receiver.group_talks().with(room, |group| {
    let Some(playing) = group.air.playing.as_mut() else { return };
    let first = playing.since.replace(at).is_none();

    playing.made_way = false;
    group.air.run += u32::from(first);
  });
}

/// The line playing gave way to a person: it stays the one playing, with nothing of it heard.
pub(super) fn made_way(receiver: &Receiver, room: i64) {
  receiver.group_talks().with(room, |group| {
    if let Some(playing) = group.air.playing.as_mut() {
      playing.made_way = true;
    }
  });
}

/// The line a person spoke over, stopped for everyone, whichever server plays it.
pub fn cut(receiver: &Receiver, room: i64, span: (i64, i64)) -> Option<live::Cut> {
  cut_here(receiver, room, span).or_else(|| mesh::cut(receiver, room, span))
}

/// This server's line a person spoke over, stopped: the one sounding when they began, and how far it was.
pub(super) fn cut_here(receiver: &Receiver, room: i64, (began, ended): (i64, i64)) -> Option<live::Cut> {
  let cut = receiver.group_talks().with(room, |group| {
    let playing = group.air.playing.as_ref()?;
    let since = playing.since.filter(|&since| since <= ended)?;

    let _ = playing.stop.send(true);
    let heard_ms = if playing.made_way { 0 } else { (began - since).max(0) };

    Some((
      playing.seat,
      live::Cut {
        message_id: playing.message,
        seconds: heard_ms as f64 / 1000.0,
      },
    ))
  });
  let (seat, cut) = cut.flatten()?;

  sound::purge(receiver, room, seat);
  talk_lane::stop_spoken_over(receiver, room, cut.message_id);

  Some(cut)
}

/// `agent`'s lines taken off the air, as its seat was muted or given up.
pub fn silence(receiver: &Receiver, room: i64, agent: &str) {
  let silenced = receiver.group_talks().with(room, |group| {
    let seat = group.state.supervisor(agent)?.id;
    let mut messages = Vec::new();

    group.air.waiting.retain(|line| {
      let kept = line.seat != seat;

      if !kept {
        messages.push(line.message);
      }

      kept
    });

    if let Some(playing) = group.air.playing.as_ref().filter(|playing| playing.seat == seat) {
      let _ = playing.stop.send(true);
      messages.push(playing.message);
    }

    Some((seat, messages))
  });
  let Some((seat, messages)) = silenced.flatten() else { return };

  sound::purge(receiver, room, seat);

  for message in messages {
    talk_lane::stop_spoken_over(receiver, room, message);
  }
}
