//! The moves of a room onto another number: what each is, the number every message took and every row as it stood
//! before (`docs/receiver.md`, 「A room given another number」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261202_000068_room_moves";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("room_moves.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("room_moves.down.sql")).await?;
    Ok(())
  }
}
