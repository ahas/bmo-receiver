//! A room given another number (docs/receiver.md, 「A room given another number」): how often a move still owed
//! something is taken up again.

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoomMoves {
  /// How often a move still owed something is taken up again.
  pub again_seconds: u64,
}

crate::part!(pub ROOM_MOVES: RoomMoves = "room-moves.toml");
