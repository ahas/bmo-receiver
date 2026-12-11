//! Each room's avatar switch (`docs/receiver.md`, 「A room's avatar switch」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261209_000077_avatar_rooms";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("avatar_rooms.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("avatar_rooms.down.sql"))
      .await?;
    Ok(())
  }
}
