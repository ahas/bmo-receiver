//! A review's round stopped where a talk begins (docs/messages.md, 「Looking back over a talk」), so it takes no turn
//! from the talk; its row comes back and is handed again once the talk is over.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use receiver_policy::talk_review::TALK_REVIEW;
use receiver_ports::http::PortFailure;

use crate::receiver::Receiver;
use crate::{Fault, all};

#[derive(Default)]
struct State {
  looking: AtomicBool,
  // The rounds a talk asked to stop, whose stopped end is that and no person's.
  cut: Mutex<HashSet<String>>,
}

/// The rounds stopped for a talk, cloned freely.
#[derive(Clone, Default)]
pub struct Pauses(Arc<State>);

impl Pauses {
  fn cut(&self) -> MutexGuard<'_, HashSet<String>> {
    self.0.cut.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// Whether a talk asked this round to stop.
  pub fn asked(&self, round: &str) -> bool {
    self.cut().contains(round)
  }

  /// Whether a talk asked this round to stop, which is then forgotten.
  pub fn take(&self, round: &str) -> bool {
    self.cut().remove(round)
  }
}

/// Every working round that carries a talk's review asked to stop, beside whatever called: a talk waits on none.
pub fn pause(receiver: &Receiver) {
  if receiver.talk_pauses().0.looking.swap(true, Ordering::AcqRel) {
    return;
  }

  let receiver = receiver.clone();

  tokio::spawn(async move {
    if let Err(why) = cut_reviews(&receiver).await {
      eprintln!("bmo-receiver: a talk's review was not stopped for a talk: {}", why.detail);
    }

    receiver.talk_pauses().0.looking.store(false, Ordering::Release);
  });
}

/// The stop asked of every round that carries a review now. A round whose session is not named yet, or whose send
/// does not end at once, is asked again by the next pass.
pub(super) async fn cut_reviews(receiver: &Receiver) -> Result<(), Fault> {
  let reviews: HashSet<i64> = all(
    receiver.db(),
    r#"SELECT "id" FROM "instructions"
       WHERE "publisher" = $1 AND "delivered_at" IS NULL AND "handed_at" IS NOT NULL"#,
    vec![TALK_REVIEW.publisher.as_str().into()],
  )
  .await?
  .iter()
  .map(|row| row.try_get("", "id"))
  .collect::<Result<_, _>>()?;

  if reviews.is_empty() {
    return Ok(());
  }

  let Some(runner) = receiver.runner() else { return Ok(()) };
  for carried in runner
    .carrying()
    .into_iter()
    .filter(|carried| carried.rows.iter().any(|row| reviews.contains(row)))
  {
    // Marked before the call: the send may end before the answer to it arrives.
    let first = receiver.talk_pauses().cut().insert(carried.round.clone());

    if let Err(why) = receiver.units().agency.interrupt(&carried.session).await {
      // A later ask is refused where the first one ended the send, whose mark the round has still to read.
      if first && matches!(why, PortFailure::Answered { .. }) {
        receiver.talk_pauses().take(&carried.round);
      }

      eprintln!("bmo-receiver: the round of a talk's review was not stopped yet: {why}");
    }
  }

  Ok(())
}
