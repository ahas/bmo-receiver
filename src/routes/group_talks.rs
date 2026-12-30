//! A talk of several in a room (docs/api.md, 「The talk of several」): opened and joined by the room's people, each
//! seat changed only by its own account.

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::say::{known, locked};
use super::writable::{WritableRoom, queried_account};
use super::{Answered, Refusal, Served, answered, read, refused, store};
use crate::chat::live;
use crate::group_talk::sound::{self, Out};
use crate::group_talk::{self, Change, Joined, Refused, State as Talk, talk_name};
use crate::now_ms;
use crate::receiver::Receiver;
use receiver_policy::chat_round::CHAT_ROUND;

#[derive(Deserialize)]
struct Seating {
  #[serde(default)]
  name: String,
}

#[derive(Deserialize)]
struct Leaving {
  #[serde(default)]
  lost: bool,
}

fn refusal(why: Refused) -> Refusal {
  let (status, code, sentence) = match why {
    Refused::NotInRoom => {
      (StatusCode::FORBIDDEN, "not-room-person", "Only a person of the room sits in its talk")
    }
    Refused::TalkStanding => (StatusCode::CONFLICT, "talk-standing", "A live talk stands in this room"),
    Refused::Alone => (StatusCode::CONFLICT, "talk-alone", "Nobody else could sit in a talk of this room"),
    Refused::Open => (StatusCode::CONFLICT, "group-talk-open", "A talk is open in this room already"),
    Refused::NoTalk => (StatusCode::NOT_FOUND, "no-talk", "No such talk is open in this room"),
    Refused::NoSeat => (StatusCode::NOT_FOUND, "no-seat", "The talk has no such seat"),
    Refused::NotOwnSeat => (StatusCode::FORBIDDEN, "not-own-seat", "A seat is changed by its own account"),
    Refused::Unread(why) => return refused(StatusCode::BAD_GATEWAY, "upstream-failed", &why),
    Refused::Store(why) => return store(why),
  };

  refused(status, code, sentence)
}

fn account_of(writable: &WritableRoom) -> Result<i64, Refusal> {
  writable
    .writer
    .account()
    .ok_or_else(|| refused(StatusCode::BAD_REQUEST, "bad-request", "account is required"))
}

fn shape(talk: &Talk, account: i64) -> Value {
  let seats: Vec<Value> = talk
    .seats
    .iter()
    .map(|seat| {
      json!({
        "seat": seat.id,
        "name": seat.name,
        "agentName": seat.agent,
        "muted": seat.muted,
        "out": seat.out,
        "mine": seat.account == Some(account),
      })
    })
    .collect();

  json!({ "talkId": talk.id, "seats": seats, "absent": talk.absent })
}

async fn joined(receiver: &Receiver, room: i64, account: i64, joined: Joined) -> Answered {
  let kept = live::kept_to(receiver.db(), room, &joined.talk).await.map_err(store)?;
  let names = group_talk::called_in(receiver, &joined.state).await;

  answered(json!({
    "talk": joined.talk,
    "seat": joined.seat,
    "names": names,
    "kept": kept,
    "betweenLinesMs": CHAT_ROUND.live_lane.between_lines_ms,
    "groupTalk": shape(&joined.state, account),
  }))
}

/// `GET /rooms/{roomId}/group-talks?account=`: the room's open talk, else whether the account could open one.
pub async fn state(State(served): State<Served>, Path(room): Path<i64>, raw: RawQuery) -> Answered {
  let receiver: Receiver = (*served.receiver).clone();
  let query: std::collections::HashMap<String, String> =
    serde_urlencoded::from_str(raw.0.as_deref().unwrap_or_default()).unwrap_or_default();
  let account = queried_account("account", query.get("account").map_or("", String::as_str))?
    .ok_or_else(|| refused(StatusCode::BAD_REQUEST, "bad-request", "account is required"))?;

  group_talk::sits_in(&receiver, room, account).await.map_err(refusal)?;

  if let Some(talk) = receiver.group_talks().state(room) {
    return answered(json!({ "groupTalk": shape(&talk, account), "opens": false }));
  }

  let opens = match group_talk::seatable(&receiver, room, account).await {
    Ok(_) => true,
    Err(Refused::Alone | Refused::TalkStanding) => false,
    Err(why) => return Err(refusal(why)),
  };

  answered(json!({ "groupTalk": null, "opens": opens }))
}

/// `POST /rooms/{roomId}/group-talks`: `account` and `name`, the talk opened and its opener seated, answered with
/// the `talk` name its parts are posted under.
pub async fn start(State(served): State<Served>, writable: WritableRoom) -> Answered {
  let account = account_of(&writable)?;
  let asked = read::<Seating>(writable.writer.body())?;
  let receiver: Receiver = (*served.receiver).clone();
  let name = named(&asked)?;

  if !known(&receiver, writable.room).await? {
    return Err(refused(StatusCode::NOT_FOUND, "no-route", &format!("unknown chat {}", writable.room)));
  }

  locked(&receiver, writable.room).await?;

  let opened = group_talk::start(&receiver, writable.room, account, name).await.map_err(refusal)?;

  joined(&receiver, writable.room, account, opened).await
}

/// `POST /rooms/{roomId}/group-talks/{talkId}/seats`: `account` and `name`, the person seated in the open talk.
pub async fn join(
  State(served): State<Served>,
  Path((_, talk)): Path<(i64, i64)>,
  writable: WritableRoom,
) -> Answered {
  let account = account_of(&writable)?;
  let asked = read::<Seating>(writable.writer.body())?;
  let receiver: Receiver = (*served.receiver).clone();
  let name = named(&asked)?;
  let seated = group_talk::join(&receiver, writable.room, talk, account, name).await.map_err(refusal)?;

  joined(&receiver, writable.room, account, seated).await
}

fn named(asked: &Seating) -> Result<&str, Refusal> {
  Some(asked.name.trim())
    .filter(|name| !name.is_empty())
    .ok_or_else(|| refused(StatusCode::BAD_REQUEST, "bad-request", "account and name are required"))
}

/// `PUT /rooms/{roomId}/group-talks/{talkId}/seats/{seatId}`: `account`, `muted?` and `removed?`, a seat of the
/// account's own changed; with neither, its person's web still there.
pub async fn change(
  State(served): State<Served>,
  Path((_, talk, seat)): Path<(i64, i64, u32)>,
  writable: WritableRoom,
) -> Answered {
  let account = account_of(&writable)?;
  let change = read::<Change>(writable.writer.body())?;
  let receiver: Receiver = (*served.receiver).clone();
  let room = writable.room;
  let state = group_talk::change(&receiver, room, talk, seat, account, change)
    .await
    .map_err(refusal)?;

  receiver
    .live_talks()
    .touch(&group_talk::talk_name(room, talk, seat), account, crate::now_ms());

  answered(json!({ "groupTalk": shape(&state, account) }))
}

/// `DELETE /rooms/{roomId}/group-talks/{talkId}/seats/{seatId}`: `account` and `lost?`, the account's own seat
/// left.
pub async fn leave(
  State(served): State<Served>,
  Path((_, talk, seat)): Path<(i64, i64, u32)>,
  writable: WritableRoom,
) -> Answered {
  let account = account_of(&writable)?;
  let Leaving { lost } = read::<Leaving>(writable.writer.body())?;
  let receiver: Receiver = (*served.receiver).clone();

  group_talk::leave(&receiver, writable.room, talk, seat, account, lost)
    .await
    .map_err(refusal)?;

  answered(json!({}))
}

/// `GET /rooms/{roomId}/group-talks/{talkId}/seats/{seatId}/sound?account=`: the websocket of one person's seat.
/// What it sends is its microphone's frames, what it is sent every other seat's, each a binary message of the
/// speaking seat, the frame's number and its sampling rate, each four bytes little-endian, before 16-bit samples;
/// and, as text, when a supervisor's line starts and stops sounding.
pub async fn sound(
  State(served): State<Served>,
  Path((_, talk, seat)): Path<(i64, i64, u32)>,
  socket: WebSocketUpgrade,
  writable: WritableRoom,
) -> Result<Response, Refusal> {
  let account = account_of(&writable)?;
  let room = writable.room;
  let receiver: Receiver = (*served.receiver).clone();

  group_talk::sits_in(&receiver, room, account).await.map_err(refusal)?;

  let state = receiver.group_talks().state(room).filter(|state| state.id == talk);
  let state = state.ok_or_else(|| refusal(Refused::NoTalk))?;
  let held = state.seats.iter().find(|one| one.id == seat && one.agent.is_none() && !one.out);
  let held = held.ok_or_else(|| refusal(Refused::NoSeat))?;

  if held.account != Some(account) {
    return Err(refusal(Refused::NotOwnSeat));
  }

  let most = CHAT_ROUND.group_lane.frame_most_ms as usize * 96 + HEAD;
  let name = talk_name(room, talk, seat);

  Ok(socket.max_message_size(most).on_upgrade(move |socket| async move {
    carry(receiver, socket, room, seat, name, account).await;
  }))
}

const HEAD: usize = 12;

// The seat's own frame: its sampling rate and samples, whatever seat and number it claims.
fn framed(message: &[u8]) -> Option<(u32, &[u8])> {
  let (head, samples) = message.split_at_checked(HEAD)?;
  let rate = u32::from_le_bytes(head[8..HEAD].try_into().ok()?);
  let millis = samples.len() as u64 / 2 * 1000 / u64::from(rate.max(1));
  let whole = !samples.is_empty() && samples.len() % 2 == 0;

  (whole && (8_000..=48_000).contains(&rate) && millis <= CHAT_ROUND.group_lane.frame_most_ms)
    .then_some((rate, samples))
}

async fn carry(receiver: Receiver, socket: WebSocket, room: i64, seat: u32, talk: String, account: i64) {
  let Some(listener) = sound::listen(&receiver, room, seat) else { return };
  let (mut sink, mut source) = socket.split();
  let ear = listener.clone();
  let sends = tokio::spawn(async move {
    while let Some(out) = ear.next().await {
      let message = match out {
        Out::Sound(frame) => Message::Binary(frame.into()),
        Out::Note(note) => Message::Text(note.into()),
      };

      if sink.send(message).await.is_err() {
        break;
      }
    }

    let _ = sink.close().await;
  });
  // How far ahead of the clock the seat's sound has run.
  let began = Instant::now();
  let mut said_ms = 0_u64;
  let mut hearing = std::pin::pin!(async {
    while let Some(Ok(message)) = source.next().await {
      let Message::Binary(message) = message else { continue };
      let Some((rate, samples)) = framed(&message) else { continue };
      let elapsed = began.elapsed().as_millis() as u64;
      let millis = samples.len() as u64 / 2 * 1000 / u64::from(rate);

      said_ms = said_ms.max(elapsed.saturating_sub(CHAT_ROUND.group_lane.sound_ahead_ms));

      if said_ms + millis > elapsed + CHAT_ROUND.group_lane.sound_ahead_ms {
        continue;
      }

      said_ms += millis;
      receiver.live_talks().touch(&talk, account, now_ms());
      sound::spread(&receiver, room, seat, rate, samples);
    }
  });
  let mut sends = sends;

  tokio::select! {
    () = &mut hearing => {}
    _ = &mut sends => {}
    () = receiver.stopped() => {}
  }

  listener.close();
  sound::unlisten(&receiver, room, seat, &listener);
}
