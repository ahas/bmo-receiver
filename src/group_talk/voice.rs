//! A supervisor's line played to the talk as the voice engine makes it, at the pace it is said.

use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use receiver_policy::chat_round::{CHAT_ROUND, GroupLane};
use receiver_ports::speech::Coming;
use serde_json::json;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::{mpsc as tokio_mpsc, watch};
use tokio::time::Instant;

use super::heard::Telling;
use super::turns::{self, Line};
use super::{decode, mesh, sound};
use crate::chat::live;
use crate::chat::spoken::SPEECH;
use crate::chat::voice_faults::{self, Faulted, Gap};
use crate::receiver::Receiver;
use crate::{Fault, now_ms};

fn policy() -> &'static GroupLane {
  &CHAT_ROUND.group_lane
}

// How many samples `millis` of sound at `rate` are.
fn span(rate: u32, millis: u64) -> usize {
  (u64::from(rate) * millis / 1000) as usize
}

// The pieces the engine sends, read as one stream by the thread that decodes them.
struct Pieces {
  from: mpsc::Receiver<Result<Vec<u8>, String>>,
  piece: Vec<u8>,
  read: usize,
}

impl Read for Pieces {
  fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
    while self.read == self.piece.len() {
      match self.from.recv() {
        Ok(Ok(piece)) => (self.piece, self.read) = (piece, 0),
        Ok(Err(why)) => return Err(io::Error::other(why)),
        Err(mpsc::RecvError) => return Ok(0),
      }
    }

    let size = into.len().min(self.piece.len() - self.read);

    into[..size].copy_from_slice(&self.piece[self.read..self.read + size]);
    self.read += size;

    Ok(size)
  }
}

// How many bytes of the speech had come, by when each of its pieces did.
type Arrivals = Arc<Mutex<Vec<(u64, Instant)>>>;

struct Decoded {
  // The samples, their rate with each.
  samples: tokio_mpsc::UnboundedReceiver<(u32, Vec<i16>)>,
  // Whether they stopped short of the speech.
  cut: Arc<AtomicBool>,
  arrivals: Arrivals,
}

// How long the piece after the byte `from` was waited for behind the one before it.
fn waited_ms(arrivals: &Arrivals, from: u64) -> Option<u64> {
  let pieces = arrivals.lock().unwrap_or_else(PoisonError::into_inner);
  let after = pieces.get(pieces.partition_point(|&(end, _)| end <= from))?.1;
  let before = pieces.get(pieces.partition_point(|&(end, _)| end < from))?.1;

  Some(after.duration_since(before).as_millis() as u64)
}

// The speech as it is decoded.
fn decoded(room: i64, coming: Coming) -> Decoded {
  let (out, samples) = tokio_mpsc::unbounded_channel();
  let cut = Arc::new(AtomicBool::new(false));
  let short = cut.clone();
  let (pieces, from) = mpsc::channel();
  let Coming { kind, mut chunks } = coming;
  let arrivals = Arrivals::default();
  let noted = arrivals.clone();

  tokio::spawn(async move {
    let mut bytes = 0;

    while let Some(chunk) = chunks.recv().await {
      if let Ok(piece) = &chunk {
        bytes += piece.len() as u64;
        noted.lock().unwrap_or_else(PoisonError::into_inner).push((bytes, Instant::now()));
      }

      if pieces.send(chunk).is_err() {
        break;
      }
    }
  });
  tokio::task::spawn_blocking(move || {
    let source = Pieces {
      from,
      piece: Vec::new(),
      read: 0,
    };

    if let Err(why) = decode::decode(&kind, source, |rate, samples| out.send((rate, samples)).is_ok()) {
      eprintln!("chat {room}: a supervisor's speech was not heard whole: {why}");
      // Before the samples' channel closes, so their end is never read as the speech's.
      short.store(true, Ordering::Release);
    }
  });

  Decoded {
    samples,
    cut,
    arrivals,
  }
}

// The sound of the speech once any of it stands; none where it ends without one.
pub(crate) async fn coming(receiver: &Receiver, room: i64, briefing: i64) -> Option<Coming> {
  let engine = receiver.units().speech_engine().await?;
  let began = Instant::now();

  loop {
    let standing = match engine.briefing(briefing).await {
      Ok(standing) => standing,
      Err(why) => {
        eprintln!("chat {room}: speech {briefing} could not be read: {why}");
        return None;
      }
    };

    match standing.state.as_str() {
      "failed" | "stopped" => return None,
      state if state == "done" || standing.sound_bytes.is_some_and(|bytes| bytes > 0) => {
        match engine.sound_coming(briefing).await {
          Ok(coming) => return Some(coming),
          Err(why) => eprintln!("chat {room}: the sound of speech {briefing} was not opened: {why}"),
        }
      }
      _ => {}
    }

    if began.elapsed() >= receiver.speech_within() {
      eprintln!("chat {room}: speech {briefing} made no sound in time");
      return None;
    }

    tokio::time::sleep(Duration::from_millis(policy().made_look_ms)).await;
  }
}

// How loud a line is against its own: low while a person is heard and over the short gaps of their speech.
struct Volume {
  gain: f32,
  held_ms: u64,
}

impl Default for Volume {
  fn default() -> Self {
    Volume {
      gain: 1.0,
      held_ms: 0,
    }
  }
}

impl Volume {
  // The next frame set to it, a change run evenly across the frame.
  fn set(&mut self, frame: &mut [i16], speaks: bool) {
    self.held_ms = if speaks {
      policy().duck_hold_ms
    } else {
      self.held_ms.saturating_sub(policy().frame_ms)
    };

    let to = if speaks || self.held_ms > 0 { policy().duck_gain } else { 1.0 };
    let step = (to - self.gain) / frame.len().max(1) as f32;

    for (at, sample) in frame.iter_mut().enumerate() {
      *sample = (f32::from(*sample) * (self.gain + step * (at + 1) as f32)).round() as i16;
    }

    self.gain = to;
  }
}

// How long `samples` of sound at `rate` last, 0 where none has come to give a rate.
fn lasts(samples: u64, rate: u32) -> u64 {
  samples * 1_000 / u64::from(rate.max(1))
}

// How far a line has sounded and how long it is, and what the seats here were last told of it.
#[derive(Default)]
struct Progress {
  // The samples that have gone out since the line last began.
  sent: u64,
  told: Option<(u64, Option<u64>)>,
}

impl Progress {
  // The milliseconds gone out, and the line's whole length once all of it has come without a failure.
  fn reach(&self, frames: &Frames) -> (u64, Option<u64>) {
    (lasts(self.sent, frames.rate), frames.whole_ms().filter(|_| !frames.cut()))
  }

  // The seats here told as it begins, each second of its sound and when its length is known; the other servers'
  // share kept to whole seconds.
  fn tell(&mut self, receiver: &Receiver, room: i64, line: &Line, frames: &Frames) {
    let (at_ms, of_ms) = self.reach(frames);

    if self.told.is_none_or(|(at, of)| at_ms >= at + 1_000 || of_ms != of) {
      tell(receiver, room, line, true, (at_ms, of_ms), None);
      self.told = Some((at_ms, of_ms));
    }

    let at_ms = at_ms / 1_000 * 1_000;
    let sounded = mesh::Sounded {
      seat: line.seat,
      line: line.message,
      at_ms,
      of_ms,
    };

    mesh::sounded(receiver, room, sounded);
  }
}

/// A speech cut into frames as it comes, each at the moment it is due to be said.
pub(crate) struct Frames {
  samples: tokio_mpsc::UnboundedReceiver<(u32, Vec<i16>)>,
  cut: Arc<AtomicBool>,
  held: Vec<i16>,
  rate: u32,
  // The samples that have come, and whether no more will.
  received: u64,
  ended: bool,
  // The seconds left out at its start, and the samples of them still to come.
  from: f64,
  skipped: Option<usize>,
  // How much stands before the first frame goes, and before the next one now, never less than that frame.
  first: u64,
  gather: u64,
  due: Option<Instant>,
  // How far ahead of the time it is said the sound goes out, which the listener holds while more is waited for.
  lead: Duration,
  // The samples gone out since the speech last began.
  sent: u64,
  arrivals: Arrivals,
  starved: Option<Starved>,
  dry: Option<Gap>,
}

// The sound as it stood as the listener was left with nothing of it.
struct Starved {
  since: Instant,
  at_ms: u64,
  bytes: u64,
  received: u64,
}

impl Frames {
  /// `first` milliseconds of it stand before the first frame goes, and the frames go out `lead` milliseconds
  /// ahead of the time they are said.
  pub(crate) fn new(room: i64, speech: Coming, from: f64, first: u64, lead: u64) -> Self {
    let Decoded {
      samples,
      cut,
      arrivals,
    } = decoded(room, speech);

    Self {
      samples,
      cut,
      held: Vec::new(),
      rate: 0,
      received: 0,
      ended: false,
      from,
      skipped: None,
      first,
      gather: first,
      due: None,
      lead: Duration::from_millis(lead),
      sent: 0,
      arrivals,
      starved: None,
      dry: None,
    }
  }

  /// Whether the speech, not over, has no whole frame to go on with once the one going out has; waits until then.
  pub(crate) async fn ran_short(&mut self) -> bool {
    let Some(due) = self.due else { return false };

    tokio::time::sleep_until(due).await;

    !self.drain() && self.held.len() < span(self.rate, policy().frame_ms)
  }

  // Holds what has come meanwhile, and answers whether there is no more to come.
  fn drain(&mut self) -> bool {
    self.ended = loop {
      match self.samples.try_recv() {
        Ok(more) => self.hold(more),
        Err(why) => break why == TryRecvError::Disconnected,
      }
    };

    self.ended
  }

  /// Waits until a frame can go; false once the speech is over.
  pub(crate) async fn gathered(&mut self) -> bool {
    if let Some(due) = self.due {
      tokio::time::sleep_until(due).await;
    }

    self.drain();

    if let Some(due) = self.due {
      self.outlast(due + self.lead).await;
    }

    while !self.ended
      && (self.rate == 0 || self.held.len() < span(self.rate, self.gather.max(policy().frame_ms)))
    {
      match self.samples.recv().await {
        Some(more) => self.hold(more),
        None => self.ended = true,
      }
    }

    if !self.held.is_empty() {
      self.gather = 0;
    }

    self.note_dry();

    !self.held.is_empty()
  }

  // Waits for a frame as long as the listener has sound left, up to `empty_at`; past that the sound being made has
  // run out, so a little is gathered again rather than sent in scraps.
  async fn outlast(&mut self, empty_at: Instant) {
    while !self.ended && self.held.len() < span(self.rate, policy().frame_ms) {
      match tokio::time::timeout_at(empty_at, self.samples.recv()).await {
        Ok(Some(more)) => self.hold(more),
        Ok(None) => self.ended = true,
        Err(_) => {
          self.gather = policy().gather_again_ms;
          self.starved = Some(Starved {
            since: empty_at,
            at_ms: (self.from * 1_000.0) as u64 + lasts(self.sent, self.rate),
            bytes: self
              .arrivals
              .lock()
              .unwrap_or_else(PoisonError::into_inner)
              .last()
              .map_or(0, |last| last.0),
            received: self.received,
          });

          return;
        }
      }
    }
  }

  // A gap the speech went on after; one it only ended in is none.
  fn note_dry(&mut self) {
    let Some(starved) = self.starved.take() else { return };

    if self.received > starved.received {
      self.dry = Some(Gap {
        at_ms: starved.at_ms,
        gap_ms: starved.since.elapsed().as_millis() as u64,
        bytes: Some(starved.bytes),
        wait_ms: waited_ms(&self.arrivals, starved.bytes),
      });
    }
  }

  /// The gap the listener was last left in, told once.
  pub(crate) fn take_dry(&mut self) -> Option<Gap> {
    self.dry.take()
  }

  /// The next frame and its rate once it is due, the one after it `pace` later. The last may be short.
  pub(crate) async fn frame(&mut self, pace: Duration) -> (u32, Vec<i16>) {
    // A speech slower than it is said starts its pace again rather than rushing what was late, past what fills
    // the listener's lead again.
    let late = Duration::from_millis(policy().late_ms).max(self.lead);
    let due = self
      .due
      .map_or_else(|| Instant::now() - self.lead, |due| due.max(Instant::now() - late));

    tokio::time::sleep_until(due).await;

    let size = span(self.rate, policy().frame_ms).min(self.held.len());

    self.due = Some(due + pace);

    self.sent += size as u64;

    (self.rate, self.held.drain(..size).collect())
  }

  /// `said` taken back to be said again, the speech beginning anew from it as a line does.
  pub(crate) fn again(&mut self, said: Vec<i16>) {
    self.held.splice(0..0, said);
    self.gather = self.first;
    self.due = None;
    self.sent = 0;
  }

  /// How long the whole speech runs, once all of it has come.
  pub(crate) fn whole_ms(&self) -> Option<u64> {
    (self.ended && self.rate > 0).then(|| lasts(self.received, self.rate))
  }

  /// Whether the speech stopped short of its end; settled once `gathered` answered false.
  pub(crate) fn cut(&self) -> bool {
    self.cut.load(Ordering::Acquire)
  }

  /// Whether all of the speech came and every frame of it was taken.
  pub(crate) fn said_whole(&self) -> bool {
    self.ended && self.held.is_empty() && !self.cut()
  }

  fn hold(&mut self, (rate, more): (u32, Vec<i16>)) {
    self.rate = rate;
    self.received += more.len() as u64;

    let left = self.skipped.get_or_insert_with(|| (self.from * f64::from(rate)) as usize);
    let dropped = (*left).min(more.len());

    *left -= dropped;
    self.held.extend_from_slice(&more[dropped..]);
  }
}

// The gap kept in the talk's traces, apart from the sound so nothing waits on it.
fn keep_dry(receiver: &Receiver, room: i64, line: &Line, gap: Gap) {
  let Some(talk) = receiver.group_talks().with(room, |group| super::group_name(room, group.state.id))
  else {
    return;
  };
  let (receiver, message, briefing) = (receiver.clone(), line.message, line.briefing);

  tokio::spawn(async move {
    let fault = Faulted {
      room,
      talk: &talk,
      message: Some(message),
      briefing: Some(briefing),
      code: "dry",
      gap: Some(gap),
    };

    if let Err(why) = voice_faults::keep(&receiver, fault).await {
      eprintln!("chat {room}: a gap in a line's sound was not kept: {}", why.detail);
    }
  });
}

/// The line heard by the talk until it ends or `stopped` says otherwise.
pub(super) async fn play(receiver: &Receiver, room: i64, line: &Line, mut stopped: watch::Receiver<bool>) {
  let speech = tokio::select! {
    speech = coming(receiver, room, line.briefing) => speech,
    _ = stopped.changed() => None,
  };
  let Some(speech) = speech else { return };
  let spoken = spoken_words(receiver, line).await;
  let mut frames = Frames::new(room, speech, 0.0, policy().gather_first_ms, 0);
  // The line's first moments as they went out, to be said again where it has to give way.
  let mut opening: Vec<i16> = Vec::new();
  // A line gives way once, so that its own voice heard back cannot keep it from ever being said.
  let mut gave_way = false;
  let mut volume = Volume::default();
  let mut since = None;
  let mut heard = Progress::default();
  let mut ear = Telling::new(receiver, room, line.briefing);

  loop {
    let short = tokio::select! {
      short = frames.ran_short() => short,
      _ = stopped.changed() => break,
    };

    if short {
      ear.paused();
    }

    let more = tokio::select! {
      more = frames.gathered() => more,
      _ = stopped.changed() => break,
    };

    if !more {
      break;
    }

    if let Some(gap) = frames.take_dry() {
      keep_dry(receiver, room, line, gap);
    }

    if since.is_none() {
      // A person may have begun while the sound was waited for.
      while turns::person_speaks(receiver, room) {
        tokio::select! {
          () = tokio::time::sleep(Duration::from_millis(policy().made_look_ms)) => {}
          _ = stopped.changed() => return,
        }
      }
    }

    let (rate, mut sent) = tokio::select! {
      frame = frames.frame(receiver.sound_pace()) => frame,
      _ = stopped.changed() => break,
    };
    let speaks = turns::person_speaks(receiver, room);
    let opens = !gave_way && opening.len() < span(rate, policy().yield_ms);

    // Nobody was heard as it began, and a person is told of only after they began: their speech met its start.
    if opens && speaks && since.is_some() {
      let mut said = std::mem::take(&mut opening);

      said.append(&mut sent);
      frames.again(said);
      gave_way = true;
      since = None;
      volume = Volume::default();
      ear.paused();
      turns::made_way(receiver, room);
      sound::purge(receiver, room, line.seat);
      tell(receiver, room, line, false, heard.reach(&frames), Some(false));
      mesh::gave_way(receiver, room, line.seat, line.message);
      (heard.sent, heard.told) = (0, None);
      continue;
    }

    let size = sent.len();
    let now = now_ms();

    if opens {
      opening.extend_from_slice(&sent);
    }

    volume.set(&mut sent, speaks);

    let bytes: Vec<u8> = sent.into_iter().flat_map(i16::to_le_bytes).collect();

    if since.is_none() {
      since = Some(now);
      turns::sounding(receiver, room, now);

      keep_time(receiver, room, line, now, gave_way).await;
      mesh::sounding(receiver, room, line.seat, line.message, &spoken);
    }

    heard.tell(receiver, room, line, &frames);
    ear.playing(lasts(heard.sent, rate), lasts(heard.sent + size as u64, rate));
    heard.sent += size as u64;

    receiver.group_talks().with(room, |group| {
      group.echoes.line(
        line.message,
        (line.seat, &line.words),
        &spoken,
        since.unwrap_or(now),
        now + policy().frame_ms as i64,
      );
      group.air.sent(lasts(size as u64, rate) as i64);

      if let Some(whole) = frames.whole_ms() {
        group.air.whole(whole);
      }

      if frames.said_whole() {
        group.air.all_sent();
      }
    });
    sound::spread(receiver, room, line.seat, rate, &bytes, false);
  }

  let whole = frames.said_whole();

  if since.is_some() {
    sound::finished(receiver, room, line.seat);
    tell(receiver, room, line, false, heard.reach(&frames), Some(whole));
  }

  // The other servers hold a line that gave way as playing until they are told it is over.
  if since.is_some() || gave_way {
    mesh::silenced(receiver, room, line.seat, line.message, whole);
  }
}

/// How long the speech of the line `message` runs, none where no speech of it was made whole.
pub async fn speech_length(receiver: &Receiver, room: i64, message: i64) -> Option<u64> {
  let engine = receiver.units().speech_engine().await?;
  let speeches = engine.of_line(room, message, SPEECH).await.ok()?;
  let done = speeches.iter().find(|speech| speech.state == "done")?;
  let mut samples = decoded(room, engine.sound_coming(done.id).await.ok()?).samples;
  let (mut count, mut rate) = (0, 0);

  while let Some((came_rate, came)) = samples.recv().await {
    rate = came_rate;
    count += came.len() as u64;
  }

  (rate > 0).then(|| count * 1_000 / u64::from(rate))
}

// The seats here told whose sound starts, goes on or stops, and how far it has.
fn tell(
  receiver: &Receiver,
  room: i64,
  line: &Line,
  on: bool,
  reach: (u64, Option<u64>),
  whole: Option<bool>,
) {
  sound::tell(receiver, room, &sound::line_note(line.seat, Some(line.message), on, Some(reach), whole));
}

// What the voice says of the line, which a microphone hears.
async fn spoken_words(receiver: &Receiver, line: &Line) -> String {
  let standing = match receiver.units().speech_engine().await {
    Some(engine) => engine.briefing(line.briefing).await.ok(),
    None => None,
  };

  standing
    .and_then(|standing| standing.spoken)
    .map_or_else(|| line.words.clone(), |spoken| format!("{} {spoken}", line.words))
}

// The line timed by when it was heard, again where it is said again.
async fn keep_time(receiver: &Receiver, room: i64, line: &Line, at: i64, again: bool) {
  let kept = match again {
    true => retimed(receiver, room, line, at).await,
    false => timed(receiver, room, line, at).await,
  };

  if let Err(why) = kept {
    eprintln!("chat {room}: when a line was heard was not kept: {}", why.detail);
  }
}

async fn timed(receiver: &Receiver, room: i64, line: &Line, at: i64) -> Result<(), Fault> {
  let found = live::said_line(receiver.db(), room, line.message, &line.agent).await?;

  if let Some(sent) = found.map(|found| found.sent_at) {
    live::keep_said(receiver.db(), room, line.message, at, &json!({ "spokeAt": sent })).await?;
    receiver.news().publish(&crate::events::message_changed(room, line.message));
  }

  Ok(())
}

async fn retimed(receiver: &Receiver, room: i64, line: &Line, at: i64) -> Result<(), Fault> {
  live::retime_said(receiver.db(), room, line.message, at).await?;
  receiver.news().publish(&crate::events::message_changed(room, line.message));

  Ok(())
}
