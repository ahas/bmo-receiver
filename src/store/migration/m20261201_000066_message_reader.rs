//! The person's account whose messenger account carried a message in, where a chat service read the room through
//! that person's own account (`docs/receiver.md`, 「A room read through a person's account」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261201_000066_message_reader";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("message_reader.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("message_reader.down.sql"))
      .await?;
    Ok(())
  }
}
