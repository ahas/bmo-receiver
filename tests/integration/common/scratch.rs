//! An empty receiver database of a test's own on the suite's PostgreSQL server: the receiver's migrations run once
//! per test process into a template database, and each test is handed a copy of it, made by the base library's
//! databases. The guard a test holds is `common::Scratch`.
//!
//! A drop can hold for minutes on an idle server, so neither making a database nor a test's end waits on one past
//! a bound: the sweep of what dead processes left goes on a thread of its own.

use std::time::Duration;

use bmo_app_testing::postgres::{Databases, address_of, drop_apart};
use bmo_receiver::store::migration::Migrator;
use sea_orm::{ConnectOptions, Database, DatabaseConnection};
use sea_orm_migration::MigratorTrait;

// How long a test waits for its copy's drop before the drop goes on behind it.
const DROP_BOUND: Duration = Duration::from_secs(10);

static DATABASES: Databases = Databases::new("receiver_rs_tmpl_", "receiver_rs_copy_").sweeping_behind();

/// A connection to a database of the test server.
pub async fn connect(database: &str) -> DatabaseConnection {
  let mut options = ConnectOptions::new(address_of(database));

  options.sqlx_logging(false).max_connections(4);

  Database::connect(options).await.unwrap()
}

/// A new copy of this process's migrated, empty database; its name.
pub async fn copy() -> String {
  DATABASES
    .copy(|name| async move {
      let db = connect(&name).await;

      Migrator::up(&db, None).await.unwrap();
      db.close().await.unwrap();
    })
    .await
}

/// A new database with nothing in it, not even the migrator's record; its name.
pub async fn blank() -> String {
  DATABASES.blank().await
}

/// A copy dropped, its connections ended with it; what kept it standing where it could not be.
pub fn drop_copy(database: String) -> Result<(), String> {
  drop_apart(database, Some(DROP_BOUND))
}
