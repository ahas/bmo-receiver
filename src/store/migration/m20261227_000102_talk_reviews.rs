//! The live talks to be looked back over and what went wrong in each (`docs/store.md`, 「The tables」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261227_000102_talk_reviews";

pub struct Migration;

impl MigrationName for Migration {
  fn name(&self) -> &str {
    NAME
  }
}

#[async_trait::async_trait]
impl MigrationTrait for Migration {
  async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager.get_connection().execute_unprepared(include_str!("talk_reviews.sql")).await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("talk_reviews.down.sql"))
      .await?;
    Ok(())
  }
}
