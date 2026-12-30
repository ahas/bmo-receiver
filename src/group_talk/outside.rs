//! A talk in a room with an outside messenger that another server's person joins (docs/federation.md, 「A talk in a
//! room with an outside messenger」): a shared room made for that talk alone, bound to the room's number for its
//! words and keys, so the room's title, people and ties are left as they are.

use ::federation::ids::{RoomId, ServerName};
use ::federation::tokens::InviteCode;

use super::{Joined, Refused, join, kept_seat, links, mesh, policy, sits_in, start};
use crate::federation::{room, store, supervisors, talks};
use crate::receiver::Receiver;
use crate::receiver::wake::agents;
use crate::roads::Road;
use crate::roads::providers::{self, Carried, Delivery, SaidBy};
use crate::{Fault, one};

// How long a code into a talk's own room lets another server in.
const CODE_HOURS: u32 = 1;

fn unmade(why: room::Unmade) -> Refused {
  match why {
    room::Unmade::Code => Refused::NoLink,
    room::Unmade::Off => Refused::NoMove,
    why => Refused::Unread(why.to_string()),
  }
}

/// Whether a supervisor's words in the room under `chat` go to the talk's room besides: it sits in a talk whose
/// room is bound to that number.
pub async fn speaks_on(db: &sea_orm::DatabaseConnection, chat: i64, said_by: &SaidBy) -> bool {
  let SaidBy::Agent { agent, .. } = said_by else { return false };

  matches!(store::bound_room(db, chat).await, Ok(Some(_)))
    && matches!(kept_seat(db, chat, agent).await, Ok(Some(_)))
}

/// Everyone of this server seated in the room's talk made a member of the room bound for it, where one is.
pub async fn seat_all(receiver: &Receiver, chat: i64) -> Result<(), Fault> {
  let Some((room, _)) = store::bound_room(receiver.db(), chat).await? else {
    return Ok(());
  };
  let Some(state) = receiver.group_talks().state(chat) else { return Ok(()) };

  for seat in state.seats.iter().filter(|seat| seat.sits()) {
    let Some(account) = seat.account else { continue };
    let taken = match &seat.agent {
      None => room::take_in(receiver, room, account).await.map_err(|why| why.to_string()),
      Some(agent) => {
        let found = agents::registered(receiver, agent).await.ok().flatten();
        let label = found.and_then(|found| found.call_names.first().cloned());

        supervisors::seated(receiver, room, account, agent, label.as_deref().unwrap_or(agent))
          .await
          .map_err(|why| why.to_string())
      }
    };

    if let Err(why) = taken {
      eprintln!("chat {chat}: {} was not taken into the talk's room: {why}", seat.name);
    }
  }

  Ok(())
}

/// A code another server's person moves into the link's talk with, the talk's own room made the first time.
pub async fn move_code(receiver: &Receiver, link: links::Open) -> Result<String, Refused> {
  let groups = receiver.group_talks().clone();
  let room = {
    let _changing = groups.changing.lock().await;

    if receiver.federation().is_none() || store::room_of(receiver.db(), link.room).await?.is_some() {
      return Err(Refused::NoMove);
    }

    match store::bound_room(receiver.db(), link.room).await? {
      Some((room, _)) => room,
      None => made(receiver, link).await?,
    }
  };
  let (code, ..) = room::invite_code(receiver, room, link.account, None, CODE_HOURS)
    .await
    .map_err(unmade)?;

  Ok(code)
}

async fn made(receiver: &Receiver, link: links::Open) -> Result<RoomId, Refused> {
  if links::messengers(receiver, link.room).await?.is_empty() {
    return Err(Refused::NoMove);
  }

  let title = one(
    receiver.db(),
    r#"SELECT "title" FROM "chat_titles" WHERE "chat_id" = $1"#,
    vec![link.room.into()],
  )
  .await?
  .map(|row| row.try_get::<String>("", "title"))
  .transpose()
  .map_err(Fault::from)?
  .unwrap_or_default();
  let room = room::make(receiver, link.account, &title).await.map_err(unmade)?;

  store::bind(receiver.db(), link.room, room, true).await?;
  seat_all(receiver, link.room).await?;
  mesh::opened(receiver, link.room).await?;

  Ok(room)
}

/// `account` of this server come by `code` into another server's talk: in this server's record of the same
/// outside room where the person sits in one, else in a shared room of its own. Answered with its number.
pub async fn arrive(
  receiver: &Receiver,
  account: i64,
  code: &str,
  name: &str,
) -> Result<(i64, Joined), Refused> {
  let federation = receiver.federation().cloned().ok_or(Refused::NoMove)?;
  let named = InviteCode::decode(code).map_err(|_| Refused::NoLink)?;
  let room = room::come(receiver, account, code).await.map_err(unmade)?;
  let server: &ServerName =
    named.servers.iter().find(|server| **server != federation.name).ok_or(Refused::NoLink)?;
  let (talk, outside) = talks::outside(&federation, room, server)
    .await
    .map_err(|why| Refused::Unread(why.to_string()))?;

  talk.ok_or(Refused::NoTalk)?;

  let chat = match store::talk_chat_of(receiver.db(), room).await? {
    Some(chat) => chat,
    None => match same_room(receiver, account, outside).await? {
      Some(chat) => {
        store::bind(receiver.db(), chat, room, false).await?;

        chat
      }
      None => {
        let chat = room::open(receiver, room, account).await.map_err(unmade)?;

        supervisors::bring(receiver, room, chat, account)
          .await
          .map_err(|why| Refused::Unread(why.to_string()))?;

        chat
      }
    },
  };

  crate::federation::profiles::offer(receiver, room, account)
    .await
    .map_err(|why| Refused::Unread(why.to_string()))?;
  crate::federation::incoming::apply(receiver, room)
    .await
    .map_err(|why| Refused::Unread(why.to_string()))?;

  let joined = match receiver.group_talks().state(chat) {
    Some(state) => join(receiver, chat, state.id, account, name).await?,
    None => start(receiver, chat, account, name).await?,
  };

  Ok((chat, joined))
}

// This server's record of the outside room another server names, where `account` sits in it.
async fn same_room(
  receiver: &Receiver,
  account: i64,
  outside: Option<talks::Outside>,
) -> Result<Option<i64>, Refused> {
  let Some(outside) = outside else { return Ok(None) };
  let ours = links::messengers(receiver, outside.chat).await?;

  if !ours.iter().any(|key| outside.providers.contains(key))
    || store::room_of(receiver.db(), outside.chat).await?.is_some()
    || sits_in(receiver, outside.chat, account).await.is_err()
  {
    return Ok(None);
  }

  Ok(Some(outside.chat))
}

/// Another server's words said aloud in the talk, carried to this room's outside messenger under their speaker's
/// name.
pub async fn carry(
  receiver: &Receiver,
  chat: i64,
  message: i64,
  (name, words): (&str, &str),
) -> Result<(), Fault> {
  let text = receiver_policy::fill_marks(&policy().far_said, &[("name", name), ("text", words)]);
  let delivery = Delivery {
    chat_id: chat,
    message_id: message,
    reply_to: None,
    said_by: SaidBy::Room,
    standing: vec![Road::Record.key().to_owned()],
    barred: vec![],
    carried: Carried::words(&text),
    prefix: None,
    quoted_passage: None,
  };
  let messengers = links::messengers(receiver, chat).await.unwrap_or_default();

  for key in &messengers {
    providers::carry_to(receiver.db(), receiver.roads(), &delivery, key, false).await;
  }

  Ok(())
}
