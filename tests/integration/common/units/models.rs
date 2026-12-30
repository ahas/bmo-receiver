//! The stand-in for the model gateway.

use receiver_ports::models::{Models, Verdict as Judged};
use tokio::sync::watch;

use super::*;

/// The models: every judgement asked of them kept, and answered as a test sets, refused where it set none.
pub struct StandInModels {
  pub verdict: Mutex<Option<Judged>>,
  // What each was asked: the feature, the instruction and the words shown.
  asked: Mutex<Vec<(String, String, String)>>,
  held: watch::Sender<bool>,
}

impl Default for StandInModels {
  fn default() -> Self {
    Self {
      verdict: Mutex::default(),
      asked: Mutex::default(),
      held: watch::Sender::new(false),
    }
  }
}

impl StandInModels {
  pub fn answering(&self, verdict: Judged) {
    *self.verdict.lock().unwrap() = Some(verdict);
  }

  /// Every answer held back until `release`.
  pub fn hold(&self) {
    self.held.send_replace(true);
  }

  pub fn release(&self) {
    self.held.send_replace(false);
  }

  pub fn asked(&self) -> Vec<(String, String, String)> {
    self.asked.lock().unwrap().clone()
  }
}

impl Models for StandInModels {
  fn verdict<'a>(
    &'a self,
    feature: &'a str,
    instruction: &'a str,
    said: &'a str,
  ) -> BoxFuture<'a, Answer<Judged>> {
    self
      .asked
      .lock()
      .unwrap()
      .push((feature.to_owned(), instruction.to_owned(), said.to_owned()));

    Box::pin(async move {
      let mut held = self.held.subscribe();
      let _ = held.wait_for(|held| !held).await;

      self.verdict.lock().unwrap().ok_or_else(|| PortFailure::Unreachable {
        url: "models".to_owned(),
        why: "no verdict is set".to_owned(),
      })
    })
  }
}
