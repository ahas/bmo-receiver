//! A talk's lines timed once it is over (docs/messages.md, 「When each word is said」): while no talk stands, one
//! line at a time, so each is ready as it is first heard again, and so is each older part a sound stands in.

use std::time::{Duration, Instant};

use receiver_policy::talk_review::TALK_REVIEW;

use crate::chat::live;
use crate::chat::talk_review::due;
use crate::chat::talk_review::findings::{self, Review};
use crate::receiver::Receiver;
use crate::receiver::word_times::{self, Missed};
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

// The parts a sound stands in whose words were never timed, the newest first.
async fn untimed_around_sounds(receiver: &Receiver) -> Result<Vec<(i64, i64)>, Fault> {
  let rows = all(
    receiver.db(),
    r#"SELECT "p"."chat_id", "p"."message_id" FROM "messages" "p"
       WHERE "p"."kind" = $1 AND "p"."deleted_at" IS NULL
         AND EXISTS (SELECT 1 FROM "messages" "s"
           WHERE "s"."chat_id" = "p"."chat_id" AND "s"."kind" = $2 AND "s"."deleted_at" IS NULL
             AND "s"."live"::jsonb ->> 'talk' = "p"."live"::jsonb ->> 'talk'
             AND "s"."live"::jsonb -> 'within' ->> 'part' = "p"."live"::jsonb ->> 'id')
         AND EXISTS (SELECT 1 FROM "collected_items" "c"
           WHERE "c"."chat_id" = "p"."chat_id" AND "c"."message_id" = "p"."message_id" AND "c"."kind" = 'audio'
             AND "c"."stored_path" <> '')
         AND NOT EXISTS (SELECT 1 FROM "spoken_word_times" "t"
           WHERE "t"."chat_id" = "p"."chat_id" AND "t"."message_id" = "p"."message_id")
       ORDER BY "p"."sent_at" DESC"#,
    vec![live::LIVE.into(), live::SOUND.into()],
  )
  .await?;

  rows
    .iter()
    .map(|row| Ok((row.try_get("", "chat_id")?, row.try_get("", "message_id")?)))
    .collect()
}

/// One look at the talks as of `now`: the lines of each that waits timed, then the older parts sounds stand in,
/// for as long as no talk stands.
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

  for (room, line) in untimed_around_sounds(receiver).await? {
    if !quiet() {
      return Ok(());
    }

    match word_times::of(receiver, room, line).await {
      Ok(_) => {}
      Err(Missed::Away(why)) => return Err(Fault::new(format!("message {line} in chat {room}: {why}"))),
      Err(why @ (Missed::Refused(_) | Missed::Failed(_))) => {
        eprintln!("bmo-receiver: message {line} in chat {room} was not timed: {why:?}");
      }
    }
  }

  Ok(())
}

/// The pass kept at the look-back's interval. A failure that goes on is said once, not at every pass.
pub fn keep(receiver: Receiver) {
  tokio::spawn(async move {
    let mut failing = false;

    // The sounds of the talks kept before this start, by the rule that stands now.
    live::place(&receiver, None).await;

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
