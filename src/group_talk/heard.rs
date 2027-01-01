//! Where a line of a talk of several is heard, told to the voice engine (its `docs/boundary-api.md`, 「Where a
//! talk is heard」) apart from the sound, which never waits on it.

use receiver_ports::speech::HeardPhase;
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::receiver::Receiver;

// How much of a line's sound goes out between two words that it is playing.
const AGAIN_MS: u64 = 1_000;

/// One line's words to the engine, sent in order. Dropped, it says the line ended where anything was said of it.
pub(super) struct Telling {
  words: mpsc::UnboundedSender<(HeardPhase, u64, Instant)>,
  /// The phase last said and the place it was said at.
  said: Option<(HeardPhase, u64)>,
  /// How far the line's sound has gone out.
  reached: u64,
}

impl Telling {
  pub(super) fn new(receiver: &Receiver, room: i64, briefing: i64) -> Self {
    let (words, mut said) = mpsc::unbounded_channel::<(HeardPhase, u64, Instant)>();
    let receiver = receiver.clone();

    tokio::spawn(async move {
      while let Some((phase, place_ms, at)) = said.recv().await {
        let Some(engine) = receiver.units().speech_engine().await else { continue };
        let ago_ms = at.elapsed().as_millis() as u64;

        if let Err(why) = engine.heard(briefing, phase, place_ms as i64, ago_ms).await {
          eprintln!("chat {room}: where speech {briefing} is heard was not told: {why}");

          // The engine refuses the line itself, which no later word changes.
          if why.code() == Some("conflict") {
            return;
          }
        }
      }
    });

    Self {
      words,
      said: None,
      reached: 0,
    }
  }

  /// The sound from `place_ms` to `reached` goes out now.
  pub(super) fn playing(&mut self, place_ms: u64, reached: u64) {
    self.reached = reached;

    let goes_on = |(phase, at): (HeardPhase, u64)| phase == HeardPhase::Playing && place_ms < at + AGAIN_MS;

    if !self.said.is_some_and(goes_on) {
      self.say(HeardPhase::Playing, place_ms);
    }
  }

  /// No more of the line goes out for now.
  pub(super) fn paused(&mut self) {
    if self.said.is_some_and(|(phase, _)| phase == HeardPhase::Playing) {
      self.say(HeardPhase::Paused, self.reached);
    }
  }

  fn say(&mut self, phase: HeardPhase, place_ms: u64) {
    self.said = Some((phase, place_ms));
    // The sender is gone only where the engine refuses the line.
    let _ = self.words.send((phase, place_ms, Instant::now()));
  }
}

impl Drop for Telling {
  fn drop(&mut self) {
    if self.said.is_some() {
      self.say(HeardPhase::Ended, self.reached);
    }
  }
}
