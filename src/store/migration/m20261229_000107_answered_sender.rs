//! Whose words alone an agent's line answered (`docs/messages.md`, 「What was said elsewhere」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261229_000107_answered_sender";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("answered_sender.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("answered_sender.down.sql"))
      .await?;
    Ok(())
  }
}
