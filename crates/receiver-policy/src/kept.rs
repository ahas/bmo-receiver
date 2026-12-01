//! How long the receiver keeps what it reads of another unit before it asks again (docs/receiver.md, 「What is
//! kept for a moment」).

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
  /// How long a chat service's answer about a room is kept, in seconds.
  pub room_seconds: u64,
  /// How long a chat service is waited for when it is asked of a room, in seconds.
  pub road_answer_seconds: u64,
  /// How long a chat service that did not answer is asked of no room, in seconds.
  pub road_silent_seconds: u64,
  /// How long the agency's list of agents is kept, in seconds.
  pub agents_seconds: u64,
  /// How long the account a chat service's person is linked to is kept, in seconds.
  pub link_seconds: u64,
  /// How long the sender a person's messenger account attaches as is taken as linked, in seconds.
  pub attached_seconds: u64,
}

crate::part!(pub KEPT: Kept = "kept.toml");
