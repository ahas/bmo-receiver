//! An invitation into a talk of several, kept as a message of the room that wakes nobody (docs/messages.md,
//! 「The talk of several」).

use serde_json::{Value, json};

use super::{Joined, Refused, join, lines, links, mesh, policy, shared, sits_in, standing_talk, start};
use crate::receiver::Receiver;
use crate::receiver::agent_pictures::People;
use crate::roads::Road;
use crate::roads::providers::SaidBy;
use crate::roads::record;
use crate::{Fault, accounts, one};

/// An invitation made: its message, and the link posted to the room's outside messenger.
pub struct Invited {
  pub message: i64,
  pub link: Option<links::Made>,
}

/// The room's people asked into the talk by one seated in it. A room with an outside messenger is posted a link
/// besides, made of `address`, the console's own.
pub async fn invite(
  receiver: &Receiver,
  room: i64,
  talk: i64,
  account: i64,
  address: Option<&str>,
) -> Result<Invited, Refused> {
  sits_in(receiver, room, account).await?;

  let state = standing_talk(receiver.group_talks(), room, talk)?;
  let seat = state.person(account).filter(|seat| seat.sits()).ok_or(Refused::NotSeated)?;
  let messengers = links::messengers(receiver, room).await?;
  let address = match (messengers.is_empty(), address) {
    (true, _) => None,
    (false, Some(address)) => Some(links::address(address).ok_or(Refused::NoAddress)?),
    (false, None) => return Err(Refused::NoAddress),
  };
  let speaking = accounts::speaker(receiver, account)
    .await
    .map_err(|why| Refused::Unread(why.to_string()))?;
  let text = receiver_policy::fill_marks(&policy().invite, &[("name", &seat.name)]);
  let kept = record::Kept {
    chat_id: room,
    number: None,
    text: &text,
    reply_to: None,
    via: Road::Record.key(),
    sender_id: Some(speaking),
    name: &seat.name,
    agent: None,
    voice: None,
    line: None,
    files_follow: false,
  };
  let message = record::keep(receiver.db(), receiver.news(), &People::of(receiver), kept).await?;
  let line = json!({ "code": record::LIVE_INVITE, "fields": { "talkId": talk, "name": seat.name } });

  record::mark_line(receiver.db(), (room, message), record::LIVE_INVITE, &line).await?;
  receiver.news().publish(&crate::events::message_changed(room, message));

  let said = SaidBy::Account {
    account,
    name: seat.name.clone(),
  };
  let place = lines::Line {
    seat: seat.id,
    more: false,
    at: crate::now_ms(),
    invite: Some(talk),
    guest: None,
  };

  shared(receiver, (room, message), said, &text, place, false).await;

  let link = match address {
    Some(address) => {
      let made = links::make(receiver, room, talk, account).await?;

      links::post(receiver, (room, message), &messengers, &seat.name, &made.at(&address)).await;

      Some(made)
    }
    None => None,
  };

  Ok(Invited { message, link })
}

/// Whether a message of the room is an invitation.
pub async fn is_invite(receiver: &Receiver, room: i64, message: i64) -> Result<bool, Fault> {
  Ok(read(receiver, room, message).await?.is_some())
}

// The talk an invitation asks into, and the server that numbers it where that is another.
async fn read(
  receiver: &Receiver,
  room: i64,
  message: i64,
) -> Result<Option<(i64, Option<String>)>, Fault> {
  let row = one(
    receiver.db(),
    r#"SELECT "line" FROM "messages"
       WHERE "chat_id" = $1 AND "message_id" = $2 AND "kind" = $3 AND "deleted_at" IS NULL"#,
    vec![room.into(), message.into(), record::LIVE_INVITE.into()],
  )
  .await?;
  let Some(row) = row else { return Ok(None) };
  let line: Option<String> = row.try_get("", "line")?;
  let fields = line
    .and_then(|line| serde_json::from_str::<Value>(&line).ok())
    .map(|line| line["fields"].clone());

  Ok(
    fields
      .and_then(|fields| Some((fields["talkId"].as_i64()?, fields["server"].as_str().map(str::to_owned)))),
  )
}

/// `account` seated by an invitation: in the talk it names, or, where another server's person asked, in this
/// server's own for the room while theirs stands.
pub async fn accept(
  receiver: &Receiver,
  room: i64,
  message: i64,
  account: i64,
  name: &str,
) -> Result<Joined, Refused> {
  sits_in(receiver, room, account).await?;

  let (talk, server) = read(receiver, room, message).await?.ok_or(Refused::NoTalk)?;
  let Some(server) = server else {
    return join(receiver, room, talk, account, name).await;
  };

  if !mesh::stands_at(receiver, room, &server, talk).await? {
    return Err(Refused::NoTalk);
  }

  match receiver.group_talks().state(room) {
    Some(state) => join(receiver, room, state.id, account, name).await,
    None => start(receiver, room, account, name).await,
  }
}
