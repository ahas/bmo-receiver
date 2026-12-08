//! The account that added each room from a chat service, an owner of the room (`docs/receiver.md`, 「Adding a
//! room」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261208_000075_added_by";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("added_by.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("added_by.down.sql")).await?;
    Ok(())
  }
}
