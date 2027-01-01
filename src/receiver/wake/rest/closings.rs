//! The agents a round of which came back closed (docs/receiver.md, 「Where it stands」), for the closings a
//! road does not read: a send its model's side refuses while the road still answers. Held in memory alone:
//! after a restart the first round says it again. An agent is tried again after a wait that doubles each
//! time, never past the moment its closing ends, and a round that answers lets it go.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use receiver_policy::rest::REST;
use receiver_ports::agency::Closing;

struct Shut {
  closing: Closing,
  wait_ms: i64,
  try_at: i64,
}

pub struct Closings {
  first_ms: i64,
  shut: Mutex<HashMap<String, Shut>>,
}

impl Default for Closings {
  fn default() -> Self {
    Closings::trying_after(Duration::from_secs(REST.closed_retry_seconds))
  }
}

impl Closings {
  /// No agent closed, each tried again `first` after it is first noted.
  pub fn trying_after(first: Duration) -> Self {
    Closings {
      first_ms: i64::try_from(first.as_millis()).unwrap_or(i64::MAX),
      shut: Mutex::default(),
    }
  }

  fn shut(&self) -> MutexGuard<'_, HashMap<String, Shut>> {
    self.shut.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// A round of the agent's came back closed at `now`, in epoch milliseconds. Rounds that fail together
  /// count once: the wait grows only where the one before it had passed.
  pub fn note(&self, agent: &str, closing: Closing, now: i64) {
    let mut shut = self.shut();
    let (wait_ms, standing) = match shut.get(agent) {
      Some(held) if held.try_at > now => (held.wait_ms, Some(held.try_at)),
      Some(held) => {
        let longest = i64::try_from(REST.closed_retry_longest_seconds * 1_000).unwrap_or(i64::MAX);

        (held.wait_ms.saturating_mul(2).min(longest.max(self.first_ms)), None)
      }
      None => (self.first_ms, None),
    };
    let ends = closing.until.map(|until| until.saturating_mul(1_000)).filter(|ends| *ends > now);
    let tried = standing.unwrap_or_else(|| now.saturating_add(wait_ms));
    let try_at = ends.map_or(tried, |ends| tried.min(ends));

    shut.insert(
      agent.to_owned(),
      Shut {
        closing,
        wait_ms,
        try_at,
      },
    );
  }

  /// Whether it is not yet time to try the agent again.
  pub fn holds(&self, agent: &str, now: i64) -> bool {
    self.shut().get(agent).is_some_and(|held| held.try_at > now)
  }

  /// What the agent last came back closed with, an end already past left out.
  pub fn known(&self, agent: &str, now: i64) -> Option<Closing> {
    self.shut().get(agent).map(|held| Closing {
      why: held.closing.why.clone(),
      until: held.closing.until.filter(|until| until.saturating_mul(1_000) > now),
    })
  }

  /// A round of the agent's answered.
  pub fn clear(&self, agent: &str) {
    self.shut().remove(agent);
  }
}
