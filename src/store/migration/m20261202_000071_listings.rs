//! What each chat service last listed, kept so a reading answers off it and the list is read again beside the
//! reading (`docs/receiver.md`, 「A listing is read beside the call」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261202_000071_listings";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("listings.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("listings.down.sql")).await?;
    Ok(())
  }
}
