//! The two tables of the instruction staging that no part of the service reads or writes any more.

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261211_000081_instruction_tables_dropped";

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
      .execute_unprepared(include_str!("instruction_tables_dropped.sql"))
      .await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("instruction_tables_dropped.down.sql"))
      .await?;
    Ok(())
  }
}
