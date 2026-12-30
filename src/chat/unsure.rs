//! A talk's parts that could not be made out (docs/messages.md, 「The live talk」): which of them wake it,
//! and what is made of those that do not.

use std::collections::HashSet;

use receiver_policy::chat_round::CHAT_ROUND;
use sea_orm::DatabaseConnection;

use super::live::{self, LIVE, Line, SOUND, Unheard, Unmade};
use crate::receiver::Inbound;
use crate::{Fault, all, one};

/// Whether a part of the talk not made out, about to be kept, wakes anyone at `now`.
pub async fn wakes_unsure(
  db: &DatabaseConnection,
  chat_id: i64,
  talk: &str,
  now: i64,
) -> Result<bool, Fault> {
  let lane = &CHAT_ROUND.live_lane;
  let row = one(
    db,
    r#"SELECT COUNT(*) FILTER (WHERE "rowid" > COALESCE((SELECT MAX("rowid") FROM "messages"
           WHERE "chat_id" = $1 AND "agent_name" IS NOT NULL AND "deleted_at" IS NULL
             AND "kind" IS DISTINCT FROM 'thinking'), 0)) AS "in_a_row",
         COUNT(*) FILTER (WHERE COALESCE(("live"::jsonb ->> 'endedAt')::bigint, "sent_at") > $4) AS "lately"
       FROM "messages"
       WHERE "chat_id" = $1 AND "kind" = $2 AND "live"::jsonb ->> 'talk' = $3 AND "voice_state" = 'unsure'
         AND "live"::jsonb -> 'unwoken' IS NULL
         AND "rowid" > COALESCE((SELECT MAX("rowid") FROM "messages"
           WHERE "chat_id" = $1 AND "kind" = $2 AND "live"::jsonb ->> 'talk' = $3
             AND "voice_state" IS DISTINCT FROM 'unsure'), 0)"#,
    vec![chat_id.into(), LIVE.into(), talk.into(), (now - lane.unsure_wakes_within_ms).into()],
  )
  .await?
  .ok_or_else(|| Fault::new("the parts not made out were not counted".to_owned()))?;
  let in_a_row: i64 = row.try_get("", "in_a_row")?;
  let lately: i64 = row.try_get("", "lately")?;

  Ok(in_a_row < lane.unsure_wakes_in_a_row && lately < lane.unsure_wakes_most)
}

/// The last of `parts` that wakes anyone.
pub async fn waking<'a>(
  db: &DatabaseConnection,
  chat_id: i64,
  parts: &'a [Inbound],
) -> Result<Option<&'a Inbound>, Fault> {
  for part in parts.iter().rev() {
    let line = live::line_of(db, chat_id, part.message_id).await?;

    if !matches!(line, Some(Line::Part(kept)) if kept.unwoken) {
      return Ok(Some(part));
    }
  }

  Ok(None)
}

/// The part a quiet after `message` is taken for: the talk's last that woke, where `message` woke nobody.
pub async fn quieted(
  db: &DatabaseConnection,
  chat_id: i64,
  talk: &str,
  message_id: i64,
) -> Result<Option<i64>, Fault> {
  if !matches!(live::line_of(db, chat_id, message_id).await?, Some(Line::Part(part)) if part.unwoken) {
    return Ok(Some(message_id));
  }

  let row = one(
    db,
    r#"SELECT "message_id" FROM "messages"
       WHERE "chat_id" = $1 AND "kind" = $2 AND "live"::jsonb ->> 'talk' = $3 AND "live"::jsonb -> 'unwoken' IS NULL
         AND "deleted_at" IS NULL
       ORDER BY "rowid" DESC LIMIT 1"#,
    vec![chat_id.into(), LIVE.into(), talk.into()],
  )
  .await?;

  Ok(row.map(|row| row.try_get("", "message_id")).transpose()?)
}

/// What the next part that wakes is to tell in one note, before it is kept: the parts since the last that woke, and
/// its `sounds` where they are more than are listed. None where its sounds are listed as they are.
pub async fn meanwhile(
  db: &DatabaseConnection,
  chat_id: i64,
  talk: &str,
  sounds: &[Unheard],
) -> Result<Option<Unmade>, Fault> {
  let row = one(
    db,
    r#"SELECT COUNT(*) AS "count", MIN("sent_at") AS "from", MAX("sent_at") AS "to" FROM "messages"
       WHERE "chat_id" = $1 AND "kind" = $2 AND "live"::jsonb ->> 'talk' = $3 AND "live"::jsonb -> 'unwoken' IS NOT NULL
         AND "deleted_at" IS NULL
         AND "rowid" > COALESCE((SELECT MAX("rowid") FROM "messages"
           WHERE "chat_id" = $1 AND "kind" = $2 AND "live"::jsonb ->> 'talk' = $3
             AND "live"::jsonb -> 'unwoken' IS NULL), 0)"#,
    vec![chat_id.into(), LIVE.into(), talk.into()],
  )
  .await?
  .ok_or_else(|| Fault::new("the parts that woke nobody were not counted".to_owned()))?;
  let count = usize::try_from(row.try_get::<i64>("", "count")?).unwrap_or_default();

  if count == 0 && sounds.len() <= CHAT_ROUND.live_lane.sounds_listed_most {
    return Ok(None);
  }

  let parts = [row.try_get::<Option<i64>>("", "from")?, row.try_get("", "to")?];
  let times: Vec<i64> = parts.into_iter().flatten().chain(sounds.iter().map(|sound| sound.at)).collect();
  let spanned = times.iter().min().zip(times.iter().max());

  Ok(spanned.map(|(&from, &to)| Unmade { count, from, to }))
}

/// The sounds that woke nobody, of the room's from the first of `messages` on.
pub async fn unwoken_sounds(
  db: &DatabaseConnection,
  chat_id: i64,
  messages: &[Inbound],
) -> Result<HashSet<i64>, Fault> {
  let Some(first) = messages.iter().map(|message| message.sent_at).min() else {
    return Ok(HashSet::new());
  };
  let rows = all(
    db,
    r#"SELECT "message_id" FROM "messages"
       WHERE "chat_id" = $1 AND "sent_at" >= $2 AND "kind" = $3 AND "live"::jsonb ->> 'woke' = 'false'"#,
    vec![chat_id.into(), first.into(), SOUND.into()],
  )
  .await?;

  rows.iter().map(|row| Ok(row.try_get("", "message_id")?)).collect()
}
