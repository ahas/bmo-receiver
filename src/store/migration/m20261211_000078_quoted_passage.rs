//! The part of an answered message a reply quotes, kept beside the number of the message it answers (`docs/store.md`,
//! 「The tables」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261211_000078_quoted_passage";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("quoted_passage.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("quoted_passage.down.sql"))
      .await?;
    Ok(())
  }
}
