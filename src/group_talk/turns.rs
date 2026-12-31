//! The supervisors' voices, one at a time in the order they were called: none begins while a person is being
//! heard, and only so many follow one another before a person speaks.

use std::collections::HashMap;
use std::time::Duration;

use receiver_policy::chat_round::{CHAT_ROUND, GroupLane};
use tokio::sync::watch;

use super::Group;
use super::{sound, talk_name, voice};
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
  // The line itself, to wait again where its supervisor was stopped as it began.
  line: Line,
  // When its latest first sound went out, none before.
  since: Option<i64>,
  // Whether it has given way to a person and waits to be said again, so that nothing of it counts as heard.
  made_way: bool,
  // How much of its sound has gone out since it last began.
  sent_ms: i64,
  // How long the whole line runs, once all of its sound has come.
  length_ms: Option<u64>,
  // No sound of it is left to go out.
  all_sent: bool,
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

  /// `millis` more of the line playing went out.
  pub(super) fn sent(&mut self, millis: i64) {
    if let Some(playing) = self.playing.as_mut() {
      playing.sent_ms += millis;
    }
  }

  /// The lines of the supervisor on `seat` taken out of those waiting.
  fn withdraw(&mut self, seat: u32) -> Vec<Line> {
    let (mine, others) = std::mem::take(&mut self.waiting).into_iter().partition(|line| line.seat == seat);

    self.waiting = others;
    mine
  }

  /// All of the playing line's sound has come, `length_ms` long.
  pub(super) fn whole(&mut self, length_ms: u64) {
    if let Some(playing) = &mut self.playing {
      playing.length_ms = Some(length_ms);
    }
  }

  /// The line of this server that waits to be said again.
  pub(super) fn given_way(&self) -> Option<i64> {
    self.playing.as_ref().filter(|playing| playing.made_way).map(|playing| playing.message)
  }

  /// The line of this server begun by `by` with sound of it yet to go out, though none may be going out now.
  pub(super) fn still_said(&self, by: i64) -> Option<i64> {
    let playing = self.playing.as_ref().filter(|playing| !playing.all_sent)?;

    playing.since.filter(|since| *since <= by).map(|_| playing.message)
  }

  /// The last of the playing line's sound has gone out.
  pub(super) fn all_sent(&mut self) {
    if let Some(playing) = &mut self.playing {
      playing.all_sent = true;
    }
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

    let line = Line {
      seat,
      agent: agent.to_owned(),
      briefing,
      message,
      words: words.to_owned(),
      order,
    };
    let line = group.words.unless_cut(agent, line)?;

    Some(waits(group, vec![line]))
  });

  if let Some(Some((true, talk))) = starts {
    tokio::spawn(player(receiver.clone(), room, talk));
  }
}

// `lines` set to wait, answered with whether a player is to be started for them, and in which talk.
fn waits(group: &mut Group, lines: Vec<Line>) -> (bool, i64) {
  group.air.waiting.extend(lines);

  (!std::mem::replace(&mut group.air.player, true), group.state.id)
}

/// The lines taken off a stopped supervisor put back to wait, as its turn did not reach it.
pub(super) fn heard_after_all(receiver: &Receiver, room: i64, agent: &str) {
  let lines = receiver.group_talks().with(room, |group| group.words.let_go(agent));

  wait_again(receiver, room, lines.unwrap_or_default());
}

fn wait_again(receiver: &Receiver, room: i64, lines: Vec<Line>) {
  if lines.is_empty() {
    return;
  }

  let starts = receiver.group_talks().with(room, |group| waits(group, lines));

  if let Some((true, talk)) = starts {
    tokio::spawn(player(receiver.clone(), room, talk));
  }
}

/// A line of this server's cut, with what placing the cut in its words takes.
pub(super) struct CutLine {
  cut: live::Cut,
  words: String,
  length_ms: Option<u64>,
}

/// `agent` of this server stopped: its line `of` cut where it still plays, and those it had waiting held with the
/// record of the cut. The line is answered as cut.
pub(super) async fn stop(
  receiver: &Receiver,
  room: i64,
  agent: &str,
  of: i64,
  span: (i64, i64),
) -> Option<live::Cut> {
  // Held in one step and before the cut, so that the player finds none of them as the cut ends the line.
  let held = receiver.group_talks().with(room, |group| {
    let seat = group.state.supervisor(agent)?.id;
    let lines = group.air.withdraw(seat);

    Some((seat, group.words.hold(agent, lines)))
  });
  let (seat, stop) = held.flatten()?;
  let heard = cut_here(receiver, room, Some(of), span);
  // Where the line spoken over had ended, the next of its lines may have begun.
  let begun = receiver.group_talks().with(room, |group| {
    let playing = group.air.playing.as_ref().filter(|playing| heard.is_none() && playing.seat == seat)?;
    let _ = playing.stop.send(true);

    Some(playing.line.clone())
  });
  let begun = begun.flatten();

  if begun.is_some() {
    sound::purge(receiver, room, seat);
  }

  // Held at once with its seconds, then placed in the words, which reads the store outside the lock.
  let unplaced = heard.as_ref().map(|line| (line.cut.clone(), line.words.clone()));

  receiver.group_talks().with(room, |group| group.words.cut_off(agent, unplaced, begun));

  tokio::spawn({
    let (receiver, agent) = (receiver.clone(), agent.to_owned());

    async move {
      tokio::time::sleep(Duration::from_millis(policy().stopped_hold_ms)).await;

      let lines = receiver.group_talks().with(room, |group| group.words.unhanded(&agent, stop));

      wait_again(&receiver, room, lines.unwrap_or_default());
    }
  });

  let line = heard?;
  let cut = live::placed(receiver.db(), room, line.cut, &line.words, line.length_ms).await;
  let placed = (cut.clone(), line.words);

  receiver
    .group_talks()
    .with(room, |group| group.words.cut_off(agent, Some(placed), None));

  Some(cut)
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
      line: line.clone(),
      since: None,
      made_way: false,
      sent_ms: 0,
      length_ms: None,
      all_sent: false,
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
    playing.sent_ms = 0;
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

/// This server's line a person spoke over, stopped, and how far it was heard: the line `of`, or with none named the
/// one sounding when they began.
pub(super) fn cut_here(
  receiver: &Receiver,
  room: i64,
  of: Option<i64>,
  (began, ended): (i64, i64),
) -> Option<CutLine> {
  let cut = receiver.group_talks().with(room, |group| {
    let playing = group.air.playing.as_ref()?;
    let meant = |since: i64| match of {
      Some(message) => playing.message == message,
      None => since <= ended,
    };
    let since = playing.since.filter(|&since| meant(since))?;

    let _ = playing.stop.send(true);
    let heard_ms = if playing.made_way { 0 } else { (began - since).clamp(0, playing.sent_ms) };

    Some((
      playing.seat,
      CutLine {
        cut: live::Cut {
          message_id: playing.message,
          seconds: heard_ms as f64 / 1000.0,
          at: None,
        },
        words: playing.line.words.clone(),
        length_ms: playing.length_ms,
      },
    ))
  });
  let (seat, cut) = cut.flatten()?;

  sound::purge(receiver, room, seat);
  talk_lane::stop_spoken_over(receiver, room, cut.cut.message_id);

  Some(cut)
}

/// `agent`'s lines taken off the air, as its seat was muted or given up.
pub fn silence(receiver: &Receiver, room: i64, agent: &str) {
  let silenced = receiver.group_talks().with(room, |group| {
    let seat = group.state.supervisor(agent)?.id;
    let mut messages: Vec<i64> = group.words.let_go(agent).into_iter().map(|line| line.message).collect();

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
