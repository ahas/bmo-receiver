//! What the receiver keeps of each person's own messenger accounts: their own choice whether the rooms their account
//! on a chat service reads, standing on no list, are kept (`docs/receiver.md`, 「Keeping a room never added」), and the
//! account a room was added through (「Adding a room」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261201_000067_person_accounts";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("person_accounts.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("person_accounts.down.sql"))
      .await?;
    Ok(())
  }
}
