//! The moment a closed road first held a word back, kept for each agent (`docs/store.md`, 「The settings」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20270101_000118_held_since_by_agent";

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
      .execute_unprepared(include_str!("held_since_by_agent.sql"))
      .await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("held_since_by_agent.down.sql"))
      .await?;
    Ok(())
  }
}
