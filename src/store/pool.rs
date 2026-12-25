//! The pools the receiver opens on its database, and the readings of its rooms' rows (`docs/store.md`,
//! 「The database」).

use sea_orm::{ConnectionTrait, Value};
use sqlx::postgres::PgPoolOptions;

pub use bmo_app_store::connect;

bmo_app_store::fault!("the receiver's database");

/// The rooms a statement answers, one `chat_id` a row.
pub async fn chat_ids<C: ConnectionTrait, S: FromIterator<i64>>(
  db: &C,
  sql: &str,
  values: Vec<Value>,
) -> Result<S, Fault> {
  all(db, sql, values)
    .await?
    .iter()
    .map(|row| row.try_get::<i64>("", "chat_id").map_err(Fault::from))
    .collect()
}

/// Whether a table holds a row of the room.
pub async fn holds_room<C: ConnectionTrait>(
  db: &C,
  table: &'static str,
  chat_id: i64,
) -> Result<bool, Fault> {
  let sql = format!(r#"SELECT 1 AS "held" FROM "{table}" WHERE "chat_id" = $1 LIMIT 1"#);

  Ok(one(db, &sql, vec![chat_id.into()]).await?.is_some())
}

/// The room's row of a table of `chat_id` and `set_at`, standing or gone.
pub async fn set_room<C: ConnectionTrait>(
  db: &C,
  table: &'static str,
  chat_id: i64,
  present: bool,
  now: i64,
) -> Result<(), Fault> {
  if present {
    let sql = format!(
      r#"INSERT INTO "{table}" ("chat_id", "set_at") VALUES ($1, $2) ON CONFLICT ("chat_id") DO NOTHING"#
    );

    run(db, &sql, vec![chat_id.into(), now.into()]).await?;
  } else {
    let sql = format!(r#"DELETE FROM "{table}" WHERE "chat_id" = $1"#);

    run(db, &sql, vec![chat_id.into()]).await?;
  }

  Ok(())
}

/// A pool of at most `max` connections on the database, which never hands out a connection opened
/// before the database's shape last moved under this process, and closes none for its age or for standing
/// idle. With either limit set the pool library runs a task that walks the idle connections as many times
/// as its idle count reads, and that count is written after a connection is already back in the queue: read
/// between the two it is one below nought, and the task then walks without end on one core.
pub fn pool(max: u32) -> PgPoolOptions {
  bmo_app_store::pool(max).idle_timeout(None).max_lifetime(None)
}
