//! A room that keeps a program of its own, and a room's brief (`docs/unified-bmo.md`, 「A room with a program of
//! its own」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261204_000073_room_programs";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("room_programs.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("room_programs.down.sql"))
      .await?;
    Ok(())
  }
}
