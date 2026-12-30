//! Which notification sounds a voice note is heard with, and where.

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alerts {
  /// The most sounds one voice note is heard with.
  pub most_sounds: usize,
  /// The least time between two sounds, in milliseconds.
  pub gap_ms: u64,
}

crate::part!(pub ALERTS: Alerts = "alerts.toml");
