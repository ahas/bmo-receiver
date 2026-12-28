//! The voice briefing's routes (docs/api.md, 「The voice briefing」; docs/voiced-notices.md, 「The voice
//! briefing」): its two switches read and moved one at a time from the console, read with when the whole one was
//! last switched off, an account's choice of how a briefing reads, and a line's full reading asked for from its
//! chip, which writes into the line's room and so is never asked for another account's private room.

use axum::{
  body::Bytes,
  extract::{Path, State},
  http::StatusCode,
};
use receiver_codes::VoiceRefusal;
use serde_json::{Value, json};

use crate::chat::briefing::{self, AUTOPLAY, SWITCH, Unread};
use crate::routes::accounts::account_key;
use crate::routes::writable::WritableRoom;
use crate::routes::{Answered, Refusal, Served, answered, code, refused, store};

async fn standing(served: &Served) -> Answered {
  let (on, autoplay) = briefing::switches(&served.receiver).await;

  let devices_off_at = briefing::off_at(&served.receiver).await.map_err(failed)?;

  answered(json!({ "on": on, "autoplay": autoplay, "devicesOffAt": devices_off_at }))
}

/// `GET /voice-briefing`: both switches as they stand, and when the whole one was last switched off.
pub async fn switches(State(served): State<Served>) -> Answered {
  standing(&served).await
}

/// `PUT /voice-briefing`: exactly one switch moved, answered as `GET` answers.
pub async fn switch(State(served): State<Served>, body: Bytes) -> Answered {
  let asked: Value = serde_json::from_slice(&body).map_err(|_| code(&VoiceRefusal::OneSwitch))?;
  let on = asked.get("on");
  let autoplay = asked.get("autoplay");
  let (key, value) = match (on.map(Value::as_bool), autoplay.map(Value::as_bool)) {
    (Some(Some(value)), None) => (SWITCH, value),
    (None, Some(Some(value))) => (AUTOPLAY, value),
    _ => return Err(code(&VoiceRefusal::OneSwitch)),
  };

  briefing::set(&served.receiver, key, value).await.map_err(failed)?;

  standing(&served).await
}

fn choice(whole: bool) -> Answered {
  answered(json!({ "reading": if whole { "whole" } else { "summary" } }))
}

/// `GET /accounts/{account}/voice-briefing`: how the account's briefings read.
pub async fn account_reading(State(served): State<Served>, Path(account): Path<String>) -> Answered {
  let account = account_key(&account)?;

  choice(briefing::chosen_whole(served.receiver.db(), account).await.map_err(store)?)
}

/// `PUT /accounts/{account}/voice-briefing`: the account's choice kept and answered.
pub async fn choose_account_reading(
  State(served): State<Served>,
  Path(account): Path<String>,
  body: Bytes,
) -> Answered {
  let account = account_key(&account)?;
  let asked: Option<Value> = serde_json::from_slice(&body).ok();
  let whole = match asked.as_ref().and_then(|body| body.get("reading")).and_then(Value::as_str) {
    Some("summary") => false,
    Some("whole") => true,
    _ => {
      return Err(refused(StatusCode::BAD_REQUEST, "bad-request", "reading is summary or whole"));
    }
  };

  briefing::choose_whole(served.receiver.db(), account, whole).await.map_err(store)?;

  choice(whole)
}

/// `POST /rooms/{roomId}/messages/{messageId}/reading`: a line's full reading, made from the line's own words
/// where none stands, and a briefing the voice engine keeps for the room.
pub async fn reading(
  State(served): State<Served>,
  Path((_, message_id)): Path<(i64, i64)>,
  writable: WritableRoom,
) -> Answered {
  let chat_id = writable.room;

  match briefing::reading(&served.receiver, chat_id, message_id).await {
    Ok(reading) => answered(json!({
      "state": reading.state,
      "briefingId": reading.briefing,
    })),
    Err(why) => Err(unread(why, chat_id, message_id)),
  }
}

/// `POST /rooms/{roomId}/messages/{messageId}/spoken-words`: the words a line is said in, for a caller that makes
/// its sound itself.
pub async fn spoken_words(
  State(served): State<Served>,
  Path((_, message_id)): Path<(i64, i64)>,
  writable: WritableRoom,
) -> Answered {
  let chat_id = writable.room;

  match briefing::spoken_words(&served.receiver, chat_id, message_id).await {
    Ok(words) => answered(json!({ "text": words.text, "language": words.language })),
    Err(why) => Err(unread(why, chat_id, message_id)),
  }
}

fn unread(why: Unread, chat_id: i64, message_id: i64) -> Refusal {
  match why {
    Unread::Refused(refusal) => code(&refusal),
    Unread::NoLine => refused(
      StatusCode::NOT_FOUND,
      "not-found",
      &format!("No agent's line {message_id} in chat {chat_id} to read."),
    ),
    Unread::Failed(why) => failed(why),
  }
}

fn failed(why: crate::receiver::NotReceived) -> Refusal {
  refused(StatusCode::BAD_GATEWAY, "upstream-failed", &why.to_string())
}
