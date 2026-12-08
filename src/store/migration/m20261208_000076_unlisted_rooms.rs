//! The rooms the console leaves off its room list (`docs/api.md`, 「Rooms」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261208_000076_unlisted_rooms";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("unlisted_rooms.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("unlisted_rooms.down.sql"))
      .await?;
    Ok(())
  }
}
