//! The record of where supervisors' accounts stood and went from (`docs/wake.md`, 「Who reaches the session」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261231_000116_supervisor_standings";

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
      .execute_unprepared(include_str!("supervisor_standings.sql"))
      .await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("supervisor_standings.down.sql"))
      .await?;
    Ok(())
  }
}
