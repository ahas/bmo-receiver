//! Whether a moved room held nothing but its title, and a secret taken out of either copy of a moved message taken out
//! of the one that stands (`docs/receiver.md`, 「A room given another number」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261202_000070_room_moves_bare";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("room_moves_bare.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("room_moves_bare.down.sql"))
      .await?;
    Ok(())
  }
}
