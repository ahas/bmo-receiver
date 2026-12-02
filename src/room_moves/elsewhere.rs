//! What the stores of the units told of no moved room hold of one (docs/receiver.md, 「A room given another number」):
//! each is read, never written, before a room moves, since a row one of them held would be left naming a room that
//! stands no longer.

use std::path::{Path, PathBuf};
use std::str::FromStr;

use futures_util::future::BoxFuture;
use receiver_policy::room_moves::{ROOM_MOVES, Store, StoreAt};
use serde::Serialize;
use sqlx::postgres::{PgConnectOptions, PgConnection};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::{ConnectOptions, Connection};

/// PostgreSQL's code for a database that does not stand.
const NO_DATABASE: &str = "3D000";

/// How many rows of one store name a room.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HeldBy {
  pub unit: String,
  pub rows: i64,
}

/// What other units hold of a room that no telling reaches.
pub trait Elsewhere: Send + Sync {
  /// How many rows each store holds of the room, or why one could not be read.
  fn held(&self, room: i64) -> BoxFuture<'_, Result<Vec<HeldBy>, String>>;
}

/// The stores the policy names, each read where it stands.
pub struct Stores {
  /// The receiver's own database, on whose server the others stand.
  database: String,
  data_root: PathBuf,
}

impl Stores {
  pub fn new(database: impl Into<String>, data_root: impl Into<PathBuf>) -> Self {
    Self {
      database: database.into(),
      data_root: data_root.into(),
    }
  }

  async fn rows(&self, store: &Store, room: i64) -> Result<i64, sqlx::Error> {
    match &store.at {
      StoreAt::Database(name) => {
        let options =
          PgConnectOptions::from_str(&self.database)?.database(name).disable_statement_logging();

        let mut reading = match PgConnection::connect_with(&options).await {
          Err(sqlx::Error::Database(why)) if why.code().as_deref() == Some(NO_DATABASE) => return Ok(0),
          opened => opened?,
        };
        let mut rows = 0;

        for (table, column) in &store.holds {
          rows += sqlx::query_scalar::<_, i64>(&counting(table, column))
            .bind(room.to_string())
            .fetch_one(&mut reading)
            .await?;
        }

        reading.close().await?;
        Ok(rows)
      }
      StoreAt::File(file) => {
        let path: &Path = &self.data_root.join(file);

        if !path.exists() {
          return Ok(0);
        }

        let options =
          SqliteConnectOptions::new().filename(path).read_only(true).disable_statement_logging();
        let mut reading = SqliteConnection::connect_with(&options).await?;
        let mut rows = 0;

        for (table, column) in &store.holds {
          rows += sqlx::query_scalar::<_, i64>(&counting(table, column))
            .bind(room.to_string())
            .fetch_one(&mut reading)
            .await?;
        }

        reading.close().await?;
        Ok(rows)
      }
    }
  }
}

// The rows of a table whose column names the room, which it holds as a number or as text.
fn counting(table: &str, column: &str) -> String {
  format!(r#"SELECT COUNT(*) FROM "{table}" WHERE CAST("{column}" AS TEXT) = $1"#)
}

impl Elsewhere for Stores {
  fn held(&self, room: i64) -> BoxFuture<'_, Result<Vec<HeldBy>, String>> {
    Box::pin(async move {
      let mut held = vec![];

      for store in &ROOM_MOVES.stores {
        let rows = self
          .rows(store, room)
          .await
          .map_err(|why| format!("{}'s store was not read: {why}", store.unit))?;

        held.push(HeldBy {
          unit: store.unit.clone(),
          rows,
        });
      }

      Ok(held)
    })
  }
}
