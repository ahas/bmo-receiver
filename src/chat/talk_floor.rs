//! Who has the floor in a talk (docs/messages.md, 「The live talk」): whether words are still being heard, which lines
//! said aloud have not begun to sound, and which of those are held until the agent has weighed newer words.

use std::collections::VecDeque;
use std::time::Duration;

use receiver_policy::chat_round::CHAT_ROUND;
use tokio::sync::watch;
use tokio::time::Instant;

// The lines whose calls are remembered.
const CALLS: usize = 32;

fn wait() -> Duration {
  Duration::from_millis(CHAT_ROUND.live_lane.hearing_wait_ms)
}

// A line said aloud and not heard sounding.
struct Line {
  message: i64,
  briefing: i64,
  words: String,
  // The part it is held for; none while it may sound.
  held_by: Option<i64>,
}

// The latest part that holds lines.
struct Latest {
  message: i64,
  words: String,
  more: bool,
  rested: bool,
  read: bool,
  came_at: i64,
}

#[derive(Default)]
struct Said {
  // Whether the talk's listener tells when a line sounds: only then is a line known not to have.
  told: bool,
  // The latest lines said aloud, each with when its call was received.
  calls: VecDeque<(i64, i64)>,
  unsounded: Vec<Line>,
  // How many parts that hold lines have come, and the latest of them.
  parts: u64,
  latest: Option<Latest>,
  // The latest part of any kind.
  last_part: Option<i64>,
  // Whether a line sounded since the last part came, and whether one had as that part came.
  sounded_since: bool,
  answered: bool,
  asked: Option<Asked>,
}

impl Said {
  fn newer_than(&self, parts: u64, called: Option<i64>) -> Option<&Latest> {
    self
      .latest
      .as_ref()
      .filter(|latest| self.parts > parts || called.is_some_and(|called| latest.came_at > called))
  }

  fn held(&self) -> impl Iterator<Item = Held> {
    self.unsounded.iter().filter(|line| line.held_by.is_some()).map(Line::as_held)
  }

  fn release(&mut self) -> Vec<Held> {
    let released = self.held().collect();

    self.unsounded.iter_mut().for_each(|line| line.held_by = None);
    released
  }
}

impl Line {
  fn as_held(&self) -> Held {
    Held {
      message: self.message,
      briefing: self.briefing,
      words: self.words.clone(),
    }
  }
}

/// A line held unsounded: its message, the briefing that voices it and its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
  pub message: i64,
  pub briefing: i64,
  pub words: String,
}

/// A part of the talk as it bears on the lines said aloud.
#[derive(Clone, Copy, Debug)]
pub struct Came<'a> {
  pub message: i64,
  pub words: &'a str,
  /// Whether its speaker did not sound finished.
  pub more: bool,
  /// Whether it holds lines; bare agreement does not.
  pub holds: bool,
  /// The line it was said over, which was therefore heard.
  pub cut: Option<i64>,
  /// When it came, in epoch milliseconds.
  pub at: i64,
}

/// A line said aloud, as its send hands it over.
#[derive(Clone, Copy, Debug)]
pub struct Spoke<'a> {
  pub message: i64,
  pub briefing: i64,
  pub words: &'a str,
  /// When the call that said it was received, in epoch milliseconds.
  pub called: Option<i64>,
  /// How many parts the talk had been told as the line was taken to be said.
  pub parts: u64,
}

/// What a part said to its end finds of the agent's lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
  Held(Vec<Held>),
  /// Lines it has heard or is about to hear.
  Answered,
  Clear,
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
  // Watched, so a line's carrying on can wait for it.
  said: watch::Sender<Said>,
}

impl Floor {
  pub fn new(tells_sounded: bool) -> Self {
    Self {
      hearing: watch::Sender::new(None),
      said: watch::Sender::new(Said {
        told: tells_sounded,
        ..Said::default()
      }),
    }
  }

  fn change<T: Default>(&self, with: impl FnOnce(&mut Said) -> T) -> T {
    let mut answer = T::default();

    self.said.send_modify(|said| answer = with(said));
    answer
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

  /// A line said aloud, held where a part that holds lines came since it was taken to be said.
  pub fn said(&self, line: Spoke<'_>) -> Option<Held> {
    self.change(|said| {
      if let Some(called) = line.called {
        said.calls.push_back((line.message, called));

        if said.calls.len() > CALLS {
          said.calls.pop_front();
        }
      }

      if !said.told {
        return None;
      }

      let held_by = said.newer_than(line.parts, line.called).map(|latest| latest.message);
      let kept = Line {
        message: line.message,
        briefing: line.briefing,
        words: line.words.to_owned(),
        held_by,
      };
      let held = held_by.map(|_| kept.as_held());

      said.unsounded.push(kept);
      held
    })
  }

  /// When the call that said the line was received.
  pub fn called(&self, message: i64) -> Option<i64> {
    self.said.borrow().calls.iter().find(|(line, _)| *line == message).map(|(_, at)| *at)
  }

  /// A line the listener heard begin.
  pub fn sounded(&self, message: i64) {
    self.change(|said| {
      said.told = true;
      said.sounded_since = true;
      said.unsounded.retain(|line| line.message != message);
    });
  }

  /// The words `message` about to be handed on, `finished` where their speaker is done; on their way until `handed`.
  pub fn asked(&self, message: i64, finished: bool) {
    self.change(|said| {
      said.asked = Some(Asked {
        message,
        finished,
        done: false,
        handing: true,
      });
    });
  }

  /// Nobody spoke after `message`: its speaker is done, and where it `woke` the talk it is to be answered again,
  /// on its way until `handed`.
  pub fn after_quiet(&self, message: i64, woke: bool) {
    self.change(|said| {
      if let Some(asked) = said.asked.as_mut().filter(|asked| asked.message == message) {
        asked.finished = true;
        asked.done &= !woke;
        asked.handing |= woke;
      }
    });
  }

  /// What was on its way has reached the lane that answers.
  pub fn handed(&self) {
    self.change(|said| {
      if let Some(asked) = said.asked.as_mut() {
        asked.handing = false;
      }
    });
  }

  /// A round left nothing of the latest words to answer; words still on their way were not the round's.
  pub fn answered(&self) {
    self.change(|said| {
      if let Some(asked) = said.asked.as_mut() {
        asked.done |= !asked.handing;
      }
    });
  }

  /// Whether finished words wait for their answer.
  pub fn thinks(&self) -> bool {
    self.said.borrow().asked.as_ref().is_some_and(|asked| asked.finished && !asked.done)
  }

  /// A line whose voice was not made, which will never sound.
  pub fn unsaid(&self, message: i64) {
    self.change(|said| said.unsounded.retain(|line| line.message != message));
  }

  /// Returns once the line has sounded or is given up, or the talk is gone.
  pub fn settled(&self, message: i64) -> impl Future<Output = ()> + Send + use<> {
    let mut said = self.said.subscribe();

    async move {
      // An error is the talk gone, which settles the line as much.
      let _ = said.wait_for(|said| said.unsounded.iter().all(|line| line.message != message)).await;
    }
  }

  /// How many parts that hold lines the talk has been told so far.
  pub fn parts(&self) -> u64 {
    self.said.borrow().parts
  }

  /// A part of the talk, answered with the lines it newly holds.
  pub fn came(&self, part: Came<'_>) -> Vec<Held> {
    self.change(|said| {
      said.last_part = Some(part.message);
      said.answered = std::mem::take(&mut said.sounded_since) || part.cut.is_some();
      said.unsounded.retain(|line| Some(line.message) != part.cut);

      if !part.holds {
        // Its speaker finished, though with no words to weigh.
        if let Some(latest) = said.latest.as_mut() {
          latest.more &= part.more;
        }

        return Vec::new();
      }

      said.parts += 1;
      said.latest = Some(Latest {
        message: part.message,
        words: part.words.to_owned(),
        more: part.more,
        rested: false,
        read: false,
        came_at: part.at,
      });

      let mut newly = Vec::new();

      for line in &mut said.unsounded {
        if line.held_by.replace(part.message).is_none() {
          newly.push(line.as_held());
        }
      }

      newly
    })
  }

  /// The latest part that holds lines, where one came since `parts` were counted or after `called`.
  pub fn newer_than(&self, parts: u64, called: Option<i64>) -> Option<(i64, String)> {
    let said = self.said.borrow();

    said.newer_than(parts, called).map(|latest| (latest.message, latest.words.clone()))
  }

  /// The lines held now.
  pub fn held(&self) -> Vec<Held> {
    self.said.borrow().held().collect()
  }

  pub fn standing(&self) -> Standing {
    let said = self.said.borrow();
    let held: Vec<Held> = said.held().collect();

    if !held.is_empty() {
      Standing::Held(held)
    } else if said.told && (said.answered || !said.unsounded.is_empty()) {
      Standing::Answered
    } else {
      Standing::Clear
    }
  }

  /// The messages a round that ended had read.
  pub fn read(&self, messages: &[i64]) {
    self.change(|said| {
      if let Some(latest) = said.latest.as_mut() {
        latest.read |= messages.contains(&latest.message);
      }
    });
  }

  /// Nobody has spoken since the part `message`; whether it is the talk's last.
  pub fn rested(&self, message: i64) -> bool {
    self.change(|said| {
      let last = said.last_part == Some(message);

      if last && let Some(latest) = said.latest.as_mut() {
        latest.rested = true;
      }

      last
    })
  }

  /// The held lines let go to sound where the latest words have been read and are all that will be said,
  /// answered with them.
  pub fn release(&self) -> Vec<Held> {
    self.change(|said| {
      let decided =
        said.latest.as_ref().is_none_or(|latest| latest.read && (!latest.more || latest.rested));

      match decided {
        true => said.release(),
        false => Vec::new(),
      }
    })
  }

  /// Every held line let go to sound, where no decision on them will come.
  pub fn release_all(&self) -> Vec<Held> {
    self.change(Said::release)
  }

  /// Those of `messages` still held, given up and answered.
  pub fn give_up(&self, messages: &[i64]) -> Vec<i64> {
    self.change(|said| {
      let mut given = Vec::new();

      said.unsounded.retain(|line| {
        let gone = line.held_by.is_some() && messages.contains(&line.message);

        if gone {
          given.push(line.message);
        }

        !gone
      });
      given
    })
  }
}
