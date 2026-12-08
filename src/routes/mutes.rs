//! A room member's mute read and written over HTTP (`docs/rooms.md`, 「Mute」; `docs/api.md`, 「Rooms」): a muted
//! member's words wake no agent in the room. A member is reached by either number it stands under, an account the
//! console let in by its record identity and a person a chat service lists by the number the room's lines carry,
//! and both land on the one mute the wake path reads. Whoever governs the room writes it, and the owner is muted
//! nowhere.

use axum::{
  extract::{Path, RawQuery, State},
  http::StatusCode,
};
use serde::Deserialize;
use serde_json::json;

use super::accounts::{account_key, by_of, held, reached};
use super::writable::{WritableRoom, queried_account};
use super::{Answered, Refusal, Served, answered, governs_room, query, refused, store};
use crate::accounts;
use crate::receiver::Receiver;
use crate::receiver::rows::set_muted;
use crate::receiver::wake::standing::is_muted;

/// What a read asks beside the path: the asking account, whose standing says whether it may write mutes.
#[derive(Deserialize)]
struct Asked {
  by: String,
}

/// A room member as a mute route names it.
#[derive(Clone, Copy)]
enum Member {
  /// An account the console let in, muted by its record identity.
  Account(i64),
  /// A person a chat service lists, muted by the number the room's lines carry them under.
  Person(i64),
}

impl Member {
  fn account(text: &str) -> Result<Self, Refusal> {
    account_key(text).map(Self::Account)
  }

  fn person(text: &str) -> Result<Self, Refusal> {
    text.trim().parse::<i64>().map(Self::Person).map_err(|_| {
      refused(
        StatusCode::BAD_REQUEST,
        "bad-request",
        "a person is named by their number in the room, a number",
      )
    })
  }

  /// Whether the member holds a platform administrator's standing in the relation store, which no room mutes.
  async fn is_admin(self, receiver: &Receiver) -> Result<bool, Refusal> {
    match self {
      Self::Account(account) => {
        super::store_says(crate::relations::platform_admin(receiver, &account.to_string()).await)
      }
      Self::Person(person) => {
        receiver.admin_senders().read(receiver).await;

        Ok(receiver.speaks_as_admin(Some(person)))
      }
    }
  }

  /// The sender the member's mute stands under, where one stands; an account with no record identity has none.
  async fn sender(self, receiver: &Receiver) -> Result<Option<i64>, Refusal> {
    match self {
      Self::Account(account) => accounts::identity_of(receiver.db(), account).await.map_err(store),
      Self::Person(person) => Ok(Some(person)),
    }
  }

  /// The sender the member's mute stands under, an account's record identity made where it does not stand.
  async fn made_sender(self, receiver: &Receiver) -> Result<i64, Refusal> {
    match self {
      Self::Account(account) => accounts::identity(receiver.db(), account).await.map_err(store),
      Self::Person(person) => Ok(person),
    }
  }
}

fn owner_not_muted() -> Refusal {
  refused(StatusCode::FORBIDDEN, "owner-not-muted", "the owner is muted nowhere")
}

// Whether the member is muted in the room, whether a mute may stand on them at all (the owner, muted nowhere, takes
// none), and whether the asking account may write mutes there.
async fn read_mute(served: &Served, room: i64, member: Member, raw: RawQuery) -> Answered {
  let asked = query::<Asked>(raw)?;
  let receiver: Receiver = (*served.receiver).clone();

  held(&receiver, room).await?;

  let muted = match member.sender(&receiver).await? {
    Some(sender) => is_muted(&receiver, room, sender).await.map_err(reached)?,
    None => false,
  };
  let by = queried_account("by", &asked.by)?.map(|by| by.to_string()).unwrap_or_default();
  let may_write = governs_room(&receiver, &by, room).await?;
  let mutable = !member.is_admin(&receiver).await?;

  answered(json!({ "muted": muted, "mutable": mutable, "mayWrite": may_write }))
}

// The member muted or let wake the room again by whoever governs it, answered with the mute as it now stands.
async fn write_mute(served: &Served, member: Member, writable: WritableRoom, muted: bool) -> Answered {
  let room = writable.room;
  let by = by_of(&writable)?;
  let receiver: Receiver = (*served.receiver).clone();

  held(&receiver, room).await?;

  if member.is_admin(&receiver).await? {
    return Err(owner_not_muted());
  }
  if !governs_room(&receiver, &by.to_string(), room).await? {
    return Err(super::not_room_leader("a member's mute is written"));
  }

  let sender = if muted {
    Some(member.made_sender(&receiver).await?)
  } else {
    member.sender(&receiver).await?
  };

  if let Some(sender) = sender {
    set_muted(receiver.db(), room, sender, muted).await.map_err(store)?;
  }

  answered(json!({ "muted": muted }))
}

/// `GET /rooms/{roomId}/accounts/{account}/mutes?by=`: whether an account is muted in the room.
pub async fn read_account_mute(
  State(served): State<Served>,
  Path((room, account)): Path<(i64, String)>,
  raw: RawQuery,
) -> Answered {
  read_mute(&served, room, Member::account(&account)?, raw).await
}

/// `PUT /rooms/{roomId}/accounts/{account}/mutes`: an account muted in the room.
pub async fn mute_account(
  State(served): State<Served>,
  Path((_, account)): Path<(i64, String)>,
  writable: WritableRoom,
) -> Answered {
  write_mute(&served, Member::account(&account)?, writable, true).await
}

/// `DELETE /rooms/{roomId}/accounts/{account}/mutes?by=`: an account's mute in the room lifted.
pub async fn unmute_account(
  State(served): State<Served>,
  Path((_, account)): Path<(i64, String)>,
  writable: WritableRoom,
) -> Answered {
  write_mute(&served, Member::account(&account)?, writable, false).await
}

/// `GET /rooms/{roomId}/members/{person}/mutes?by=`: whether a person a chat service lists is muted in the room.
pub async fn read_person_mute(
  State(served): State<Served>,
  Path((room, person)): Path<(i64, String)>,
  raw: RawQuery,
) -> Answered {
  read_mute(&served, room, Member::person(&person)?, raw).await
}

/// `PUT /rooms/{roomId}/members/{person}/mutes`: a person a chat service lists muted in the room.
pub async fn mute_person(
  State(served): State<Served>,
  Path((_, person)): Path<(i64, String)>,
  writable: WritableRoom,
) -> Answered {
  write_mute(&served, Member::person(&person)?, writable, true).await
}

/// `DELETE /rooms/{roomId}/members/{person}/mutes?by=`: a person's mute in the room lifted.
pub async fn unmute_person(
  State(served): State<Served>,
  Path((_, person)): Path<(i64, String)>,
  writable: WritableRoom,
) -> Answered {
  write_mute(&served, Member::person(&person)?, writable, false).await
}
