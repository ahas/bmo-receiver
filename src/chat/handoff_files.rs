//! The handoff files the receiver's own lines name, handed over with the send that carries them
//! (docs/unified-bmo.md, 「Replacing the session」).

use std::collections::BTreeSet;

use super::handoff;
use crate::receiver::Receiver;

/// The handoff files of `agent`'s own folder that `words` name, sorted and each once, whether or not they stand
/// yet. `words` are the receiver's own lines alone, never what a person said.
pub fn named(receiver: &Receiver, agent: &str, words: Option<&str>) -> Vec<String> {
  let Some(words) = words else { return Vec::new() };
  let folder = format!("{}/", handoff::folder(receiver.data_root().path(), agent).display());
  let named: BTreeSet<String> = words
    .match_indices(&folder)
    .filter_map(|(at, _)| {
      let file = &words[at + folder.len()..];
      let rest = file.trim_start_matches(|one: char| one.is_ascii_digit());
      let after = rest.strip_prefix(".md")?;
      let whole = rest.len() < file.len() && after.chars().next().is_none_or(char::is_whitespace);

      whole.then(|| format!("{folder}{}.md", &file[..file.len() - rest.len()]))
    })
    .collect();

  named.into_iter().collect()
}
