//! The platform mode (docs/receiver.md, 「Who may do what」): whether the receiver judges permissions by the web
//! unit's relation store, as it does beside the web console, or judges none, as it does standing alone. The word is
//! kept under the data root and read once as the receiver starts; nothing else decides it.

use std::path::Path;

/// The file under the data root the platform mode is kept in, holding the bare word.
pub const FILE: &str = "env/platform-mode";

/// How the receiver judges permissions for its life.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlatformMode {
  /// No console stands: every relation check is allowed and no relation is written.
  Standalone,
  /// The web console stands: an act is allowed only where the relation store holds an explicit tuple for it.
  #[default]
  Console,
}

impl PlatformMode {
  /// The mode a word names, where it names one.
  pub fn of_word(word: &str) -> Option<Self> {
    match word.trim() {
      "standalone" => Some(Self::Standalone),
      "console" => Some(Self::Console),
      _ => None,
    }
  }

  /// The mode kept under the data root. A file missing, unreadable, empty or holding any other word is console
  /// mode, said on one line naming the file; standalone is never what a failure reads as.
  pub fn read(data_root: &Path) -> Self {
    let file = data_root.join(FILE);
    let why = match std::fs::read_to_string(&file) {
      Ok(text) => match Self::of_word(&text) {
        Some(mode) => return mode,
        None => format!("it holds {:?}, which names no platform mode", text.trim()),
      },
      Err(why) => why.to_string(),
    };

    println!(
      "bmo-receiver: {} was not read as a platform mode ({why}), so it judges as console mode",
      file.display()
    );

    Self::Console
  }

  /// Whether permissions are judged by the relation store, and its tuples written.
  pub fn judges(self) -> bool {
    self == Self::Console
  }
}
