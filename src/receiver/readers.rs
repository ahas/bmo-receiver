//! Whether a chat service is asked to read one person's own messenger account, and which of its rooms
//! (docs/receiver.md, 「A room read through a person's account」). Whose account heard a line stands on the
//! message row beside the road it came in on, and everything here reads that back: the rooms of one account on
//! one service, and the account's own setting on it.

use bmo_chat_client::{ReceiverAccount, ReceiverRoom};

use super::Receiver;
use crate::{Fault, all};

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
/// that account on that service, each with the oldest message it holds of it, in ascending order of room number.
/// No other room is asked of a person's account, so a person's chats are never a way into a room the receiver
/// reads another way.
pub async fn rooms_of(receiver: &Receiver, via: &str, account: i64) -> Result<Vec<ReceiverRoom>, Fault> {
  let rows = all(
    receiver.db(),
    r#"SELECT DISTINCT ON ("chat_id") "chat_id", "message_id", "sent_at" FROM "messages"
       WHERE "reader_account" = $1 AND "via" = $2 ORDER BY "chat_id", "sent_at", "rowid""#,
    vec![account.into(), via.into()],
  )
  .await?;
  let mut rooms: Vec<ReceiverRoom> = vec![];

  // One row a room: the oldest message the receiver holds of it.
  for row in &rows {
    let (chat_id, message_id, sent_at) = (
      row.try_get::<i64>("", "chat_id")?,
      row.try_get::<i64>("", "message_id")?,
      row.try_get::<i64>("", "sent_at")?,
    );

    rooms.push(ReceiverRoom {
      id: chat_id,
      listened: receiver.listens(chat_id).await?,
      read: true,
      oldest_message_id: Some(message_id),
      oldest_sent_at: Some(sent_at),
    });
  }

  Ok(rooms)
}

/// Whether the receiver asks one chat service to read one person's messenger account, and which of the rooms of
/// it it holds words of: none where it asks for nothing of the account, which is what it does for a person who set
/// no account on that service, for any account the chain holds no setting for, and for the platform
/// administrator's, whose account is the deployment's own on every service.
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
