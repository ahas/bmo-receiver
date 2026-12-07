//! How many people other than its sender have read a message, as each chat service of its room told it
//! (`docs/messages.md`, 「Read counts」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261207_000074_read_counts";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("read_counts.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("read_counts.down.sql"))
      .await?;
    Ok(())
  }
}
