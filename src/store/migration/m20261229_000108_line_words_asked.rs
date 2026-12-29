//! When a line's words were last asked for by its sound button (`docs/store.md`, 「The tables」).

use sea_orm_migration::prelude::*;

pub const NAME: &str = "m20261229_000108_line_words_asked";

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
      .execute_unprepared(include_str!("line_words_asked.sql"))
      .await?;
    Ok(())
  }

  async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
    manager
      .get_connection()
      .execute_unprepared(include_str!("line_words_asked.down.sql"))
      .await?;
    Ok(())
  }
}
