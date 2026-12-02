//! A room given another number (docs/receiver.md, 「A room given another number」): how often a move still owed
//! something is taken up again, and the other units' stores read before a room moves.

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomMoves {
  /// How often a move still owed something is taken up again.
  pub again_seconds: u64,
  /// The stores of units that take no telling of a moved room.
  pub stores: Vec<Store>,
}

/// One store read before a room moves: a database of the receiver's own server, or a file under the data root.
#[derive(Clone, Debug, Deserialize)]
pub struct Store {
  /// The unit whose store it is, as the sentence stopping a move names it.
  pub unit: String,
  #[serde(flatten)]
  pub at: StoreAt,
  /// Each table and its column naming a room.
  pub holds: Vec<(String, String)>,
}

/// Where a store stands.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StoreAt {
  Database(String),
  File(String),
}

crate::part!(pub ROOM_MOVES: RoomMoves = "room-moves.toml");
