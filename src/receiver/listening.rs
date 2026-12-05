//! Whether the receiver listens to a room (docs/wake.md, 「Who reaches the session」; docs/store.md,
//! `allowed_chats` and `denied_chats`): the rooms the console's room list holds less the ones the owner denied, the
//! owner's private room always among them. A room the receiver does not listen to wakes nobody, and is kept unless
//! it stands on no list and the owner chose not to keep such a room (docs/receiver.md, 「Keeping a room never
//! added」).

use sea_orm::DatabaseConnection;

use super::pinned;
use crate::{Fault, one};

/// What puts a room on the console's room list, each read off the receiver's own record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Standing {
  /// The owner's private room.
  pub owner_room: bool,
  /// On the listen list: the owner allowed it with his allow command and has not denied it since.
  pub allowed: bool,
  /// Denied with the owner's deny command and not allowed since: kept, carried and never answered.
  pub denied: bool,
  /// Added from a chat service.
  pub added: bool,
  /// Naming the supervisors that answer it.
  pub supervised: bool,
  /// Pinned over the rest.
  pub pinned: bool,
}

impl Standing {
  /// Whether the room is listened to: the owner's private room always, and a room the console's room list holds
  /// unless the owner denied it.
  pub fn listened(self) -> bool {
    self.owner_room || (!self.denied && (self.allowed || self.added || self.supervised || self.pinned))
  }

  /// Whether anything of the record holds the room: the owner's private room, or a room allowed, denied, added,
  /// naming its supervisors or pinned. A room nothing holds is kept only as the owner's keeping choice says.
  pub fn held(self) -> bool {
    self.owner_room || self.allowed || self.denied || self.added || self.supervised || self.pinned
  }

  /// What the record says of one room, `owner_room` being the owner's private room as found.
  pub async fn of(db: &DatabaseConnection, owner_room: Option<i64>, chat_id: i64) -> Result<Self, Fault> {
    let held = |table: &'static str| async move {
      Ok::<bool, Fault>(
        one(
          db,
          &format!(r#"SELECT 1 AS "held" FROM "{table}" WHERE "chat_id" = $1 LIMIT 1"#),
          vec![chat_id.into()],
        )
        .await?
        .is_some(),
      )
    };

    Ok(Self {
      owner_room: owner_room == Some(chat_id),
      allowed: held("allowed_chats").await?,
      denied: held("denied_chats").await?,
      added: held("added_rooms").await?,
      supervised: held("room_supervisors").await?,
      pinned: pinned::pinned(db).await?.contains(&chat_id),
    })
  }
}

/// Whether the receiver listens to a room, `owner_room` being the deployment's private room.
pub async fn listens(
  db: &DatabaseConnection,
  owner_room: Option<i64>,
  chat_id: i64,
) -> Result<bool, Fault> {
  if owner_room == Some(chat_id) {
    return Ok(true);
  }

  Ok(Standing::of(db, owner_room, chat_id).await?.listened())
}
