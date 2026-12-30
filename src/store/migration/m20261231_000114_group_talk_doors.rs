//! Invitations and guests' links of talks of several (`docs/messages.md`, 「The talk of several」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261231_000114_group_talk_doors";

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
      .execute_unprepared(include_str!("group_talk_doors.sql"))
      .await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("group_talk_doors.down.sql"))
      .await?;
    Ok(())
  }
}
