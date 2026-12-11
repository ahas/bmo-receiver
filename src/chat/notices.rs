//! Every line the system says in a chat on its own account (docs/voiced-notices.md): the fact handed to the room's
//! own voice as one quiet instruction row, written alone as one English line. Each producer owns the fact it writes.

use super::instructions::{Queued, queue};
use crate::now_ms;
use crate::receiver::wake::agents::voice_of;
use crate::receiver::{NotReceived, Receiver};

/// What a notice hands the room's voice: the fact as the producer recorded it, the kind it stands under, which a
/// newer notice of the same kind replaces while it waits, and, where it waits for the round after rather than
/// opening one, how long it rides.
#[derive(Debug, Clone)]
pub struct Voiced {
  pub fact: String,
  pub kind: Option<String>,
  pub events: Vec<String>,
  pub rides_ms: Option<i64>,
}

/// The notice queued for the session of the room's voice, in place of one of the same kind not yet handed over;
/// its row.
pub async fn queue_notice(receiver: &Receiver, chat_id: i64, notice: &Voiced) -> Result<i64, NotReceived> {
  let now = now_ms();
  let voice = voice_of(receiver, chat_id, crate::listings::Asked::Notice).await?;
  let queued = Queued {
    kind: notice.kind.as_deref(),
    events: notice.events.clone(),
    rides_until_ms: notice.rides_ms.map(|ride| now + ride),
    sort: Some("notice"),
    summary: Some(notice.fact.trim()),
    ..Queued::default()
  };

  Ok(queue(receiver.db(), voice.as_ref(), chat_id, notice.fact.trim(), &queued).await?)
}
