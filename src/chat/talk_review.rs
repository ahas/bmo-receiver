//! What a live talk is looked back over by (docs/messages.md, 「What a talk is looked back over by」): its review row and the
//! traces of what went wrong in it. A trace holds a kind, a code and numbers, never a word that was said, and one
//! that cannot be written holds nothing up: the journal is told.

pub mod due;
pub mod findings;
pub mod pause;

use sea_orm::DatabaseConnection;
use serde_json::{Map, Value};
use strum::IntoStaticStr;

use crate::{Fault, now_ms, one, run};

/// What a trace tells of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, IntoStaticStr)]
#[strum(serialize_all = "kebab-case")]
pub enum Kind {
  /// A line taken back before it was heard.
  TakenBack,
  /// A `speak` refused.
  Refused,
  /// Words that were not said aloud.
  Unsaid,
  /// The voice a line was said over.
  Voice,
  /// A line whose sound the listener's screen could not play through.
  VoiceFault,
}

/// One thing that went wrong in a talk, or the voice of one of its lines.
pub struct Trace<'a> {
  pub room: i64,
  pub talk: &'a str,
  pub line: Option<i64>,
  pub kind: Kind,
  pub code: &'a str,
  pub numbers: &'a [(&'static str, i64)],
}

impl Trace<'_> {
  fn detail(&self) -> String {
    let numbers: Map<String, Value> =
      self.numbers.iter().map(|&(name, number)| (name.to_owned(), number.into())).collect();

    Value::Object(numbers).to_string()
  }

  fn values(&self) -> Vec<sea_orm::Value> {
    vec![
      self.room.into(),
      self.talk.into(),
      self.line.into(),
      <&str>::from(self.kind).into(),
      self.code.into(),
      self.detail().into(),
      now_ms().into(),
    ]
  }
}

/// The talk's review row, its lines those written after the room's latest now; a talk already on one keeps it.
pub async fn opened(db: &DatabaseConnection, talk: &str, room: i64, agent: &str, account: i64) {
  let written = run(
    db,
    r#"INSERT INTO "live_talk_reviews" ("talk", "chat_id", "agent", "account", "first_line", "opened_at")
       VALUES ($1, $2, $3, $4,
         (SELECT "message_id" FROM "messages" WHERE "chat_id" = $2 ORDER BY "rowid" DESC LIMIT 1), $5)
       ON CONFLICT ("talk") DO NOTHING"#,
    vec![talk.into(), room.into(), agent.into(), account.into(), now_ms().into()],
  )
  .await;

  if let Err(why) = written {
    eprintln!("chat {room}: the talk will not be looked back over, its row not kept: {}", why.detail);
  }
}

/// The trace kept.
pub async fn trace(db: &DatabaseConnection, trace: Trace<'_>) {
  let written = run(
    db,
    r#"INSERT INTO "live_talk_traces" ("chat_id", "talk", "message_id", "kind", "code", "detail", "at")
       VALUES ($1, $2, $3, $4, $5, $6, $7)"#,
    trace.values(),
  )
  .await;

  if let Err(why) = written {
    eprintln!(
      "chat {}: the trace {} {} of the talk was not kept: {}",
      trace.room,
      <&str>::from(trace.kind),
      trace.code,
      why.detail
    );
  }
}

/// The trace kept where the talk holds none of the same line, kind, code and place (`atMs`).
pub async fn trace_once(db: &DatabaseConnection, trace: Trace<'_>) -> Result<(), Fault> {
  run(
    db,
    r#"INSERT INTO "live_talk_traces" ("chat_id", "talk", "message_id", "kind", "code", "detail", "at")
       SELECT $1, $2, $3, $4, $5, $6, $7 WHERE NOT EXISTS (SELECT 1 FROM "live_talk_traces"
         WHERE "talk" = $2 AND "message_id" IS NOT DISTINCT FROM $3 AND "kind" = $4 AND "code" = $5
           AND "detail"::jsonb -> 'atMs' IS NOT DISTINCT FROM $6::jsonb -> 'atMs')"#,
    trace.values(),
  )
  .await
  .map(drop)
}

/// When the talk was first opened, none for a talk with no review row.
pub async fn opened_at(db: &DatabaseConnection, talk: &str) -> Result<Option<i64>, Fault> {
  let row = one(
    db,
    r#"SELECT "opened_at" FROM "live_talk_reviews" WHERE "talk" = $1"#,
    vec![talk.into()],
  )
  .await?;

  Ok(row.map(|row| row.try_get("", "opened_at")).transpose()?)
}
