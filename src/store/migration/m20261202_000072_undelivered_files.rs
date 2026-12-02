//! The files a message carried that a chat service did not take, held beside the reason as data of their own
//! (`docs/receiver.md`, 「A room's chat providers」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261202_000072_undelivered_files";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("undelivered_files.sql"))
      .await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("undelivered_files.down.sql"))
      .await?;
    Ok(())
  }
}
