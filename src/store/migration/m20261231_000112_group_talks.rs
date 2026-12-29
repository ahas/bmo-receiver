//! The talks of several (`docs/messages.md`, 「The talk of several」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261231_000112_group_talks";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("group_talks.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("group_talks.down.sql"))
      .await?;
    Ok(())
  }
}
