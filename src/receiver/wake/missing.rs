//! A deployment whose default answerer the agency registers no supervisor under yet (docs/wake.md, 「No
//! supervisor yet」): each room is told so once, until the supervisor is added.

use receiver_codes::FixedLine;

use super::agents;
use crate::receiver::Receiver;
use crate::store::settings;
use crate::{Fault, run};

// The settings key marking a room as told, before the room's number.
const TOLD: &str = "supervisor_missing_told:";

/// Whether the agency is known to register no supervisor under `name`, the default answerer's: false where the
/// name is another's and where the list cannot be read.
pub async fn default_missing(receiver: &Receiver, name: &str) -> bool {
  if name != receiver.default_answerer() || !matches!(agents::registered(receiver, name).await, Ok(None)) {
    return false;
  }

  receiver.forget_agents();

  matches!(agents::registered(receiver, name).await, Ok(None))
}

/// The room told that no supervisor stands yet, unless it was told already; a line that goes unsaid is owed
/// again.
pub async fn tell(receiver: &Receiver, chat_id: i64) -> Result<(), Fault> {
  let key = format!("{TOLD}{chat_id}");
  let claimed = run(
    receiver.db(),
    r#"INSERT INTO "settings" ("key", "value") VALUES ($1, '1') ON CONFLICT ("key") DO NOTHING"#,
    vec![key.clone().into()],
  )
  .await?;

  if claimed == 0 {
    return Ok(());
  }

  match receiver.speech().say_line(chat_id, &FixedLine::SupervisorMissing).await {
    Ok(Some(_)) => return Ok(()),
    Ok(None) => {}
    Err(why) => eprintln!("chat {chat_id}: the supervisor-missing line was not said: {why}"),
  }

  settings::forget(receiver.db(), &key).await
}

/// Every room's mark taken away, once the default answerer's supervisor stands.
pub async fn forget_told(receiver: &Receiver) -> Result<(), Fault> {
  for (room, _) in settings::named(receiver.db(), TOLD).await? {
    settings::forget(receiver.db(), &format!("{TOLD}{room}")).await?;
  }

  Ok(())
}
