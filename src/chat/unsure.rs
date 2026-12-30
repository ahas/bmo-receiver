//! A talk of one's parts that could not be made out (docs/messages.md, 「The live talk」): which of them wake it.

use receiver_policy::chat_round::CHAT_ROUND;
use sea_orm::DatabaseConnection;

use super::live::LIVE;
use crate::{Fault, one};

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
