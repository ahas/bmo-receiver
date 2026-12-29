//! The lines of a live talk that held a person's words and an agent's under one number, told apart
//! (`docs/messages.md`, 「The live talk」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261230_000110_mixed_lines";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("mixed_lines.sql")).await?;
    Ok(())
  }

  // The two lines stand as they were said, which nothing is to mix again.
  async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
    Ok(())
  }
}
