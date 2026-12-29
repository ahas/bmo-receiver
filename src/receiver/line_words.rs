//! The words made for a line, kept so every road says the same ones (`docs/voiced-notices.md`, 「The words a text
//! is said in」).

use room_calls::output_language::Language;
use sea_orm::DatabaseConnection;
use sha2::{Digest, Sha256};

use crate::{Fault, now_ms, one, run};

// Raised where words made under earlier rules are not to be said again; their rows stay.
const RULES_EDITION: u8 = 2;

/// What tells one text said in one language, under the rules now held, from another.
pub fn said_hash(language: Option<Language>, text: &str) -> String {
  let mut hasher = Sha256::new();

  hasher.update([RULES_EDITION]);
  hasher.update(language.map_or("", Language::code));
  hasher.update([0]);
  hasher.update(text);

  hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The words kept for `text` of a message said in `language`.
pub async fn kept(
  db: &DatabaseConnection,
  (room, message): (i64, i64),
  language: Option<Language>,
  text: &str,
) -> Result<Option<String>, Fault> {
  let row = one(
    db,
    r#"SELECT "words" FROM "spoken_line_words"
       WHERE "chat_id" = $1 AND "message_id" = $2 AND "said_hash" = $3"#,
    vec![room.into(), message.into(), said_hash(language, text).into()],
  )
  .await?;

  row.map(|row| row.try_get("", "words").map_err(Fault::from)).transpose()
}

/// Keeps `words` for a message still standing; the first kept stands.
pub async fn keep(
  db: &DatabaseConnection,
  (room, message): (i64, i64),
  language: Option<Language>,
  text: &str,
  words: &str,
) -> Result<(), Fault> {
  run(
    db,
    r#"INSERT INTO "spoken_line_words" ("chat_id", "message_id", "said_hash", "words", "at")
       SELECT "chat_id", "message_id", $3, $4, $5 FROM "messages"
       WHERE "chat_id" = $1 AND "message_id" = $2 AND "deleted_at" IS NULL
       FOR SHARE
       ON CONFLICT ("chat_id", "message_id", "said_hash") DO NOTHING"#,
    vec![
      room.into(),
      message.into(),
      said_hash(language, text).into(),
      words.into(),
      now_ms().into(),
    ],
  )
  .await
  .map(drop)
}

/// Marks the words kept for `text` as asked for by a sound button pressed at `at`.
pub async fn asked(
  db: &DatabaseConnection,
  (room, message): (i64, i64),
  language: Option<Language>,
  text: &str,
  at: i64,
) -> Result<(), Fault> {
  run(
    db,
    r#"UPDATE "spoken_line_words" SET "asked_at" = GREATEST("asked_at", $4)
       WHERE "chat_id" = $1 AND "message_id" = $2 AND "said_hash" = $3"#,
    vec![room.into(), message.into(), said_hash(language, text).into(), at.into()],
  )
  .await
  .map(drop)
}

/// Whether a sound button asked for words of the room's at `since` or later.
pub async fn asked_since(db: &DatabaseConnection, room: i64, since: i64) -> Result<bool, Fault> {
  let row = one(
    db,
    r#"SELECT 1 FROM "spoken_line_words" WHERE "chat_id" = $1 AND "asked_at" >= $2 LIMIT 1"#,
    vec![room.into(), since.into()],
  )
  .await?;

  Ok(row.is_some())
}

/// Lets go of the words kept for a message, as its words change or it is deleted.
pub async fn forget(db: &DatabaseConnection, room: i64, message: i64) -> Result<(), Fault> {
  run(
    db,
    r#"DELETE FROM "spoken_line_words" WHERE "chat_id" = $1 AND "message_id" = $2"#,
    vec![room.into(), message.into()],
  )
  .await
  .map(drop)
}
