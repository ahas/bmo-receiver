//! `spoken-words.toml`: the words of voice messages as they are read in writing.

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpokenWords {
  pub wait_seconds: u64,
  pub lines_per_request: usize,
  pub lines_per_ask: usize,
  pub context_before: i64,
  pub context_after: i64,
  pub context_clip: usize,
  pub changed_share: f64,
  pub instruction: String,
}

crate::part!(pub SPOKEN_WORDS: SpokenWords = "spoken-words.toml");
