//! The rooms given another number (docs/api.md, 「Rooms given another number」): the moves as they stand, where an old
//! number leads, a move undone, and the lead itself, by which a request naming an old number is the new room's.

use axum::extract::{Path, Query, Request, State};
use axum::http::{StatusCode, Uri};
use axum::middleware::Next;
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::receiver::Receiver;
use crate::room_moves::{Move, NotUndone, every, led, led_to, undo};
use crate::routes::instructions::absent;
use crate::routes::writable::Writer;
use crate::routes::{Answered, Served, answered, is_administrator, refused, store};

fn view(one: &Move, units: &[String]) -> Value {
  json!({
    "fromRoomId": one.told.from_room_id,
    "toRoomId": one.told.to_room_id,
    "via": one.told.via,
    "askedAt": one.asked_at,
    "movedAt": one.moved_at,
    "undoneAt": one.undone_at,
    "stopped": one.stopped,
    "owed": one.owed(units),
  })
}

/// Every move, in the order they were told.
pub async fn list(State(served): State<Served>) -> Answered {
  let units = served.receiver.units().followers.units();
  let moves = every(&served.receiver).await.map_err(store)?;

  answered(json!({ "items": moves.iter().map(|one| view(one, &units)).collect::<Vec<_>>() }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Asked {
  message_id: Option<i64>,
}

/// Where an old number leads, and where a message of it stands there.
pub async fn one(
  State(served): State<Served>,
  Path(room): Path<i64>,
  Query(asked): Query<Asked>,
) -> Answered {
  let receiver: &Receiver = &served.receiver;
  let found = match asked.message_id {
    Some(message) => led_to(receiver, room, message).await.map_err(store)?.map(|(to, at)| (to, Some(at))),
    None => led(receiver, room).await.map_err(store)?.map(|to| (to, None)),
  };
  let Some((to, message)) = found else {
    return Err(absent(&format!("a room {room} moved from")));
  };

  answered(json!({ "fromRoomId": room, "toRoomId": to, "messageId": message }))
}

#[derive(Deserialize)]
pub struct Undoing {
  #[serde(default)]
  by: String,
}

/// A move undone, as the administrator asks, past the guard every write in a private room meets.
pub async fn remove(
  State(served): State<Served>,
  Path(room): Path<i64>,
  Query(asked): Query<Undoing>,
  writer: Writer,
) -> Answered {
  let receiver: &Receiver = &served.receiver;

  writer.room(receiver, led(receiver, room).await.map_err(store)?.unwrap_or(room)).await?;

  if !is_administrator(receiver, &asked.by).await? {
    return Err(refused(
      StatusCode::FORBIDDEN,
      "not-administrator",
      "only the administrator puts a moved room back",
    ));
  }

  let units = receiver.units().followers.units();

  match undo(receiver, room).await {
    Ok(one) => answered(view(&one, &units)),
    Err(NotUndone::Absent) => Err(absent(&format!("a move of room {room}"))),
    Err(NotUndone::AtWork) => Err(refused(
      StatusCode::CONFLICT,
      "at-work",
      "a round stands in the room: put it back once that ends",
    )),
    Err(NotUndone::Store(why)) => Err(store(why)),
  }
}

/// A request under an old room's number taken as the new room's. What is said of the room itself is its own: whether
/// it is registered, and its removal.
pub async fn lead(State(receiver): State<Receiver>, mut request: Request, next: Next) -> Response {
  if let Some(to) = leading(&receiver, request.uri()).await {
    *request.uri_mut() = to;
  }

  next.run(request).await
}

async fn leading(receiver: &Receiver, uri: &Uri) -> Option<Uri> {
  let (room, rest) = uri.path().strip_prefix("/rooms/")?.split_once('/')?;
  let to = match led(receiver, room.parse().ok()?).await {
    Ok(to) => to?,
    Err(why) => {
      eprintln!("bmo-receiver: where the room {room} leads was not read: {}", why.detail);
      return None;
    }
  };
  let query = uri.query().map(|query| format!("?{query}")).unwrap_or_default();

  format!("/rooms/{to}/{rest}{query}").parse().ok()
}
