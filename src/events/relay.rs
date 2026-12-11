//! Who drives the receiver's news: what a caller says of itself, flattened to one line, since it is the caller's
//! own unverified word.

// What a caller says of itself is cut to what one journal line can carry.
pub const WHO_LIMIT: usize = 60;

/// What a relay says about itself, flattened to one line, since it is the caller's own unverified word
/// and a newline in it would forge a record of its own. A caller that says nothing is `unnamed`.
pub fn relay_caller(said: Option<&str>) -> String {
  let flat = said.unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");

  if flat.is_empty() {
    "unnamed".to_owned()
  } else {
    flat.chars().take(WHO_LIMIT).collect()
  }
}
