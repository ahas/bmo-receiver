//! A talk's lines timed once it is over (docs/messages.md, 「When each word is said」): while no talk stands, one
//! line at a time, so each is ready as it is first heard again.

use std::time::{Duration, Instant};

use receiver_policy::talk_review::TALK_REVIEW;

use crate::chat::talk_review::due;
use crate::chat::talk_review::findings::{self, Review};
use crate::receiver::{Receiver, word_times};
use crate::{Fault, all, now_ms, run};

// How long after a talk opened its lines are still tried again where the engine does not answer.
const GIVEN_UP_MS: i64 = 24 * 60 * 60 * 1000;

// The talks not yet timed, the newest first.
async fn untimed(receiver: &Receiver) -> Result<Vec<Review>, Fault> {
  let rows = all(
    receiver.db(),
    r#"SELECT "talk", "chat_id", "agent", "account", "first_line", "opened_at" FROM "live_talk_reviews"
       WHERE "words_timed_at" IS NULL ORDER BY "opened_at" DESC"#,
    vec![],
  )
  .await?;

  rows
    .iter()
    .map(|row| {
      Ok(Review {
        talk: row.try_get("", "talk")?,
        room: row.try_get("", "chat_id")?,
        agent: row.try_get("", "agent")?,
        account: row.try_get("", "account")?,
        first_line: row.try_get("", "first_line")?,
        opened_at: row.try_get("", "opened_at")?,
      })
    })
    .collect()
}

/// One look at the talks as of `now`: the lines of each that waits timed for as long as no talk stands.
pub async fn pass(receiver: &Receiver, now: i64) -> Result<(), Fault> {
  let began = Instant::now();
  let quiet = || due::quiet(receiver, now + began.elapsed().as_millis() as i64);

  if !quiet() {
    return Ok(());
  }

  for review in untimed(receiver).await? {
    for line in findings::spoken_lines(receiver, &review).await? {
      if !quiet() {
        return Ok(());
      }

      if let Err(why) = word_times::of(receiver, review.room, line).await {
        if now - review.opened_at < GIVEN_UP_MS {
          return Err(Fault::new(format!("message {line} in chat {}: {why:?}", review.room)));
        }

        break;
      }
    }

    run(
      receiver.db(),
      r#"UPDATE "live_talk_reviews" SET "words_timed_at" = $2 WHERE "talk" = $1"#,
      vec![review.talk.into(), now_ms().into()],
    )
    .await?;
  }

  Ok(())
}

/// The pass kept at the look-back's interval. A failure that goes on is said once, not at every pass.
pub fn keep(receiver: Receiver) {
  tokio::spawn(async move {
    let mut failing = false;

    loop {
      let looked = pass(&receiver, now_ms()).await;

      if let Err(why) = &looked
        && !failing
      {
        eprintln!("bmo-receiver: a talk's words wait to be timed: {}", why.detail);
      }

      failing = looked.is_err();
      tokio::time::sleep(Duration::from_millis(TALK_REVIEW.every_ms)).await;
    }
  });
}
