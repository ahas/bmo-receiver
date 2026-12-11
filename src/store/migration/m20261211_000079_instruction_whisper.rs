//! Whether a quiet instruction is a whisper (`docs/messages.md`, 「The line grammar」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261211_000079_instruction_whisper";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("instruction_whisper.sql"))
      .await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("instruction_whisper.down.sql"))
      .await?;
    Ok(())
  }
}
