//! The lines already taken back in a live talk, marked as such (`docs/messages.md`, 「The live talk」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261228_000105_taken_back_lines";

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
      .execute_unprepared(include_str!("taken_back_lines.sql"))
      .await?;
    Ok(())
  }

  // A marked row is deleted as it was, and the mark says only what was already so.
  async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
    Ok(())
  }
}
