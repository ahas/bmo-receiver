//! What the room's session is told after the owner changed one of its settings: a voiced notice
//! (docs/voiced-notices.md), queued on the receiver's instructions for the instruction pass to hand over. The facts
//! are the setting's code, written alone as the row's text.

use receiver_codes::SettingFact;
use sea_orm::{DatabaseConnection, TransactionTrait};

use crate::{Fault, now_ms, run};

/// The kind an acknowledgement's row stands under: one per setting.
pub fn kind(fact: &SettingFact) -> String {
  format!("setting:{}", fact.setting())
}

/// The acknowledgement queued for the agent's session in the room, in place of one of the same setting not yet
/// handed over.
pub async fn queue(
  db: &DatabaseConnection,
  agent: &str,
  chat_id: i64,
  fact: &SettingFact,
) -> Result<(), Fault> {
  let kind = kind(fact);
  let now = now_ms();
  let text = fact.to_string();
  let transaction = db.begin().await.map_err(Fault::from)?;

  run(
    &transaction,
    r#"UPDATE "instructions" SET "delivered_at" = $3, "let_go" = $4
       WHERE "chat_id" = $1 AND "kind" = $2 AND "delivered_at" IS NULL AND "handed_at" IS NULL"#,
    vec![
      chat_id.into(),
      kind.clone().into(),
      now.into(),
      crate::chat::instructions::why::REPLACED.into(),
    ],
  )
  .await?;
  run(
    &transaction,
    r#"INSERT INTO "instructions" ("agent", "chat_id", "text", "created_at", "kind", "via", "events", "rides", "ride_until")
       VALUES ($1, $2, $3, $4, $5, NULL, '', 0, NULL)"#,
    vec![
      agent.into(),
      chat_id.into(),
      text.into(),
      now.into(),
      kind.into(),
    ],
  )
  .await?;
  transaction.commit().await.map_err(Fault::from)?;

  Ok(())
}
