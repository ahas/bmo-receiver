//! A live talk's records kept by room and supervisor (`docs/messages.md`, 「The live talk」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261231_000111_talks_by_supervisor";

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
      .execute_unprepared(include_str!("talks_by_supervisor.sql"))
      .await?;
    Ok(())
  }

  async fn down(&self, _manager: &SchemaManager) -> Result<(), DbErr> {
    Ok(())
  }
}
