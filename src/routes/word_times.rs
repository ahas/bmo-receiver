//! When each word of a spoken message is said (docs/api.md, 「Messages」), for the console's text to follow the
//! sound.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde_json::json;

use super::{Answered, Served, answered, refused, store};
use crate::Fault;
use crate::receiver::word_times::{self, Missed};
use crate::receiver::{Receiver, reads};

pub async fn read(State(served): State<Served>, Path((room, message)): Path<(i64, i64)>) -> Answered {
  let receiver: Receiver = (*served.receiver).clone();

  if reads::message_of(receiver.db(), room, message).await.map_err(store)?.is_none() {
    return Err(refused(
      StatusCode::NOT_FOUND,
      "not-found",
      &format!("The receiver keeps no message {message} in room {room}."),
    ));
  }

  match word_times::of(&receiver, room, message).await {
    Ok(marks) => answered(json!({ "marks": marks })),
    Err(Missed::Away(why) | Missed::Refused(why)) => {
      Err(refused(StatusCode::BAD_GATEWAY, "upstream-failed", &why))
    }
    Err(Missed::Failed(why)) => Err(store(Fault::new(why))),
  }
}
