//! Taking back a room's lines the record misfiled as an agent's (docs/messages.md, 「The archive」; docs/api.md,
//! 「Messages」), through the receiver's own record and, when files are asked, its chat service.

use axum::extract::State;
use receiver_client::LineMend;

use super::{Answered, Served, answered, read, store};
use crate::receiver::Receiver;
use crate::receiver::line_mends;
use crate::routes::writable::WritableRoom;

/// `POST /rooms/{roomId}/line-mends`: the misfiled rows the pass reached, oldest first, each with what it took
/// off the row and what its road answered for its files; an empty body mends without asking files.
pub async fn mend(State(served): State<Served>, writable: WritableRoom) -> Answered {
  let room = writable.room;
  let body = writable.writer.body();
  let asked = match body.is_empty() {
    true => LineMend::default(),
    false => read::<LineMend>(body)?,
  };
  let receiver: Receiver = (*served.receiver).clone();

  match line_mends::mend(&receiver, room, &asked).await {
    Ok(mends) => answered(serde_json::to_value(mends).unwrap_or_default()),
    Err(why) => Err(store(why)),
  }
}
