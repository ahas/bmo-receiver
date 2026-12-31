//! What was said in voice messages, in writing (docs/api.md, 「Messages」).

use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{MethodRouter, post};
use receiver_client::{SpokenLines, SpokenLinesAsked};
use receiver_policy::spoken_words::SPOKEN_WORDS;

use super::{Answered, Served, answered, read, refused, store};
use crate::receiver::{Receiver, mended_words};

/// The route's line in the receiver's table.
pub(super) fn route() -> (&'static str, &'static str, MethodRouter<Served>) {
  ("POST", "/spoken-lines", post(of))
}

/// `POST /spoken-lines`: the voice messages among those named, with their words and their recordings.
async fn of(State(served): State<Served>, body: Bytes) -> Answered {
  let asked = read::<SpokenLinesAsked>(&body)?;

  if asked.lines.len() > SPOKEN_WORDS.lines_per_request {
    let why = format!("At most {} lines are read in one request.", SPOKEN_WORDS.lines_per_request);

    return Err(refused(StatusCode::BAD_REQUEST, "bad-request", &why));
  }

  let receiver: Receiver = (*served.receiver).clone();
  let wait = asked.wait.then(|| Duration::from_secs(SPOKEN_WORDS.wait_seconds));
  let lines = mended_words::lines(&receiver, asked.room, &asked.lines, wait).await.map_err(store)?;

  answered(serde_json::to_value(SpokenLines { lines }).unwrap_or_default())
}
