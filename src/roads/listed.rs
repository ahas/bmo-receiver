//! Whether a room stands on the console's room list (`docs/api.md`, 「Rooms」): a room left off it belongs to another
//! unit's screen, which shows it in a page of its own.

use crate::{Fault, one, run};
use sea_orm::ConnectionTrait;

/// Whether a room stands on the console's room list; a room never set does.
pub async fn listed<C: ConnectionTrait>(db: &C, chat_id: i64) -> Result<bool, Fault> {
  Ok(
    one(
      db,
      r#"SELECT 1 AS "one" FROM "unlisted_rooms" WHERE "chat_id" = $1"#,
      vec![chat_id.into()],
    )
    .await?
    .is_none(),
  )
}

/// A room set on the console's room list, or off it, at a moment.
pub async fn set<C: ConnectionTrait>(db: &C, chat_id: i64, listed: bool, now: i64) -> Result<(), Fault> {
  if listed {
    run(db, r#"DELETE FROM "unlisted_rooms" WHERE "chat_id" = $1"#, vec![chat_id.into()]).await?;
  } else {
    run(
      db,
      r#"INSERT INTO "unlisted_rooms" ("chat_id", "set_at") VALUES ($1, $2) ON CONFLICT ("chat_id") DO NOTHING"#,
      vec![chat_id.into(), now.into()],
    )
    .await?;
  }

  Ok(())
}
