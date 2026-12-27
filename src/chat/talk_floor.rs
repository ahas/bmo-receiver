//! Who has the floor in a talk (docs/messages.md, 「The live talk」): whether words are still being heard, which lines
//! said aloud have not begun to sound, and how many in a row were taken back.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use receiver_policy::chat_round::CHAT_ROUND;
use tokio::sync::watch;
use tokio::time::Instant;

// The lines whose calls are remembered.
const CALLS: usize = 32;

fn wait() -> Duration {
  Duration::from_millis(CHAT_ROUND.live_lane.hearing_wait_ms)
}

#[derive(Default)]
struct Said {
  // Whether the talk's listener tells when a line sounds: only then is a line known not to have.
  told: bool,
  // The latest lines said aloud, each with when its call was received.
  calls: VecDeque<(i64, i64)>,
  // Each line said aloud and not heard sounding, with when it was said.
  unsounded: Vec<(i64, Instant)>,
  taken_back: u32,
  // How many parts have come, and the latest of them with its words.
  parts: u64,
  latest: Option<(i64, String)>,
  asked: Option<Asked>,
}

// The latest words handed on to be answered: whether their speaker is done with them, whether a round has answered
// them, and whether they are still on their way to the lane that answers.
struct Asked {
  message: i64,
  finished: bool,
  done: bool,
  handing: bool,
}

// Words being heard: since when, epoch ms, and until when they are waited for.
#[derive(Clone, Copy)]
struct Hearing {
  since: i64,
  until: Instant,
}

pub struct Floor {
  hearing: watch::Sender<Option<Hearing>>,
  said: Mutex<Said>,
}

impl Floor {
  pub fn new(tells_sounded: bool) -> Self {
    Self {
      hearing: watch::Sender::new(None),
      said: Mutex::new(Said {
        told: tells_sounded,
        ..Said::default()
      }),
    }
  }

  fn state(&self) -> MutexGuard<'_, Said> {
    self.said.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// Words being heard or turned into text, begun at `since` and waited for no longer than the policy gives them.
  pub fn hearing(&self, since: i64) {
    let until = Instant::now() + wait();

    self.hearing.send_replace(Some(Hearing { since, until }));
  }

  /// Nothing comes of what was heard.
  pub fn unheard(&self) {
    self.hearing.send_replace(None);
  }

  /// What was heard up to `ended`, epoch ms, has been handed on; words begun after it are still heard.
  pub fn heard(&self, ended: i64) {
    self
      .hearing
      .send_if_modified(|hearing| hearing.take_if(|hearing| hearing.since <= ended).is_some());
  }

  /// Returns once no words are being heard, and after the policy's wait at the latest.
  pub async fn heard_out(&self) {
    let deadline = Instant::now() + wait();
    let mut hearing = self.hearing.subscribe();

    loop {
      let Some(now) = *hearing.borrow_and_update() else {
        return;
      };
      let until = now.until.min(deadline);

      if !matches!(tokio::time::timeout_at(until, hearing.changed()).await, Ok(Ok(()))) {
        return;
      }
    }
  }

  /// A line said aloud, `called` when the call that said it was received, in epoch milliseconds.
  pub fn said(&self, message: i64, called: Option<i64>) {
    let mut said = self.state();

    if let Some(called) = called {
      said.calls.push_back((message, called));

      if said.calls.len() > CALLS {
        said.calls.pop_front();
      }
    }

    if said.told {
      said.unsounded.push((message, Instant::now()));
    }
  }

  /// When the call that said the line was received.
  pub fn called(&self, message: i64) -> Option<i64> {
    self.state().calls.iter().find(|(line, _)| *line == message).map(|(_, at)| *at)
  }

  /// A line the listener heard begin.
  pub fn sounded(&self, message: i64) {
    let mut said = self.state();

    said.told = true;
    said.taken_back = 0;
    said.unsounded.retain(|(line, _)| *line != message);
  }

  /// The words `message` about to be handed on, `finished` where their speaker is done; on their way until `handed`.
  pub fn asked(&self, message: i64, finished: bool) {
    self.state().asked = Some(Asked {
      message,
      finished,
      done: false,
      handing: true,
    });
  }

  /// Nobody spoke after `message`: its speaker is done, and where it `woke` the talk it is to be answered again,
  /// on its way until `handed`.
  pub fn after_quiet(&self, message: i64, woke: bool) {
    let mut said = self.state();

    if let Some(asked) = said.asked.as_mut().filter(|asked| asked.message == message) {
      asked.finished = true;
      asked.done &= !woke;
      asked.handing |= woke;
    }
  }

  /// What was on its way has reached the lane that answers.
  pub fn handed(&self) {
    if let Some(asked) = self.state().asked.as_mut() {
      asked.handing = false;
    }
  }

  /// A round left nothing of the latest words to answer; words still on their way were not the round's.
  pub fn answered(&self) {
    if let Some(asked) = self.state().asked.as_mut() {
      asked.done |= !asked.handing;
    }
  }

  /// Whether finished words wait for their answer.
  pub fn thinks(&self) -> bool {
    self.state().asked.as_ref().is_some_and(|asked| asked.finished && !asked.done)
  }

  /// How many parts the talk has been told so far.
  pub fn parts(&self) -> u64 {
    self.state().parts
  }

  /// A part of the talk, kept as `message`.
  pub fn came(&self, message: i64, words: &str) {
    let mut said = self.state();

    said.parts += 1;
    said.latest = Some((message, words.to_owned()));
  }

  /// The latest part, where one came since `parts` were counted.
  pub fn newer_than(&self, parts: u64) -> Option<(i64, String)> {
    let said = self.state();

    said.latest.clone().filter(|_| said.parts > parts)
  }

  /// Whether one more answer may be held back for newer words, counted as one taken back.
  pub fn hold(&self) -> bool {
    let mut said = self.state();
    let may = said.taken_back < CHAT_ROUND.live_lane.withdrawn_limit;

    said.taken_back += u32::from(may);
    may
  }

  /// The lines newer words take back: those said lately that have not begun to sound, but `heard`, which the words
  /// were spoken over. None once as many in a row were taken back as the policy lets, so an answer is not put off
  /// without end.
  pub fn outdated(&self, heard: Option<i64>) -> Vec<i64> {
    let policy = &CHAT_ROUND.live_lane;
    let within = Duration::from_millis(policy.unsounded_within_ms);
    let mut said = self.state();

    said.unsounded.retain(|(line, at)| Some(*line) != heard && at.elapsed() < within);

    if said.unsounded.is_empty() || said.taken_back >= policy.withdrawn_limit {
      said.unsounded.clear();

      return Vec::new();
    }

    said.taken_back += 1;
    said.unsounded.drain(..).map(|(line, _)| line).collect()
  }
}
