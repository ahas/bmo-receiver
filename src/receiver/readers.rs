//! Whether a chat service is asked to read one person's own messenger account, and which of its rooms
//! (docs/receiver.md, 「A room read through a person's account」). Whose account heard a line stands on the
//! message row beside the road it came in on, and everything here reads that back: the rooms of one account on
//! one service, and the account's own setting on it.

use std::collections::BTreeSet;

use bmo_chat_client::{OwnNode, ReceiverAccount, ReceiverRoom};

use super::wake::agents::{self, Designated};
use super::{Receiver, figures, reads};
use crate::roads::{added, providers};
use crate::store::settings;
use crate::{Fault, accounts, all};

/// The setting that marks the one pass letting the leader into each room opened with no member as done.
pub const OPENERS_LET_IN: &str = "openers_let_in";

/// Whether the receiver holds words of this room that this chat service read through this person's account.
pub async fn holds_through(
  receiver: &Receiver,
  chat_id: i64,
  via: &str,
  account: i64,
) -> Result<bool, Fault> {
  let held = all(
    receiver.db(),
    r#"SELECT 1 FROM "messages" WHERE "chat_id" = $1 AND "via" = $2 AND "reader_account" = $3 LIMIT 1"#,
    vec![chat_id.into(), via.into(), account.into()],
  )
  .await?;

  Ok(!held.is_empty())
}

/// The rooms of one account the receiver asks a chat service to read: every room it holds words of read through
/// that account on that service, and every room added on that service through that account (docs/receiver.md, 「A
/// room read through a person's account」), each with the oldest message it holds of it and `read` true where the
/// room was added on that service, in ascending order of room number. A room of the account it holds nothing of
/// stands in no list: the account's being read is the asking for those.
pub async fn rooms_of(receiver: &Receiver, via: &str, account: i64) -> Result<Vec<ReceiverRoom>, Fault> {
  let roads = receiver.roads().kept_alone();
  let mut rooms: BTreeSet<i64> = all(
    receiver.db(),
    r#"SELECT DISTINCT "chat_id" FROM "messages" WHERE "reader_account" = $1 AND "via" = $2"#,
    vec![account.into(), via.into()],
  )
  .await?
  .iter()
  .map(|row| row.try_get::<i64>("", "chat_id"))
  .collect::<Result<_, _>>()?;

  for added in added::through(receiver.db(), account).await? {
    if providers::read_asked(receiver.db(), &roads, added, via).await? {
      rooms.insert(added);
    }
  }

  let mut answered = Vec::with_capacity(rooms.len());

  for chat_id in rooms {
    let oldest = reads::oldest(receiver.db(), chat_id).await?;

    answered.push(ReceiverRoom {
      id: chat_id,
      listened: receiver.listens(chat_id).await?,
      read: providers::read_asked(receiver.db(), &roads, chat_id, via).await?,
      oldest_message_id: oldest.map(|(message_id, _)| message_id),
      oldest_sent_at: oldest.map(|(_, sent_at)| sent_at),
    });
  }

  Ok(answered)
}

/// Whether the receiver asks one chat service to read one person's messenger account, and which of its rooms: none
/// where it asks for nothing of the account, which is what it does for a person who set no account on that service
/// and for any account the chain holds no setting for. Everyone's account is asked of alike: a room is read as
/// the account it was added through, the one whose node it stands on.
///
/// A chain that cannot be read fails the call rather than answers that nothing is asked, so a service never
/// stops reading a person's chats on a moment's outage.
pub async fn one(receiver: &Receiver, via: &str, account: i64) -> Result<Option<ReceiverAccount>, String> {
  let Some(set) = receiver.roads().messenger_of(account, via).await.map_err(|why| {
    format!("the messenger account of account {account} on {via} could not be read: {why}")
  })?
  else {
    return Ok(None);
  };
  Ok(Some(ReceiverAccount {
    account_id: account,
    mode: set.mode,
    handle: set.handle,
    node: set.node,
    rooms: rooms_of(receiver, via, account).await.map_err(|why| why.to_string())?,
  }))
}

/// The node a person's own PC stands as, for the chat service `via` to place a look on for their own sign-in alone,
/// reading nothing of their chats: the machine their account is bound to, where they set no account on that service,
/// one who set one being placed as they set it; none where they are bound to none (docs/receiver.md, 「A person's
/// messenger account」).
pub async fn own_node(receiver: &Receiver, via: &str, account: i64) -> Result<Option<OwnNode>, String> {
  if receiver
    .roads()
    .messenger_of(account, via)
    .await
    .map_err(|why| format!("the messenger account of account {account} on {via} could not be read: {why}"))?
    .is_some()
  {
    return Ok(None);
  }

  Ok(receiver.roads().own_machine(account).await?.map(|node| OwnNode {
    account_id: account,
    node,
  }))
}

/// The accounts the receiver asks one chat service to read, in ascending order of account, only those after
/// `after` and at most `limit`: every person who set an account on that service. A person the chain cannot be read
/// for fails the page, as one account does.
pub async fn every(
  receiver: &Receiver,
  via: &str,
  after: Option<i64>,
  limit: Option<u32>,
) -> Result<Vec<ReceiverAccount>, String> {
  let people = receiver.roads().people().await?;
  let mut accounts = Vec::new();

  for account in people.into_iter().filter(|account| after.is_none_or(|after| *account > after)) {
    if limit.is_some_and(|limit| accounts.len() >= limit as usize) {
      break;
    }
    if let Some(read) = one(receiver, via, account).await? {
      accounts.push(read);
    }
  }

  Ok(accounts)
}

/// Once at start, the rooms recorded before the record named whose account added them given the account the web unit
/// links to the deployment's own sender, the one account rooms were added through then (docs/receiver.md, 「Adding a
/// room」). Nothing is filled while that account is not known; the next start asks again.
pub async fn unrecorded_rooms_filled(receiver: &Receiver) -> Result<u64, String> {
  let Some(account) = crate::accounts::owner_account(receiver).await.map_err(|why| why.to_string())? else {
    return Ok(0);
  };

  added::unrecorded_filled(receiver.db(), account).await.map_err(|why| why.detail)
}

/// Once, each agent room opened with no member given the one account leading it (docs/receiver.md, 「Console rooms
/// and accounts」). Every supervisor the room names counts, asleep or turned off there too; a room naming one the
/// agency does not list, led by several accounts or by a unit is left as it is. Nothing is marked done unless the
/// agency's list was read, so the next start asks again.
pub async fn openers_let_in(receiver: &Receiver) -> Result<u64, String> {
  let db = receiver.db();
  let why = |fault: Fault| fault.detail;

  if settings::get(db, OPENERS_LET_IN).await.map_err(why)?.is_some() {
    return Ok(0);
  }

  let listed = receiver.units().agency.supervisors().await.map_err(|why| why.to_string())?;
  let registered: Vec<Designated> = listed.agents.iter().map(|agent| Designated::of(agent, "")).collect();
  let mut filled = 0;

  for room in accounts::never_joined_rooms(db).await.map_err(why)? {
    let names = figures::answerers(db, room).await.map_err(why)?;
    let named: Vec<Designated> =
      registered.iter().filter(|agent| names.contains(&agent.name)).cloned().collect();

    if named.len() < names.len() {
      println!(
        "bmo-receiver: room {room} names a supervisor the agency does not list, so no one is let in"
      );
      continue;
    }

    if let [leader] = agents::leaders_of(&named)[..]
      && agents::leading_units(&named).is_empty()
    {
      accounts::let_in(db, room, leader, leader).await.map_err(why)?;
      filled += 1;
    }
  }

  settings::set(db, OPENERS_LET_IN, "done").await.map_err(why)?;

  Ok(filled)
}
