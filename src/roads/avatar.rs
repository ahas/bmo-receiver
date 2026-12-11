//! A room's avatar switch (docs/receiver.md, 「A room's avatar switch」): whether an agent's words may go out in a
//! person's own messenger account there. It is a fact of the room, set in the console; a room with no row has it
//! off, and the migration that made it wrote on the rooms the record shows an agent speaking in only through a
//! person's own account.

use sea_orm::ConnectionTrait;

use super::Roads;
use crate::{Fault, one, run};

/// The switch as the room's row holds it: none where the room has no row.
pub async fn kept<C: ConnectionTrait>(db: &C, chat_id: i64) -> Result<Option<bool>, Fault> {
  Ok(
    one(db, r#"SELECT "avatar" FROM "avatar_rooms" WHERE "chat_id" = $1"#, vec![chat_id.into()])
      .await?
      .map(|row| row.try_get::<bool>("", "avatar"))
      .transpose()?,
  )
}

/// A room's avatar switch set on or off at a moment.
pub async fn set<C: ConnectionTrait>(db: &C, chat_id: i64, on: bool, now: i64) -> Result<(), Fault> {
  run(
    db,
    r#"INSERT INTO "avatar_rooms" ("chat_id", "avatar", "set_at") VALUES ($1, $2, $3)
       ON CONFLICT ("chat_id") DO UPDATE SET "avatar" = $2, "set_at" = $3"#,
    vec![chat_id.into(), on.into(), now.into()],
  )
  .await?;

  Ok(())
}

impl Roads {
  /// Whether a room's avatar switch is on. A room with no row, and a store that cannot be read, read off; the
  /// latter says so in the journal.
  pub async fn avatar_on(&self, chat_id: i64) -> bool {
    let Some(db) = self.store.get() else { return false };

    match kept(db, chat_id).await {
      Ok(on) => on.unwrap_or(false),
      Err(fault) => {
        eprintln!(
          "chat {chat_id}: the room's avatar switch could not be read, so it reads off: {}",
          fault.detail
        );
        false
      }
    }
  }
}
