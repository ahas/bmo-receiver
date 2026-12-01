//! Whether a room that stands on no list is kept (docs/receiver.md, 「Keeping a room never added」): the owner's
//! choice for each chat service, and for one room over its service's. A service or a room with no choice keeps it.

use std::collections::BTreeMap;

use sea_orm::ConnectionTrait;

use crate::{Fault, all, one, run};

/// Whether a chat service's rooms that stand on no list are kept; kept where the owner chose nothing.
pub async fn service_keeps<C: ConnectionTrait>(db: &C, service: &str) -> Result<bool, Fault> {
  let row =
    one(db, r#"SELECT "keep" FROM "service_keeping" WHERE "service" = $1"#, vec![service.into()]).await?;

  Ok(row.map(|row| row.try_get::<bool>("", "keep")).transpose()?.unwrap_or(true))
}

/// Sets whether a chat service's rooms that stand on no list are kept.
pub async fn set_service<C: ConnectionTrait>(db: &C, service: &str, keep: bool) -> Result<(), Fault> {
  run(
    db,
    r#"INSERT INTO "service_keeping" ("service", "keep") VALUES ($1, $2)
       ON CONFLICT ("service") DO UPDATE SET "keep" = EXCLUDED."keep""#,
    vec![service.into(), keep.into()],
  )
  .await?;

  Ok(())
}

/// A room's own choice; none where it follows its service.
pub async fn room_choice<C: ConnectionTrait>(db: &C, chat_id: i64) -> Result<Option<bool>, Fault> {
  let row =
    one(db, r#"SELECT "keep" FROM "room_keeping" WHERE "chat_id" = $1"#, vec![chat_id.into()]).await?;

  Ok(row.map(|row| row.try_get::<bool>("", "keep")).transpose()?)
}

/// Every room's own choice, by room.
pub async fn room_choices<C: ConnectionTrait>(db: &C) -> Result<BTreeMap<i64, bool>, Fault> {
  all(db, r#"SELECT "chat_id", "keep" FROM "room_keeping""#, vec![])
    .await?
    .iter()
    .map(|row| Ok((row.try_get::<i64>("", "chat_id")?, row.try_get::<bool>("", "keep")?)))
    .collect()
}

/// Sets a room's own choice, or takes it away so the room follows its service again.
pub async fn set_room<C: ConnectionTrait>(db: &C, chat_id: i64, keep: Option<bool>) -> Result<(), Fault> {
  match keep {
    Some(keep) => {
      run(
        db,
        r#"INSERT INTO "room_keeping" ("chat_id", "keep") VALUES ($1, $2)
           ON CONFLICT ("chat_id") DO UPDATE SET "keep" = EXCLUDED."keep""#,
        vec![chat_id.into(), keep.into()],
      )
      .await?;
    }
    None => {
      run(db, r#"DELETE FROM "room_keeping" WHERE "chat_id" = $1"#, vec![chat_id.into()]).await?;
    }
  }

  Ok(())
}

/// Whether a room that stands on no list is kept when the chat service under `service` hands it over: its own
/// choice where it has one, else its service's.
pub async fn keeps<C: ConnectionTrait>(db: &C, service: &str, chat_id: i64) -> Result<bool, Fault> {
  match room_choice(db, chat_id).await? {
    Some(keep) => Ok(keep),
    None => service_keeps(db, service).await,
  }
}
