//! A talk in a room with an outside messenger that another server's person joins (docs/federation.md, 「A talk in a
//! room with an outside messenger」): a shared room made for that talk alone, bound to the room's number for its
//! words and keys, so the room's title, people and ties are left as they are.

use ::federation::ids::{RoomId, ServerName};
use ::federation::tokens::InviteCode;
use receiver_policy::roads::ROADS;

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
  let code = room::code_of_member(receiver, room, CODE_HOURS).await.map_err(unmade)?;

  Ok(code)
}

async fn made(receiver: &Receiver, link: links::Open) -> Result<RoomId, Refused> {
  if links::messengers(receiver, link.room).await?.is_empty() {
    return Err(Refused::NoMove);
  }

  let title = title_of(receiver, link.room).await?;
  let room = room::make(receiver, link.account, &title).await.map_err(unmade)?;

  store::bind(receiver.db(), link.room, room, true).await?;
  seat_all(receiver, link.room).await?;
  mesh::opened(receiver, link.room).await?;

  Ok(room)
}

/// The title the room under `chat` goes by here, empty where it has none.
pub async fn title_of(receiver: &Receiver, chat: i64) -> Result<String, Fault> {
  let sql = r#"SELECT "title" FROM "chat_titles" WHERE "chat_id" = $1"#;
  let row = one(receiver.db(), sql, vec![chat.into()]).await?;

  Ok(row.map(|row| row.try_get::<String>("", "title")).transpose()?.unwrap_or_default())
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

  let (chat, bound) = match store::talk_chat_of(receiver.db(), room).await? {
    Some(chat) => (chat, false),
    None => match same_room(receiver, account, outside).await? {
      Some(chat) => {
        store::bind(receiver.db(), chat, room, false).await?;

        (chat, true)
      }
      None => (opened(receiver, room, account).await?, false),
    },
  };

  match seated(receiver, room, (chat, bound), account, name).await {
    Ok(joined) => Ok((chat, joined)),
    Err(why) => {
      // A binding with no one of this server in its talk would take the next talk's words.
      if bound {
        store::unbind(receiver.db(), chat).await?;
      }

      Err(why)
    }
  }
}

async fn opened(receiver: &Receiver, room: RoomId, account: i64) -> Result<i64, Refused> {
  let chat = room::open(receiver, room, account).await.map_err(unmade)?;

  supervisors::bring(receiver, room, chat, account)
    .await
    .map_err(|why| Refused::Unread(why.to_string()))?;

  Ok(chat)
}

// The person seated in this server's talk for the room, one already standing connected to the others.
async fn seated(
  receiver: &Receiver,
  room: RoomId,
  (chat, bound): (i64, bool),
  account: i64,
  name: &str,
) -> Result<Joined, Refused> {
  crate::federation::profiles::offer(receiver, room, account)
    .await
    .map_err(|why| Refused::Unread(why.to_string()))?;
  crate::federation::incoming::apply(receiver, room)
    .await
    .map_err(|why| Refused::Unread(why.to_string()))?;

  let Some(state) = receiver.group_talks().state(chat) else {
    return Ok(start(receiver, chat, account, name).await?);
  };
  let joined = join(receiver, chat, state.id, account, name).await?;

  if bound {
    mesh::opened(receiver, chat).await?;
  }

  Ok(joined)
}

// This server's record of the outside room another server names, where `account` sits in it.
async fn same_room(
  receiver: &Receiver,
  account: i64,
  outside: Option<talks::Outside>,
) -> Result<Option<i64>, Refused> {
  let Some(outside) = outside else { return Ok(None) };
  let ours = links::messengers(receiver, outside.chat).await?;
  let numbered_here = (ROADS.record.rooms_from..=ROADS.record.rooms_to).contains(&outside.chat);

  if numbered_here
    || outside.title.is_empty()
    || title_of(receiver, outside.chat).await? != outside.title
    || !ours.iter().any(|key| outside.providers.contains(key))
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
