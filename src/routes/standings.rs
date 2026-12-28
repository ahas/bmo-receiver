//! Where the agent's work stands (docs/api.md, 「Messages」; docs/messages.md, 「Where the work stands」), asked
//! by an agent's own round, which names no room: the room its round works in decides what it may hear.

use axum::{body::Bytes, extract::State, http::StatusCode};
use room_calls::sends::Asker;
use serde::Deserialize;

use super::{Answered, Served, answered, read, refused};
use crate::chat::{handed, standing};

#[derive(Deserialize)]
struct Ask {
  asker: Asker,
}

/// `POST /standings`: `asker`, answered with the agent's items that the asking round may hear, by where they stand.
pub async fn standings(State(served): State<Served>, body: Bytes) -> Answered {
  let asked = read::<Ask>(&body)?;
  let receiver = (*served.receiver).clone();
  let round = handed::own_round(&receiver, &asked.asker)
    .then(|| asked.asker.agent_name.as_deref().zip(handed::round_room(&asked.asker)))
    .flatten();
  let Some((agent, room)) = round else {
    return Err(refused(
      StatusCode::FORBIDDEN,
      "not-own-round",
      "Only an agent's own round reads where its work stands",
    ));
  };
  let standing = standing::read(&receiver, agent.trim(), room).await.map_err(|why| {
    refused(
      StatusCode::BAD_GATEWAY,
      "upstream-failed",
      &format!("Where the work stands was not read: {why}"),
    )
  })?;

  answered(serde_json::json!(standing))
}
