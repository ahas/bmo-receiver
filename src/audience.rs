//! Whether someone outside the company sits in a room (docs/receiver.md, 「Whether someone outside the company sits
//! in a room」): a room's audience for a supervisor, `internal` where everyone in it is read and stands in the
//! company of the supervisor's owner, and `external` in every other case, a failure to read among them.

use std::fmt::Display;

use receiver_ports::gate::Audience;

use crate::accounts::{self, Privacy};
use crate::receiver::Receiver;
use crate::receiver::reads::agent_numbers;
use crate::receiver::wake::agents;
use crate::roads::providers;

/// What could not be read on the way to a room's audience, which reads it external.
struct Unread(String);

impl<T: Display> From<T> for Unread {
  fn from(why: T) -> Self {
    Self(why.to_string())
  }
}

/// Who sits in a room: accounts, each its own user, and the people its chat services list, each by its sender
/// number; none where someone sits there whom the receiver cannot name.
struct Seated {
  accounts: Vec<i64>,
  people: Vec<i64>,
}

/// Whether `account` is one of the room's people: a private room's own account, a member, or one a chat service
/// lists there.
pub async fn sits(receiver: &Receiver, room: i64, account: i64) -> Result<bool, String> {
  match accounts::privacy(receiver, room).await.map_err(|why| why.to_string())? {
    Privacy::Of(owner) => return Ok(owner == account),
    Privacy::Sealed => return Ok(false),
    Privacy::Shared => {}
  }

  let members = accounts::members(receiver.db(), room).await.map_err(|why| why.detail)?;

  if members.iter().any(|member| member.account == account) {
    return Ok(true);
  }

  let speaking = accounts::speaker(receiver, account).await.map_err(|why| why.to_string())?;
  let seated = seated(receiver, room).await.map_err(|why| why.0)?;

  Ok(seated.is_some_and(|seated| seated.people.contains(&speaking)))
}

/// Whether a person beside `account` could sit in the room's talk.
pub async fn others_sit(receiver: &Receiver, room: i64, account: i64) -> Result<bool, String> {
  // The people of another server are in no record of who sits here.
  if crate::group_talk::mesh::shared(receiver, room).await.map_err(|why| why.detail)? {
    return Ok(true);
  }

  if !matches!(accounts::privacy(receiver, room).await.map_err(|why| why.to_string())?, Privacy::Shared) {
    return Ok(false);
  }

  let speaking = accounts::speaker(receiver, account).await.map_err(|why| why.to_string())?;
  let Some(seated) = seated(receiver, room).await.map_err(|why| why.0)? else {
    return Ok(true);
  };

  Ok(
    seated.accounts.iter().any(|other| *other != account)
      || seated.people.iter().any(|person| *person != speaking),
  )
}

/// A room's audience for a supervisor, read afresh. A failure to read who sits there or where they stand reads
/// external, and the journal says why.
pub async fn audience(receiver: &Receiver, room: i64, agent: &str) -> Audience {
  match read(receiver, room, agent).await {
    Ok(audience) => audience,
    Err(Unread(why)) => {
      println!(
        "chat {room}: the room reads external for {agent}, since who sits there was not read: {why}"
      );
      Audience::External
    }
  }
}

async fn read(receiver: &Receiver, room: i64, agent: &str) -> Result<Audience, Unread> {
  // A room shared with other servers holds people no company of this one vouches for.
  if receiver.roads().federated(room).await? {
    return Ok(Audience::External);
  }

  // Nor do those a talk brings in: a guest by a link, or another server's person.
  let far = crate::group_talk::mesh::shared(receiver, room)
    .await
    .map_err(|why| Unread(why.detail))?;

  if far || receiver.group_talks().guest_sits(room) {
    return Ok(Audience::External);
  }

  let Some(company) = owners_company(receiver, agent).await? else {
    return Ok(Audience::External);
  };
  let Some(seated) = seated(receiver, room).await? else {
    return Ok(Audience::External);
  };

  for account in seated.accounts {
    if company_of(receiver, &account.to_string()).await? != Some(company) {
      return Ok(Audience::External);
    }
  }

  for person in seated.people {
    let Some(user) = receiver.units().web.user_of_sender(person).await? else {
      return Ok(Audience::External);
    };

    if company_of(receiver, &user).await? != Some(company) {
      return Ok(Audience::External);
    }
  }

  Ok(Audience::Internal)
}

// The company of the account the agency registers as the agent's owner; none for an agent of no account, one the
// agency does not register, and an owner placed in no unit.
async fn owners_company(receiver: &Receiver, agent: &str) -> Result<Option<i64>, Unread> {
  let owner = agents::registered(receiver, agent)
    .await?
    .and_then(|designated| designated.owner_account);

  match owner {
    Some(account) => company_of(receiver, &account.to_string()).await,
    None => Ok(None),
  }
}

async fn company_of(receiver: &Receiver, user: &str) -> Result<Option<i64>, Unread> {
  Ok(receiver.units().web.company_of(user).await?)
}

// A private room seats its one account; a sealed one seats someone not known yet. Any other room seats its members
// by account and everyone each chat service on its list lists in it, less the agents' own numbers.
async fn seated(receiver: &Receiver, room: i64) -> Result<Option<Seated>, Unread> {
  match accounts::privacy(receiver, room).await? {
    Privacy::Of(account) => {
      return Ok(Some(Seated {
        accounts: vec![account],
        people: vec![],
      }));
    }
    Privacy::Sealed => return Ok(None),
    Privacy::Shared => {}
  }

  let db = receiver.db();
  let roads = receiver.roads();
  let accounts = accounts::members(db, room).await?.iter().map(|member| member.account).collect();
  let names: Vec<String> = agents::listed_designated(receiver)
    .await?
    .into_iter()
    .map(|designated| designated.name)
    .collect();
  let own = agent_numbers(db, &names).await?;
  let mut people = vec![];

  // The record is no chat service and lists nobody: whoever reads a room through it is one of its accounts. A
  // road that lists nothing for the room now leaves the room read as one holding someone the receiver cannot
  // name, which is the narrow reading of an audience (`docs/receiver.md`, 「A listing is read beside the call」).
  for key in providers::listed(db, roads, room).await?.providers {
    if roads.chats().road(&key).is_none() {
      continue;
    }

    let Some(crate::listings::Read::Listed(members, _)) = agents::members_on(
      receiver,
      &key,
      room,
      crate::listings::Asked::Audience,
      receiver.listings().spans().first,
    )
    .await
    else {
      return Ok(None);
    };

    for member in members.members {
      let Some(person) = member.person else { return Ok(None) };

      if !own.contains(&person) && !people.contains(&person) {
        people.push(person);
      }
    }
  }

  Ok(Some(Seated { accounts, people }))
}
