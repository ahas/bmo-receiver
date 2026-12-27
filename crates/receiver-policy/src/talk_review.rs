//! The look back over a live talk (docs/messages.md, 「Looking back over a talk」): when it is taken, how much it
//! reads and what the agent is told.

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TalkReview {
  pub after_ms: i64,
  pub stale_ms: i64,
  pub every_ms: u64,
  pub late_ms: i64,
  pub tail_ms: i64,
  pub lines_most: usize,
  pub publisher: String,
  pub line: String,
}

crate::part!(pub TALK_REVIEW: TalkReview = "talk-review.toml");
