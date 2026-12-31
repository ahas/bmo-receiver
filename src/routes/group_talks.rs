//! A talk of several in a room (docs/api.md, 「The talk of several」): opened and joined by the room's people, each
//! seat changed only by its own account.

use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::say::{known, locked};
use super::writable::{WritableRoom, queried_account};
use super::{Answered, Refusal, Served, answered, read, refused, store};
use crate::chat::live;
use crate::group_talk::sound::{self, Out};
use crate::group_talk::udp;
use crate::group_talk::{self, Change, Far, Joined, Refused, State as Talk, invites, links, talk_name};
use crate::now_ms;
use crate::receiver::Receiver;
use receiver_policy::chat_round::CHAT_ROUND;

#[derive(Deserialize)]
struct Seating {
  #[serde(default)]
  name: String,
}

#[derive(Deserialize)]
struct Inviting {
  address: Option<String>,
}

// What a seat's socket sends as text.
#[derive(Deserialize)]
struct Saying {
  words: String,
}

#[derive(Deserialize)]
struct Leaving {
  #[serde(default)]
  lost: bool,
  #[serde(default)]
  chosen: bool,
}

pub(super) fn refusal(why: Refused) -> Refusal {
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
    Refused::NotSeated => {
      (StatusCode::FORBIDDEN, "not-seated", "Only a person seated in the talk invites into it")
    }
    Refused::NoLink => (StatusCode::NOT_FOUND, "no-link", "The link lets nobody in"),
    Refused::Full => (StatusCode::CONFLICT, "talk-full", "No more guests can sit in this talk"),
    Refused::BadName => (StatusCode::BAD_REQUEST, "bad-name", "A guest's name is one short line"),
    Refused::NoAddress => (
      StatusCode::BAD_REQUEST,
      "address-required",
      "The console's address is needed to post a link",
    ),
    Refused::NoMove => (StatusCode::CONFLICT, "no-move", "No other server's person joins this talk"),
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

fn shape(receiver: &Receiver, room: i64, talk: &Talk, far: &[Far], account: i64) -> Value {
  let unable =
    |agent: &Option<String>| agent.as_ref().is_some_and(|agent| receiver.talk_lanes().unable(room, agent));
  let mut seats: Vec<Value> = talk
    .seats
    .iter()
    .map(|seat| {
      let person = seat.agent.is_none() && seat.guest.is_none();
      let owner = seat.agent.as_ref().and_then(|_| {
        let sitting = talk.seats.iter().find(|one| one.agent.is_none() && one.account == seat.account);

        sitting.map(|one| &one.name).or(seat.owner.as_ref())
      });

      json!({
        "seat": seat.id,
        "name": seat.name,
        "agentName": seat.agent,
        "account": seat.account.filter(|_| person),
        "owner": owner,
        "guest": seat.guest.is_some(),
        "muted": seat.muted,
        "deafened": seat.deafened,
        "out": seat.out,
        "unable": unable(&seat.agent),
        "mine": seat.account == Some(account),
      })
    })
    .collect();

  seats.extend(far.iter().map(|far| {
    json!({
      "seat": far.seat,
      "name": far.theirs.name,
      "agentName": far.theirs.agent,
      "owner": far.theirs.owner,
      "muted": far.theirs.muted,
      "deafened": far.theirs.deafened,
      "out": false,
      "unable": far.theirs.unable,
      "mine": false,
      "server": far.server.to_string(),
    })
  }));

  json!({ "talkId": talk.id, "seats": seats, "absent": talk.absent })
}

pub(super) async fn joined(receiver: &Receiver, room: i64, account: i64, joined: Joined) -> Answered {
  let kept = live::kept_to(receiver.db(), room, &joined.talk).await.map_err(store)?;
  let names = group_talk::called_in(receiver, &joined.state).await;

  answered(json!({
    "talk": joined.talk,
    "seat": joined.seat,
    "names": names,
    "kept": kept,
    "betweenLinesMs": CHAT_ROUND.live_lane.between_lines_ms,
    "silenceMs": CHAT_ROUND.group_lane.silence_ms,
    "patienceMs": CHAT_ROUND.group_lane.patience_ms,
    "groupTalk": shape(receiver, room, &joined.state, &receiver.group_talks().far(room), account),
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
    return answered(
      json!({ "groupTalk": shape(&receiver, room, &talk, &receiver.group_talks().far(room), account), "opens": false }),
    );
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

/// `PUT /rooms/{roomId}/group-talks/{talkId}/seats/{seatId}`: `account`, `muted?`, `deafened?` and `removed?`, a
/// seat of the account's own changed; with none of the three, its person's web still there.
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

  answered(
    json!({ "groupTalk": shape(&receiver, room, &state, &receiver.group_talks().far(room), account) }),
  )
}

/// `DELETE /rooms/{roomId}/group-talks/{talkId}/seats/{seatId}`: `account`, `lost?` and `chosen?`, the account's
/// own seat left.
pub async fn leave(
  State(served): State<Served>,
  Path((_, talk, seat)): Path<(i64, i64, u32)>,
  writable: WritableRoom,
) -> Answered {
  let account = account_of(&writable)?;
  let Leaving { lost, chosen } = read::<Leaving>(writable.writer.body())?;
  let receiver: Receiver = (*served.receiver).clone();

  group_talk::leave(&receiver, writable.room, talk, seat, account, lost, chosen)
    .await
    .map_err(refusal)?;

  answered(json!({}))
}

/// `POST /rooms/{roomId}/group-talks/{talkId}/invites`: `account` and `address?`, the room's people asked into the
/// talk by a message that wakes nobody. A room with an outside messenger is posted a link made of `address`.
pub async fn invite(
  State(served): State<Served>,
  Path((_, talk)): Path<(i64, i64)>,
  writable: WritableRoom,
) -> Answered {
  let account = account_of(&writable)?;
  let asked = read::<Inviting>(writable.writer.body())?;
  let receiver: Receiver = (*served.receiver).clone();
  let room = writable.room;

  locked(&receiver, room).await?;

  let invited = invites::invite(&receiver, room, talk, account, asked.address.as_deref())
    .await
    .map_err(refusal)?;
  let link = invited.link.map(|link| json!({ "linkId": link.id, "token": link.token }));

  answered(json!({ "messageId": invited.message, "link": link }))
}

/// `POST /rooms/{roomId}/live-invites/{messageId}/seats`: `account` and `name`, the person seated by an invitation.
pub async fn accept(
  State(served): State<Served>,
  Path((_, message)): Path<(i64, i64)>,
  writable: WritableRoom,
) -> Answered {
  let account = account_of(&writable)?;
  let asked = read::<Seating>(writable.writer.body())?;
  let receiver: Receiver = (*served.receiver).clone();
  let name = named(&asked)?;
  let room = writable.room;
  let seated = invites::accept(&receiver, room, message, account, name).await.map_err(refusal)?;

  joined(&receiver, room, account, seated).await
}

/// `POST /rooms/{roomId}/group-talks/{talkId}/links`: `account`, a link guests join the talk by, its token told
/// this once.
pub async fn link(
  State(served): State<Served>,
  Path((_, talk)): Path<(i64, i64)>,
  writable: WritableRoom,
) -> Answered {
  let account = account_of(&writable)?;
  let receiver: Receiver = (*served.receiver).clone();
  let made = links::make(&receiver, writable.room, talk, account).await.map_err(refusal)?;

  answered(json!({ "linkId": made.id, "token": made.token }))
}

/// `DELETE /rooms/{roomId}/group-talks/{talkId}/links/{linkId}`: `account`, its maker closing a link.
pub async fn unlink(
  State(served): State<Served>,
  Path((_, talk, link)): Path<(i64, i64, i64)>,
  writable: WritableRoom,
) -> Answered {
  let account = account_of(&writable)?;
  let receiver: Receiver = (*served.receiver).clone();

  links::close(&receiver, writable.room, talk, account, link).await.map_err(refusal)?;

  answered(json!({}))
}

/// `GET /rooms/{roomId}/group-talks/{talkId}/seats/{seatId}/sound?account=`: the websocket of one person's seat.
/// What it sends is its microphone's frames, what it is sent every other seat's, each a binary message of the
/// speaking seat, the frame's number and its sampling rate, each four bytes little-endian, before 16-bit samples,
/// the number's highest bit saying the frame carries a voice.
/// Text carries the words a person is saying, both ways, and tells when a supervisor's line starts and stops.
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

pub(super) const HEAD: usize = 12;

// The seat's own frame: its sampling rate, samples and voice mark, whatever seat and number it claims.
fn framed(message: &[u8]) -> Option<(u32, &[u8], u64, bool)> {
  let (head, samples) = message.split_at_checked(HEAD)?;
  let number = u32::from_le_bytes(head[4..8].try_into().ok()?);
  let rate = u32::from_le_bytes(head[8..HEAD].try_into().ok()?);

  sound::framed(rate, samples).map(|millis| (rate, samples, millis, number & sound::VOICED != 0))
}

pub(super) async fn carry(
  receiver: Receiver,
  socket: WebSocket,
  room: i64,
  seat: u32,
  talk: String,
  account: i64,
) {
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
  let mut paced = sound::Paced::default();
  // One offer waits its turn behind the one being answered; a further one is dropped.
  let (offers, mut offered) = mpsc::channel::<String>(1);
  let talk_id = receiver.group_talks().state(room).map(|state| state.id);
  let answering = async {
    while let Some(sdp) = offered.recv().await {
      if let Some(talk_id) = talk_id {
        let answer = udp::offer(&receiver, room, talk_id, seat, account, &sdp).await;

        listener.note(answer.to_string());
      }
    }

    std::future::pending::<()>().await
  };
  let mut hearing = std::pin::pin!(async {
    while let Some(Ok(message)) = source.next().await {
      let message = match message {
        Message::Binary(message) => message,
        Message::Text(text) => {
          match serde_json::from_str(&text) {
            Ok(udp::Word::Ask) => listener.note(udp::ready(&receiver).to_string()),
            Ok(udp::Word::Offer { sdp }) => drop(offers.try_send(sdp)),
            Ok(udp::Word::Off) => udp::off(&receiver, room, seat),
            Err(_) => {
              if let Ok(Saying { words }) = serde_json::from_str(&text) {
                sound::say(&receiver, room, seat, &words);
              }
            }
          }

          continue;
        }
        _ => continue,
      };
      let Some((rate, samples, millis, voiced)) = framed(&message) else { continue };

      if !paced.admits(millis) {
        continue;
      }

      receiver.live_talks().touch(&talk, account, now_ms());
      sound::spread(&receiver, room, seat, rate, samples, voiced);
    }
  });
  let mut sends = sends;
  let told = async {
    let mut last = String::new();
    let mut look = tokio::time::interval(Duration::from_millis(CHAT_ROUND.group_lane.turn_look_ms));

    loop {
      look.tick().await;

      if let Some(standing) = sound::standing(&receiver, room).filter(|standing| *standing != last) {
        last.clone_from(&standing);
        listener.note(standing);
      }
    }
  };

  tokio::select! {
    () = told => {}
    () = &mut hearing => {}
    () = answering => {}
    _ = &mut sends => {}
    () = receiver.stopped() => {}
  }

  listener.close();
  sound::unlisten(&receiver, room, seat, &listener);
}
