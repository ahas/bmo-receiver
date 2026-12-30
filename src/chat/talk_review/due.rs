//! When a talk is looked back over (docs/messages.md, 「Looking back over a talk」): once no talk has stood anywhere
//! for a while, its supervisor is handed one quiet instruction.

use std::time::Duration;

use receiver_policy::fill_marks;
use receiver_policy::talk_review::TALK_REVIEW;

use super::findings::{self, Findings, Review};
use super::pause;
use crate::chat::attach::answered_within;
use crate::chat::instructions::{self, Cause, Queued};
use crate::chat::talk_lane;
use crate::receiver::Receiver;
use crate::{Fault, all, now_ms, run};

/// Whether no talk stands at `now` and none has for the policy's `after_ms`.
pub fn quiet(receiver: &Receiver, now: i64) -> bool {
  receiver.talk_lanes().awaited_rooms().is_empty()
    && quiet_since(receiver, now).is_some_and(|last| now - last >= TALK_REVIEW.after_ms)
}

// Whether a talk stands is answered as a deployment hold is answered it.
fn quiet_since(receiver: &Receiver, now: i64) -> Option<i64> {
  receiver.live_talks().quiet_since(now, talk_lane::spans(receiver))
}

async fn waiting(receiver: &Receiver) -> Result<Vec<Review>, Fault> {
  let rows = all(
    receiver.db(),
    r#"SELECT "talk", "chat_id", "agent", "account", "first_line", "opened_at" FROM "live_talk_reviews"
       WHERE "done_at" IS NULL ORDER BY "opened_at""#,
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

async fn done(receiver: &Receiver, talk: &str, instruction: Option<i64>) -> Result<(), Fault> {
  run(
    receiver.db(),
    r#"UPDATE "live_talk_reviews" SET "done_at" = $2, "instruction_id" = $3 WHERE "talk" = $1"#,
    vec![talk.into(), now_ms().into(), instruction.into()],
  )
  .await
  .map(drop)
}

// The review asked of the talk's supervisor in the room it talked in, once however often this is reached.
async fn ask(receiver: &Receiver, review: &Review, found: &Findings) -> Result<i64, Fault> {
  let private = crate::accounts::private_room_found(receiver, review.account)
    .await
    .map_err(Fault::new)?
    .unwrap_or(review.room);
  let listed = |lines: &[String]| match lines.is_empty() {
    true => "-".to_owned(),
    false => lines.join("\n"),
  };
  let text = fill_marks(
    &TALK_REVIEW.line,
    &[
      ("room", &review.room.to_string()),
      ("private", &private.to_string()),
      ("facts", &listed(&found.facts)),
      ("left_out", &found.left_out.to_string()),
      ("lines", &listed(&found.lines)),
    ],
  );
  let kind = format!("{}:{}", TALK_REVIEW.publisher, review.talk);
  let row = Queued {
    kind: Some(&kind),
    cause: Cause::Reply,
    sort: Some(&TALK_REVIEW.publisher),
    publisher: Some(&TALK_REVIEW.publisher),
    once: true,
    ..Default::default()
  };

  instructions::queue(receiver.db(), &review.agent, review.room, &text, &row).await
}

// One talk's review asked or closed; an error leaves it for the next pass.
async fn look(receiver: &Receiver, review: &Review) -> Result<(), String> {
  let agency = receiver.units().agency.clone();
  let read = agency.live_review(&review.agent);
  let setting = answered_within(receiver.answer_within(), "the live review setting", read)
    .await
    .map_err(|why| why.to_string())?;
  let asked = setting.is_some_and(|setting| setting.live_review);
  let found = match asked {
    true => findings::of(receiver, review).await.map_err(|why| why.detail)?,
    false => None,
  };
  let instruction = match &found {
    Some(found) => Some(ask(receiver, review, found).await.map_err(|why| why.detail)?),
    None => None,
  };

  done(receiver, &review.talk, instruction).await.map_err(|why| why.detail)?;

  if instruction.is_some()
    && let Some(pass) = receiver.pass()
  {
    pass.kick();
  }

  Ok(())
}

/// One look at the talks as of `now`: with one standing, a review's round is stopped; with none for long enough,
/// each talk that waits is asked about or closed.
pub async fn pass(receiver: &Receiver, now: i64) -> Result<(), Fault> {
  if !quiet(receiver, now) {
    if quiet_since(receiver, now).is_none() {
      pause::cut_reviews(receiver).await?;
    }

    return Ok(());
  }

  let mut failed = None;

  for review in waiting(receiver).await? {
    if let Err(why) = look(receiver, &review).await {
      failed = Some(Fault::new(format!("the talk in chat {}: {why}", review.room)));
    }
  }

  failed.map_or(Ok(()), Err)
}

/// The pass kept at the policy's interval. A failure that goes on is said once, not at every pass.
pub fn keep(receiver: Receiver) {
  tokio::spawn(async move {
    let mut failing = false;

    loop {
      let looked = pass(&receiver, now_ms()).await;

      if let Err(why) = &looked
        && !failing
      {
        eprintln!("bmo-receiver: a live talk waits to be looked back over: {}", why.detail);
      }

      failing = looked.is_err();
      tokio::time::sleep(Duration::from_millis(TALK_REVIEW.every_ms)).await;
    }
  });
}
