//! A room added from a chat service kept with no mode: who answers it is the one rule every room is answered by,
//! and a room added to be kept and never answered is denied on the listen list instead (`docs/receiver.md`,
//! 「Adding a room」; `docs/wake.md`, 「Who reaches the session」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261201_000064_added_rooms";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("added_rooms.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("added_rooms.down.sql"))
      .await?;
    Ok(())
  }
}
