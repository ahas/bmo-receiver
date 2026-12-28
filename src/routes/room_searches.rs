//! The search of what was said elsewhere (docs/api.md, 「Messages」; docs/messages.md, 「What was said elsewhere」),
//! asked by an agent's own round, which names no room: the room its round works in decides what it may find.

use axum::{body::Bytes, extract::State, http::StatusCode};
use receiver_policy::chat_round::CHAT_ROUND;
use room_calls::sends::Asker;
use serde::Deserialize;
use serde_json::json;

use super::{Answered, Served, answered, read, refused, store};
use crate::Fault;
use crate::chat::{elsewhere, handed};

#[derive(Deserialize)]
struct Search {
  asker: Asker,
  query: String,
  count: Option<usize>,
}

/// `POST /room-searches`: `asker`, `query` and `count`, answered with the newest messages carrying the query that
/// the asking round may find, oldest first.
pub async fn search(State(served): State<Served>, body: Bytes) -> Answered {
  let asked = read::<Search>(&body)?;
  let receiver = (*served.receiver).clone();
  let round = handed::own_round(&receiver, &asked.asker)
    .then(|| asked.asker.agent_name.as_deref().zip(handed::round_room(&asked.asker)))
    .flatten();
  let Some((agent, room)) = round else {
    return Err(refused(
      StatusCode::FORBIDDEN,
      "not-own-round",
      "Only an agent's own round searches what was said in its rooms",
    ));
  };
  let query = asked.query.trim();

  if query.is_empty() {
    return Err(refused(StatusCode::BAD_REQUEST, "bad-request", "The search names no words"));
  }

  let policy = &CHAT_ROUND.elsewhere;
  let count = asked.count.unwrap_or(policy.search_count).clamp(1, policy.search_most);
  let items = elsewhere::search(&receiver, agent.trim(), room, query, count)
    .await
    .map_err(|why| store(Fault::new(why)))?;

  answered(json!({ "items": items }))
}
