//! The folders that are an account's own ground on this machine, which the acting-account route answers
//! and a unit opening a path a caller names judges that path against (docs/api.md, 「Supervisors」; the
//! agency's `docs/account-isolation.md`, 「A hosted entry's path」).
//!
//! Two units keep the ground: the agency keeps the account's isolation home and the work folder of every
//! agent it owns, and this unit keeps the folders of the rooms the account stands in. The route hands the
//! whole to whoever asks, so a unit never gathers folders of its own.

use crate::accounts::{private_rooms_of, rooms_of};
use crate::receiver::{NotReceived, Receiver};

/// The folders an account may open on this machine: what the agency answers of it, its isolation home and
/// the work folder of each of its agents, then every room it stands in, in room order, each with the three
/// folders of its kept files, its pictures and its outbox in store order.
///
/// A folder is answered whether or not it stands yet. The ground says where an account's work may stand,
/// not that a folder already does, and the opening of a path decides by walking beneath the folder.
pub async fn folders(receiver: &Receiver, account: i64) -> Result<Vec<String>, NotReceived> {
  let mut folders = receiver.units().agency.person_ground(account).await?.folders;

  let mut rooms: Vec<i64> = rooms_of(receiver.db(), account).await?;

  rooms.extend(private_rooms_of(receiver, account).await?);
  rooms.sort_unstable();
  rooms.dedup();

  let root = receiver.data_root();

  folders.extend(rooms.iter().flat_map(|room| {
    root
      .room_store_folders(*room)
      .into_iter()
      .map(|folder| folder.to_string_lossy().into_owned())
  }));

  Ok(folders)
}
