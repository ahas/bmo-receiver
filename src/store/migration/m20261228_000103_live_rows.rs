//! The indexes of the lines a live talk kept (`docs/store.md`, 「The database」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261228_000103_live_rows";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("live_rows.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("live_rows.down.sql")).await?;
    Ok(())
  }
}
