//! The receiver's names in the account service's relation store, the one authority over who reaches what
//! (`docs/receiver.md`, 「Who may do what」): the receiver writes the relations its own data holds and asks the
//! store, keeping no permission rule of its own. A store that does not answer refuses: no rule stands in for it.

use receiver_ports::http::PortFailure;
use receiver_ports::web::Relation;

use crate::receiver::Receiver;

/// The object the platform's own standing is held on.
pub const PLATFORM: &str = "platform:root";

/// The relation a platform administrator holds on [`PLATFORM`].
pub const ADMIN: &str = "admin";

/// The relation an account holds on what is its own.
pub const OWNER: &str = "owner";

/// The relation an account holds on a room it is a member of.
pub const MEMBER: &str = "member";

/// A console account as a subject.
pub fn user(account: impl std::fmt::Display) -> String {
  format!("user:{account}")
}

/// A room of the receiver's as an object.
pub fn room(chat: i64) -> String {
  format!("receiver/room:{chat}")
}

/// One relation tuple.
pub fn tuple(subject: impl Into<String>, relation: &str, object: impl Into<String>) -> Relation {
  Relation {
    subject: subject.into(),
    relation: relation.to_owned(),
    object: object.into(),
  }
}

/// Whether the store says the account is a platform administrator. An account named by nothing is none, and the
/// store is not asked.
pub async fn platform_admin(receiver: &Receiver, account: &str) -> Result<bool, PortFailure> {
  let account = account.trim();

  if account.is_empty() {
    return Ok(false);
  }

  receiver.units().web.relation_allowed(&tuple(user(account), ADMIN, PLATFORM)).await
}

/// Whether the store says the account holds the relation on a room.
pub async fn on_room(
  receiver: &Receiver,
  account: impl std::fmt::Display,
  relation: &str,
  chat: i64,
) -> Result<bool, PortFailure> {
  receiver.units().web.relation_allowed(&tuple(user(account), relation, room(chat))).await
}

/// An organisation unit as a subject.
pub fn unit(id: impl std::fmt::Display) -> String {
  format!("unit:{id}")
}

/// Whether the store says the account governs a room, holding `admin` on it: the room's owners, the heads of their
/// units and the platform administrators, by the store's own rules (`docs/receiver.md`, 「Who governs a room」). The
/// room's owners are written first, as the agency names its leaders now ([`room_owned_by`]). An account named by
/// nothing governs nothing, and the store is not asked.
pub async fn governs_room(
  receiver: &Receiver,
  account: &str,
  chat: i64,
  owners: &[String],
) -> Result<bool, PortFailure> {
  let account = account.trim();

  if account.is_empty() {
    return Ok(false);
  }

  room_owned_by(receiver, chat, owners).await?;
  receiver.units().web.relation_allowed(&tuple(user(account), ADMIN, room(chat))).await
}

/// The room's `owner` tuples brought to the subjects given: each one missing written, each one held that is not
/// among them removed, so the store holds the room's owners as they stand now.
pub async fn room_owned_by(receiver: &Receiver, chat: i64, owners: &[String]) -> Result<(), PortFailure> {
  let web = &receiver.units().web;
  let object = room(chat);
  let held = web.relation_holders(OWNER, &object).await?;

  for owner in owners.iter().filter(|owner| !held.contains(owner)) {
    web.relation_written(&tuple(owner.as_str(), OWNER, object.as_str())).await?;
  }

  for gone in held.iter().filter(|held| !owners.contains(held)) {
    web.relation_removed(&tuple(gone.as_str(), OWNER, object.as_str())).await?;
  }

  Ok(())
}

/// Every `owner` tuple a removed room held, removed with its registration.
pub async fn room_let_go(receiver: &Receiver, chat: i64) -> Result<(), PortFailure> {
  room_owned_by(receiver, chat, &[]).await
}

/// The accounts the store names platform administrators, by their keys; a unit holding the standing names none
/// here, and a subject that is no account's key is passed over.
pub async fn platform_admins(receiver: &Receiver) -> Result<Vec<i64>, PortFailure> {
  let held = receiver.units().web.relation_holders(ADMIN, PLATFORM).await?;

  Ok(
    held
      .iter()
      .filter_map(|subject| subject.strip_prefix("user:")?.trim().parse().ok())
      .collect(),
  )
}

/// The senders whose words carry a platform administrator's standing: each sender the web unit links to an account
/// the store names a platform administrator. Read afresh as words arrive and a round opens, and held between those
/// reads for what decides without waiting; before the first read, and while the store does not answer, the set
/// last read stands, and before any read none does.
#[derive(Debug, Default)]
pub struct AdminSenders {
  held: std::sync::RwLock<std::collections::BTreeSet<i64>>,
}

impl AdminSenders {
  /// Whether the sender's words carry the standing, as last read.
  pub fn holds(&self, sender: i64) -> bool {
    self.held.read().unwrap_or_else(std::sync::PoisonError::into_inner).contains(&sender)
  }

  /// Whether words of the sender, where one is named, carry the standing, as last read.
  pub fn holds_sender(&self, sender: Option<i64>) -> bool {
    sender.is_some_and(|sender| self.holds(sender))
  }

  /// Whether every sender given carries it, as last read; none given carries nothing.
  pub fn hold_all(&self, senders: impl IntoIterator<Item = i64>) -> bool {
    let held = self.held.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut any = false;

    for sender in senders {
      if !held.contains(&sender) {
        return false;
      }

      any = true;
    }

    any
  }

  /// The set read afresh from the store and the web unit's links; the set last read stands where either fails.
  pub async fn read(&self, receiver: &Receiver) {
    match admin_senders(receiver).await {
      Ok(senders) => {
        *self.held.write().unwrap_or_else(std::sync::PoisonError::into_inner) = senders;
      }
      Err(why) => println!("bmo-receiver: the platform administrators' senders were not read: {why}"),
    }
  }
}

async fn admin_senders(receiver: &Receiver) -> Result<std::collections::BTreeSet<i64>, PortFailure> {
  let mut senders = std::collections::BTreeSet::new();

  for account in platform_admins(receiver).await? {
    senders.extend(receiver.units().web.senders_of_user(&account.to_string()).await?);
  }

  Ok(senders)
}
