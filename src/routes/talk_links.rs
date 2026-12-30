//! A talk of several joined by a link (docs/api.md, 「The talk of several」): a guest, who has no account, takes a
//! seat and changes that seat alone, by the secret it was given as it sat. Nothing of the room is answered.

use std::collections::HashMap;

use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use receiver_policy::chat_round::CHAT_ROUND;
use serde::Deserialize;
use serde_json::{Value, json};

use super::group_talks::{HEAD, carry, joined, refusal};
use super::live_talks::{heard_is, part_of};
use super::say::{files_form, sendable};
use super::writable::Writer;
use super::{Answered, Refusal, Served, answered, read, refused, store};
use crate::chat::live;
use crate::group_talk::{self, Refused, links, outside, talk_name};
use crate::now_ms;
use crate::receiver::Receiver;

/// The header a guest's seat secret is brought in.
const SECRET: &str = "talk-seat";

#[derive(Deserialize)]
struct Sitting {
  #[serde(default)]
  name: String,
}

#[derive(Deserialize)]
struct Changing {
  muted: Option<bool>,
  deafened: Option<bool>,
}

#[derive(Deserialize)]
struct Leaving {
  #[serde(default)]
  lost: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Rested {
  #[serde(default)]
  message_id: Option<i64>,
}

fn secret_in(headers: &HeaderMap) -> Option<&str> {
  headers
    .get(SECRET)
    .and_then(|value| value.to_str().ok())
    .filter(|secret| !secret.is_empty())
}

fn brought(headers: &HeaderMap) -> Result<&str, Refusal> {
  secret_in(headers).ok_or_else(|| refusal(Refused::NotOwnSeat))
}

// The talk as a guest sees it: who sits and speaks, and nothing of who is in the room.
fn shape(receiver: &Receiver, room: i64, own: u32) -> Value {
  let Some(talk) = receiver.group_talks().state(room) else { return Value::Null };
  let mut seats: Vec<Value> = talk
    .seats
    .iter()
    .filter(|seat| !seat.out)
    .map(|seat| {
      json!({
        "seat": seat.id,
        "name": seat.name,
        "supervisor": seat.agent.is_some(),
        "muted": seat.muted,
        "deafened": seat.deafened,
        "mine": seat.id == own,
        "unable": seat.agent.as_ref().is_some_and(|agent| receiver.talk_lanes().unable(room, agent)),
      })
    })
    .collect();

  seats.extend(receiver.group_talks().far(room).iter().map(|far| {
    json!({
      "seat": far.seat,
      "name": far.theirs.name,
      "supervisor": far.theirs.agent.is_some(),
      "muted": far.theirs.muted,
      "deafened": far.theirs.deafened,
      "mine": false,
      "unable": far.theirs.unable,
    })
  }));

  json!({ "talkId": talk.id, "seats": seats })
}

/// `GET /talk-links/{token}`: the account the link's guests are heard at the cost of, and the talk it lets into, while
/// the link lets one in.
pub async fn state(State(served): State<Served>, Path(token): Path<String>) -> Answered {
  let link = links::open(&served.receiver, &token).await.map_err(refusal)?;

  answered(json!({ "account": link.account, "roomId": link.room, "talkId": link.talk }))
}

/// `POST /talk-links/{token}/moves`: a code the link's holder joins the talk from their own server with.
pub async fn move_out(
  State(served): State<Served>,
  Path(token): Path<String>,
  _writer: Writer,
) -> Answered {
  let receiver: Receiver = (*served.receiver).clone();
  let link = links::open(&receiver, &token).await.map_err(refusal)?;
  let code = outside::move_code(&receiver, link).await.map_err(refusal)?;

  answered(json!({ "code": code }))
}

#[derive(Deserialize)]
struct Arriving {
  account: i64,
  code: String,
  name: String,
}

/// `POST /live-joins`: `account`, `code` and `name`, a person of this server joined into another server's talk.
pub async fn arrive(State(served): State<Served>, writer: Writer) -> Answered {
  let asked = read::<Arriving>(writer.body())?;
  let receiver: Receiver = (*served.receiver).clone();
  let (room, seated) = outside::arrive(&receiver, asked.account, &asked.code, asked.name.trim())
    .await
    .map_err(refusal)?;
  let mut answer = joined(&receiver, room, asked.account, seated).await?;

  answer.0["roomId"] = json!(room);

  Ok(answer)
}

/// `POST /talk-links/{token}/seats`: `name`, a guest seated, or seated again on the seat its secret holds.
pub async fn sit(
  State(served): State<Served>,
  Path(token): Path<String>,
  headers: HeaderMap,
  writer: Writer,
) -> Answered {
  let asked = read::<Sitting>(writer.body())?;
  let receiver: Receiver = (*served.receiver).clone();
  let sat = links::sit(&receiver, &token, &asked.name, secret_in(&headers)).await.map_err(refusal)?;
  let room = sat.joined.state.room;
  let names = group_talk::called_in(&receiver, &sat.joined.state).await;
  let kept = live::kept_to(receiver.db(), room, &sat.joined.talk).await.map_err(store)?;

  answered(json!({
    "talk": sat.joined.talk,
    "seat": sat.joined.seat,
    "secret": sat.secret,
    "account": sat.account,
    "names": names,
    "kept": kept,
    "betweenLinesMs": CHAT_ROUND.live_lane.between_lines_ms,
    "silenceMs": CHAT_ROUND.group_lane.silence_ms,
    "patienceMs": CHAT_ROUND.group_lane.patience_ms,
    "groupTalk": shape(&receiver, room, sat.joined.seat),
  }))
}

/// `PUT /talk-links/{token}/seats/{seatId}`: `muted?` and `deafened?`, the guest's own seat; with neither,
/// its web still there.
pub async fn change(
  State(served): State<Served>,
  Path((token, seat)): Path<(String, u32)>,
  headers: HeaderMap,
  writer: Writer,
) -> Answered {
  let asked = read::<Changing>(writer.body())?;
  let receiver: Receiver = (*served.receiver).clone();
  let link = links::change(&receiver, &token, seat, brought(&headers)?, asked.muted, asked.deafened)
    .await
    .map_err(refusal)?;

  answered(json!({ "groupTalk": shape(&receiver, link.room, seat) }))
}

/// `DELETE /talk-links/{token}/seats/{seatId}`: `lost?`, the guest's own seat left.
pub async fn leave(
  State(served): State<Served>,
  Path((token, seat)): Path<(String, u32)>,
  headers: HeaderMap,
  writer: Writer,
) -> Answered {
  let Leaving { lost } = read::<Leaving>(writer.body())?;

  links::leave(&served.receiver, &token, seat, brought(&headers)?, lost)
    .await
    .map_err(refusal)?;

  answered(json!({}))
}

/// `GET /talk-links/{token}/seats/{seatId}/sound`: the websocket of a guest's seat, as a person's own.
pub async fn sound(
  State(served): State<Served>,
  Path((token, seat)): Path<(String, u32)>,
  headers: HeaderMap,
  socket: WebSocketUpgrade,
) -> Result<Response, Refusal> {
  let receiver: Receiver = (*served.receiver).clone();
  let link = links::seat(&receiver, &token, seat, brought(&headers)?).await.map_err(refusal)?;
  let most = CHAT_ROUND.group_lane.frame_most_ms as usize * 96 + HEAD;
  let name = talk_name(link.room, link.talk, seat);

  Ok(socket.max_message_size(most).on_upgrade(move |socket| async move {
    carry(receiver, socket, link.room, seat, name, link.account).await;
  }))
}

// The talk a guest's parts go into, its own seat's and no other.
fn held(receiver: &Receiver, room: i64, name: &str) -> Result<std::sync::Arc<live::Talk>, Refusal> {
  receiver
    .live_talks()
    .named(name)
    .filter(|talk| talk.room == room)
    .ok_or_else(|| refused(StatusCode::NOT_FOUND, "no-talk", "No such talk is open in this room"))
}

/// `POST /talk-links/{token}/seats/{seatId}/parts`: a part of the guest's speech, as a person's `live-parts`,
/// answered with its `messageId` alone.
pub async fn part(
  State(served): State<Served>,
  Path((token, seat)): Path<(String, u32)>,
  headers: HeaderMap,
  mut writer: Writer,
) -> Answered {
  let received = now_ms();
  let receiver: Receiver = (*served.receiver).clone();
  let link = links::seat(&receiver, &token, seat, brought(&headers)?).await.map_err(refusal)?;
  let mut form = files_form(writer.form().await?, receiver.data_root()).await?;
  let name = talk_name(link.room, link.talk, seat);
  let talk = held(&receiver, link.room, &name)?;

  // The form names the seat's talk or none, so a guest says nothing as another.
  form.talk = Some(name);
  sendable(&receiver, link.room, &form).await?;

  let answer = part_of(receiver, (link.room, received), form, talk, true).await?;
  let message: HashMap<&str, &Value> = HashMap::from([("messageId", &answer.0["messageId"])]);

  answered(json!(message))
}

#[derive(Deserialize)]
struct Heard {
  on: bool,
  #[serde(default, rename = "agoMs")]
  ago_ms: Option<u64>,
}

/// `PUT /talk-links/{token}/seats/{seatId}/hearing`: `on` and `agoMs?`, as a person's `live-hearing`, so no supervisor
/// begins to speak over the guest.
pub async fn hearing(
  State(served): State<Served>,
  Path((token, seat)): Path<(String, u32)>,
  headers: HeaderMap,
  writer: Writer,
) -> Answered {
  let received = now_ms();
  let Heard { on, ago_ms } = read::<Heard>(writer.body())?;
  let receiver: Receiver = (*served.receiver).clone();
  let link = links::seat(&receiver, &token, seat, brought(&headers)?).await.map_err(refusal)?;
  let talk = held(&receiver, link.room, &talk_name(link.room, link.talk, seat))?;

  heard_is(&talk, on, ago_ms, received);

  answered(json!({}))
}

/// `POST /talk-links/{token}/seats/{seatId}/rests`: nobody has spoken since a part told with more to come.
pub async fn rest(
  State(served): State<Served>,
  Path((token, seat)): Path<(String, u32)>,
  headers: HeaderMap,
  writer: Writer,
) -> Answered {
  let Rested { message_id } = read::<Rested>(writer.body())?;
  let receiver: Receiver = (*served.receiver).clone();
  let link = links::seat(&receiver, &token, seat, brought(&headers)?).await.map_err(refusal)?;
  let talk = held(&receiver, link.room, &talk_name(link.room, link.talk, seat))?;
  let _ordered = talk.order.lock().await;
  let woke = group_talk::rested(&receiver, link.room, seat).await;

  answered(json!({ "woke": woke, "messageId": message_id }))
}
