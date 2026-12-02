//! Why a message said on this side did not go to one of its room's chat services (`docs/receiver.md`, 「A room's chat
//! providers」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261202_000069_undelivered";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("undelivered.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("undelivered.down.sql"))
      .await?;
    Ok(())
  }
}
