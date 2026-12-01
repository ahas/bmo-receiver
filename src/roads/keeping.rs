//! Whether a room that stands on no list is kept (docs/receiver.md, 「Keeping a room never added」): a choice for
//! each chat service, each person's own over it for the rooms their messenger account reads there, and one room's
//! over both. With no choice anywhere a room is kept.

use std::collections::BTreeMap;

use sea_orm::ConnectionTrait;

use crate::{Fault, all, one, run};

/// Whether a chat service's rooms that stand on no list are kept; kept where nobody chose.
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

/// A person's own choice for the rooms a chat service reads through their messenger account; none where they follow
/// the service's.
pub async fn account_choice<C: ConnectionTrait>(
  db: &C,
  account: i64,
  service: &str,
) -> Result<Option<bool>, Fault> {
  let row = one(
    db,
    r#"SELECT "keep" FROM "account_keeping" WHERE "account" = $1 AND "service" = $2"#,
    vec![account.into(), service.into()],
  )
  .await?;

  Ok(row.map(|row| row.try_get::<bool>("", "keep")).transpose()?)
}

/// Sets a person's own choice for the rooms a chat service reads through their messenger account.
pub async fn set_account<C: ConnectionTrait>(
  db: &C,
  account: i64,
  service: &str,
  keep: bool,
) -> Result<(), Fault> {
  run(
    db,
    r#"INSERT INTO "account_keeping" ("account", "service", "keep") VALUES ($1, $2, $3)
       ON CONFLICT ("account", "service") DO UPDATE SET "keep" = EXCLUDED."keep""#,
    vec![account.into(), service.into(), keep.into()],
  )
  .await?;

  Ok(())
}

/// Whether the rooms a chat service reads through a person's messenger account, standing on no list, are kept:
/// their own choice, else the service's.
pub async fn account_keeps<C: ConnectionTrait>(db: &C, account: i64, service: &str) -> Result<bool, Fault> {
  match account_choice(db, account, service).await? {
    Some(keep) => Ok(keep),
    None => service_keeps(db, service).await,
  }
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

/// Whether a room that stands on no list is kept when the chat service under `service` hands it over, read through
/// the messenger account of the person `reader` names where it was: the room's own choice where it has one, else
/// that person's, else its service's.
pub async fn keeps<C: ConnectionTrait>(
  db: &C,
  service: &str,
  reader: Option<i64>,
  chat_id: i64,
) -> Result<bool, Fault> {
  match (room_choice(db, chat_id).await?, reader) {
    (Some(keep), _) => Ok(keep),
    (None, Some(account)) => account_keeps(db, account, service).await,
    (None, None) => service_keeps(db, service).await,
  }
}
