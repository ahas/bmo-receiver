//! The parts of a live talk kept without a number, numbered (`docs/messages.md`, 「Sounds」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261229_000109_numbered_parts";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("numbered_parts.sql")).await?;
    Ok(())
  }

  // The hearing gives no negative number, so a number given here stands for nothing else.
  async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
    Ok(())
  }
}
