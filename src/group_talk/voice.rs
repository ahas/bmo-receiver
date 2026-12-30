//! A supervisor's line played to the talk as the voice engine makes it, at the pace it is said.

use std::io::{self, Read};
use std::sync::mpsc;

use receiver_policy::chat_round::{CHAT_ROUND, GroupLane};
use receiver_ports::speech::Coming;
use serde_json::json;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::sync::{mpsc as tokio_mpsc, watch};
use tokio::time::Instant;

use super::turns::{self, Line};
use super::{decode, mesh, sound};
use crate::chat::live;
use crate::chat::spoken::SPEECH;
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

// The samples of the speech as they are decoded, their rate with each.
fn decoded(room: i64, coming: Coming) -> tokio_mpsc::UnboundedReceiver<(u32, Vec<i16>)> {
  let (out, samples) = tokio_mpsc::unbounded_channel();
  let (pieces, from) = mpsc::channel();
  let Coming { kind, mut chunks } = coming;

  tokio::spawn(async move {
    while let Some(chunk) = chunks.recv().await {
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
    }
  });

  samples
}

// The sound of the speech once any of it stands; none where it ends without one.
async fn coming(receiver: &Receiver, room: i64, briefing: i64) -> Option<Coming> {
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

    tokio::time::sleep(receiver.sound_pace()).await;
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

/// The line heard by the talk until it ends or `stopped` says otherwise.
pub(super) async fn play(receiver: &Receiver, room: i64, line: &Line, mut stopped: watch::Receiver<bool>) {
  let speech = tokio::select! {
    speech = coming(receiver, room, line.briefing) => speech,
    _ = stopped.changed() => None,
  };
  let Some(speech) = speech else { return };
  let spoken = spoken_words(receiver, line).await;
  let mut samples = decoded(room, speech);
  let mut held: Vec<i16> = Vec::new();
  // The line's first moments as they went out, to be said again where it has to give way.
  let mut opening: Vec<i16> = Vec::new();
  // A line gives way once, so that its own voice heard back cannot keep it from ever being said.
  let mut gave_way = false;
  let mut volume = Volume::default();
  let mut since = None;
  let mut due = Instant::now();
  let mut rate = 0;
  // The samples of the line that have come.
  let mut received = 0;
  // How much must stand before the next frame goes out, never less than that frame.
  let mut gather = policy().gather_first_ms;

  'line: loop {
    if since.is_some() {
      tokio::select! {
        () = tokio::time::sleep_until(due) => {}
        _ = stopped.changed() => break,
      }
    }

    // What has come meanwhile, and whether there is no more to come.
    let mut ended = loop {
      match samples.try_recv() {
        Ok((came_rate, mut more)) => {
          rate = came_rate;
          received += more.len();
          held.append(&mut more);
        }
        Err(why) => break why == TryRecvError::Disconnected,
      }
    };

    // The sound being made has run out, so a little is gathered again rather than sent in scraps.
    if since.is_some() && held.len() < span(rate, policy().frame_ms) {
      gather = policy().gather_again_ms;
    }

    while !ended && (rate == 0 || held.len() < span(rate, gather.max(policy().frame_ms))) {
      let came = tokio::select! {
        came = samples.recv() => came,
        _ = stopped.changed() => break 'line,
      };

      match came {
        Some((came_rate, mut more)) => {
          rate = came_rate;
          received += more.len();
          held.append(&mut more);
        }
        None => ended = true,
      }
    }

    if held.is_empty() {
      break;
    }

    gather = 0;

    if since.is_none() {
      // A person may have begun while the sound was waited for.
      while turns::person_speaks(receiver, room) {
        tokio::select! {
          () = tokio::time::sleep(receiver.sound_pace()) => {}
          _ = stopped.changed() => break 'line,
        }
      }

      due = Instant::now();
    }

    // A speech slower than it is said starts its pace again rather than rushing what was late.
    due = due.max(Instant::now() - receiver.sound_pace());

    tokio::select! {
      () = tokio::time::sleep_until(due) => {}
      _ = stopped.changed() => break,
    }

    let speaks = turns::person_speaks(receiver, room);
    let opens = !gave_way && opening.len() < span(rate, policy().yield_ms);

    // Nobody was heard as it began, and a person is told of only after they began: their speech met its start.
    if opens && speaks && since.is_some() {
      held.splice(0..0, opening.drain(..));
      gave_way = true;
      since = None;
      // It begins again as a line does.
      gather = policy().gather_first_ms;
      volume = Volume::default();
      turns::made_way(receiver, room);
      sound::purge(receiver, room, line.seat);
      tell(receiver, room, line, false);
      mesh::gave_way(receiver, room, line.seat, line.message);
      continue;
    }

    let size = span(rate, policy().frame_ms).min(held.len());
    let mut sent: Vec<i16> = held.drain(..size).collect();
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
      tell(receiver, room, line, true);
      mesh::sounding(receiver, room, line.seat, line.message, &spoken, true);
    }

    receiver.group_talks().with(room, |group| {
      group.echoes.line(
        line.message,
        (line.seat, &line.words),
        &spoken,
        since.unwrap_or(now),
        now + policy().frame_ms as i64,
      );
      group.air.sent((size * 1000 / rate as usize) as i64);

      if ended {
        group.air.whole(received as u64 * 1_000 / u64::from(rate));
      }
    });
    sound::spread(receiver, room, line.seat, rate, &bytes, false);
    due += receiver.sound_pace();
  }

  if since.is_some() {
    tell(receiver, room, line, false);
  }

  // The other servers hold a line that gave way as playing until they are told it is over.
  if since.is_some() || gave_way {
    mesh::sounding(receiver, room, line.seat, line.message, "", false);
  }
}

/// How long the speech of the line `message` runs, none where no speech of it was made whole.
pub async fn speech_length(receiver: &Receiver, room: i64, message: i64) -> Option<u64> {
  let engine = receiver.units().speech_engine().await?;
  let speeches = engine.of_line(room, message, SPEECH).await.ok()?;
  let done = speeches.iter().find(|speech| speech.state == "done")?;
  let mut samples = decoded(room, engine.sound_coming(done.id).await.ok()?);
  let (mut count, mut rate) = (0, 0);

  while let Some((came_rate, came)) = samples.recv().await {
    rate = came_rate;
    count += came.len() as u64;
  }

  (rate > 0).then(|| count * 1_000 / u64::from(rate))
}

// The seats here told whose sound starts or stops.
fn tell(receiver: &Receiver, room: i64, line: &Line, on: bool) {
  sound::tell(receiver, room, &json!({ "seat": line.seat, "messageId": line.message, "on": on }));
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
