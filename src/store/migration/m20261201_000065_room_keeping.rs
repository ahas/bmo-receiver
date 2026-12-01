//! The owner's choice whether a room that stands on no list is kept, for each chat service and for one room
//! (`docs/receiver.md`, 「Keeping a room never added」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261201_000065_room_keeping";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("room_keeping.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("room_keeping.down.sql"))
      .await?;
    Ok(())
  }
}
