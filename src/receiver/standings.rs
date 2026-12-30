//! The record of where a supervisor's account stood in a room and went from it (docs/wake.md, 「Who reaches the
//! session」): one row for each room, supervisor and chat service, with when it was last seen standing there, when
//! it left, and whether the room named it as it left.

use sea_orm::ConnectionTrait;

use crate::{Fault, all, run};

/// The supervisors recorded as gone from a room on the chat service under `service`.
pub async fn gone<C: ConnectionTrait>(db: &C, chat_id: i64, service: &str) -> Result<Vec<String>, Fault> {
  let rows = all(
    db,
    r#"SELECT "supervisor" FROM "supervisor_standings"
       WHERE "chat_id" = $1 AND "service" = $2 AND "left_at" IS NOT NULL ORDER BY "supervisor""#,
    vec![chat_id.into(), service.into()],
  )
  .await?;

  Ok(rows.iter().map(|row| row.try_get("", "supervisor")).collect::<Result<_, _>>()?)
}

/// A supervisor's account written as standing in a room at `at`, in epoch milliseconds, gone from it no longer.
pub async fn record_stood<C: ConnectionTrait>(
  db: &C,
  chat_id: i64,
  supervisor: &str,
  service: &str,
  at: i64,
) -> Result<(), Fault> {
  run(
    db,
    r#"INSERT INTO "supervisor_standings" ("chat_id", "supervisor", "service", "stood_at") VALUES ($1, $2, $3, $4)
       ON CONFLICT ("chat_id", "supervisor", "service") DO UPDATE SET "stood_at" = $4, "left_at" = NULL"#,
    vec![chat_id.into(), supervisor.into(), service.into(), at.into()],
  )
  .await?;

  Ok(())
}

/// A supervisor's account written as gone from a room at `at`, in epoch milliseconds, `named` saying whether the
/// room named it then.
pub async fn record_left<C: ConnectionTrait>(
  db: &C,
  chat_id: i64,
  supervisor: &str,
  service: &str,
  named: bool,
  at: i64,
) -> Result<(), Fault> {
  run(
    db,
    r#"INSERT INTO "supervisor_standings" ("chat_id", "supervisor", "service", "stood_at", "left_at", "named")
       VALUES ($1, $2, $3, $4, $4, $5)
       ON CONFLICT ("chat_id", "supervisor", "service") DO UPDATE SET "left_at" = $4, "named" = $5"#,
    vec![chat_id.into(), supervisor.into(), service.into(), at.into(), named.into()],
  )
  .await?;

  Ok(())
}
