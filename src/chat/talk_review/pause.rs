//! A round of a review alone stopped where a talk begins (docs/messages.md, 「Looking back over a talk」), so it takes
//! no turn from the talk; its row comes back and is handed again once the talk is over.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use receiver_policy::talk_review::TALK_REVIEW;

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

  /// Marks the round as one a talk asked to stop; false where it stood marked already.
  pub fn mark(&self, round: &str) -> bool {
    self.cut().insert(round.to_owned())
  }

  /// Whether a talk asked this round to stop, which is then forgotten.
  pub fn take(&self, round: &str) -> bool {
    self.cut().remove(round)
  }
}

/// Every working round of a talk's review alone asked to stop, beside whatever called: a talk waits on none.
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

/// The stop asked of every round that carries a review and no other work now. A round whose session is not named
/// yet, or whose send does not end at once, is asked again by the next pass.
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

  if let Some(runner) = receiver.runner() {
    runner.stop_reviews(&reviews);
  }

  Ok(())
}
