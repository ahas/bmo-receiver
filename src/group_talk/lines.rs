//! Which messages were lines of a talk of several, kept so that each goes to other servers marked as one.

use std::collections::BTreeSet;

use sea_orm::DatabaseConnection;

use crate::{Fault, all, one, run};

/// A line's place in its talk.
pub struct Line {
  pub seat: u32,
  pub more: bool,
  pub at: i64,
  /// The talk an invitation asks into.
  pub invite: Option<i64>,
  /// The name a guest by link said it under.
  pub guest: Option<String>,
}

pub async fn keep(db: &DatabaseConnection, chat: i64, message: i64, line: &Line) -> Result<(), Fault> {
  run(
    db,
    r#"INSERT INTO "group_talk_lines" ("chat_id", "message_id", "seat", "more", "said_at", "invite", "guest")
         VALUES ($1, $2, $3, $4, $5, $6, $7) ON CONFLICT DO NOTHING"#,
    vec![
      chat.into(),
      message.into(),
      i64::from(line.seat).into(),
      line.more.into(),
      line.at.into(),
      line.invite.into(),
      line.guest.clone().into(),
    ],
  )
  .await
  .map(drop)
}

pub async fn of(db: &DatabaseConnection, chat: i64, message: i64) -> Result<Option<Line>, Fault> {
  let row = one(
    db,
    r#"SELECT "seat", "more", "said_at", "invite", "guest" FROM "group_talk_lines" WHERE "chat_id" = $1 AND "message_id" = $2"#,
    vec![chat.into(), message.into()],
  )
  .await?;

  row
    .map(|row| {
      Ok(Line {
        seat: u32::try_from(row.try_get::<i64>("", "seat")?).unwrap_or_default(),
        more: row.try_get("", "more")?,
        at: row.try_get("", "said_at")?,
        invite: row.try_get("", "invite")?,
        guest: row.try_get("", "guest")?,
      })
    })
    .transpose()
}

/// The room's messages that were lines of a talk.
pub async fn messages(db: &DatabaseConnection, chat: i64) -> Result<BTreeSet<i64>, Fault> {
  let sql = r#"SELECT "message_id" FROM "group_talk_lines" WHERE "chat_id" = $1"#;
  let rows = all(db, sql, vec![chat.into()]).await?;

  rows.iter().map(|row| Ok(row.try_get("", "message_id")?)).collect()
}
