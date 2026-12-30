//! The connections a shared talk goes over, one between each two of its servers: opened by the one whose name
//! comes first, with a ticket the other gave its signed request, to be used once.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Mutex, PoisonError};

use ::federation::ids::{RoomId, ServerName};
use axum::extract::ws::{Message as Accepted, WebSocket};
use futures_util::{Sink, SinkExt, Stream, StreamExt, future};
use serde::Deserialize;
use serde_json::json;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Dialled;
use tokio_tungstenite::tungstenite::protocol::{Role, WebSocketConfig};

use super::Federation;
use super::client::Unreached;
use super::keys::drawn;
use crate::now_ms;

/// The most bytes one message over a talk's connection holds.
pub const MESSAGE_BYTES: usize = 256 * 1024;

/// What goes over a connection: a key on its way as text, everything else encrypted.
#[derive(Debug, PartialEq, Eq)]
pub enum Wire {
  Text(String),
  Binary(Vec<u8>),
}

/// Both ways of one connection.
pub struct Pipe {
  pub to: Pin<Box<dyn Sink<Wire, Error = ()> + Send>>,
  pub from: Pin<Box<dyn Stream<Item = Wire> + Send>>,
}

impl Pipe {
  /// The connection another server opened here.
  pub fn accepted(socket: WebSocket) -> Self {
    let (sink, source) = socket.split();

    Pipe {
      to: Box::pin(sink.sink_map_err(drop).with(|wire| {
        future::ok::<_, ()>(match wire {
          Wire::Text(text) => Accepted::Text(text.into()),
          Wire::Binary(bytes) => Accepted::Binary(bytes.into()),
        })
      })),
      from: Box::pin(source.take_while(|read| future::ready(read.is_ok())).filter_map(|read| {
        future::ready(match read {
          Ok(Accepted::Text(text)) => Some(Wire::Text(text.as_str().to_owned())),
          Ok(Accepted::Binary(bytes)) => Some(Wire::Binary(bytes.into())),
          _ => None,
        })
      })),
    }
  }

  async fn dialled(upgraded: reqwest::Upgraded) -> Self {
    let limits = WebSocketConfig::default()
      .max_message_size(Some(MESSAGE_BYTES))
      .max_frame_size(Some(MESSAGE_BYTES));
    let socket = WebSocketStream::from_raw_socket(upgraded, Role::Client, Some(limits)).await;
    let (sink, source) = socket.split();

    Pipe {
      to: Box::pin(sink.sink_map_err(drop).with(|wire| {
        future::ok::<_, ()>(match wire {
          Wire::Text(text) => Dialled::Text(text.into()),
          Wire::Binary(bytes) => Dialled::Binary(bytes.into()),
        })
      })),
      from: Box::pin(source.take_while(|read| future::ready(read.is_ok())).filter_map(|read| {
        future::ready(match read {
          Ok(Dialled::Text(text)) => Some(Wire::Text(text.as_str().to_owned())),
          Ok(Dialled::Binary(bytes)) => Some(Wire::Binary(bytes.into())),
          _ => None,
        })
      })),
    }
  }
}

struct Ticket {
  server: ServerName,
  room: RoomId,
  until: i64,
}

/// The tickets given and not yet used.
#[derive(Default)]
pub struct Tickets(Mutex<HashMap<String, Ticket>>);

impl Tickets {
  fn held(&self) -> std::sync::MutexGuard<'_, HashMap<String, Ticket>> {
    self.0.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// A ticket `server` opens the talk of `room` with once, before `for_ms` have passed.
  pub fn give(&self, server: ServerName, room: RoomId, for_ms: i64) -> String {
    let ticket: String = drawn().iter().map(|byte| format!("{byte:02x}")).collect();
    let now = now_ms();
    let mut held = self.held();

    held.retain(|_, ticket| ticket.until > now);
    held.insert(
      ticket.clone(),
      Ticket {
        server,
        room,
        until: now + for_ms,
      },
    );

    ticket
  }

  /// Who `ticket` was given to for `room`, taken up so that it opens nothing again.
  pub fn take(&self, ticket: &str, room: RoomId) -> Option<ServerName> {
    let given = self.held().remove(ticket)?;

    (given.room == room && given.until > now_ms()).then_some(given.server)
  }
}

#[derive(Deserialize)]
struct Answer {
  ticket: Option<String>,
  #[serde(default)]
  talk: Option<i64>,
  #[serde(default)]
  outside: Option<Outside>,
}

/// The room with an outside messenger a talk is bound to, as the server that started it names it.
#[derive(Deserialize)]
pub struct Outside {
  pub chat: i64,
  pub providers: Vec<String>,
  #[serde(default)]
  pub title: String,
}

/// The talk `server` has open for the room, and the outside room it is bound to there.
pub async fn outside(
  federation: &Federation,
  room: RoomId,
  server: &ServerName,
) -> Result<(Option<i64>, Option<Outside>), Unreached> {
  let answer = asked(federation, room, server).await?;

  Ok((answer.talk, answer.outside))
}

// What `server` answers a way into the room's talk with.
async fn asked(federation: &Federation, room: RoomId, server: &ServerName) -> Result<Answer, Unreached> {
  let secret = federation
    .keys()
    .map_err(|why| Unreached::Road {
      server: server.clone(),
      why: why.detail,
    })?
    .current();
  let path = format!("/federation/v1/talks/{room}/joins");

  federation.client.ask(server, reqwest::Method::POST, &path, &json!({}), &secret).await
}

/// The number `server` gives the talk open there for the room, none where no talk is.
pub async fn standing(
  federation: &Federation,
  room: RoomId,
  server: &ServerName,
) -> Result<Option<i64>, Unreached> {
  Ok(asked(federation, room, server).await?.talk)
}

/// The connection to `server` for the talk of `room`, with its ticket; none where no talk is open there.
pub async fn dial(
  federation: &Federation,
  room: RoomId,
  server: &ServerName,
) -> Result<Option<(String, Pipe)>, Unreached> {
  let answer = asked(federation, room, server).await?;
  let Some(ticket) = answer.ticket else { return Ok(None) };
  // The ticket is another server's word, read as the digits it is before it names a path.
  if ticket.is_empty() || !ticket.bytes().all(|byte| byte.is_ascii_hexdigit()) {
    return Err(Unreached::Answer(server.clone()));
  }
  let path = format!("/federation/v1/talks/{room}/stream/{ticket}");
  let upgraded = federation.client.upgrade(server, &path).await?;

  Ok(Some((ticket, Pipe::dialled(upgraded).await)))
}
