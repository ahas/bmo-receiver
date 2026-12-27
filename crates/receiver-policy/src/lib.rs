//! The receiver's policy (docs/policy.md): its fixed numbers and words, one TOML file to a part under the
//! repository's `policy/`, compiled in here. Each part is read once, on first use, into its type.

use serde::de::DeserializeOwned;

pub mod alerts;
pub mod answer_reading;
pub mod brain_signals;
pub mod chat_health;
pub mod chat_round;
pub mod commands;
pub mod files;
pub mod fixed_lines;
pub mod handover;
pub mod keepalive;
pub mod kept;
pub mod open_files;
pub mod output_language;
pub mod owner_facts;
pub mod person_joins;
pub mod presence;
pub mod providers;
pub mod resends;
pub mod resident_run;
pub mod rest;
pub mod restart;
pub mod roads;
pub mod roles;
pub mod room_moves;
pub mod scripts;
pub mod talk;
pub mod talk_review;
pub mod tool_host;
pub mod voice_briefing;
pub mod wake;

pub use bmo_text::marks::fill_marks;

/// One part read from its file's text. A file that does not read as its type is a fault of the build, which the
/// crate's load test meets before anything runs on it.
pub fn read<T: DeserializeOwned>(file: &str, text: &str) -> T {
  toml::from_str(text)
    .unwrap_or_else(|error| panic!("the receiver's policy's {file} does not read: {error}"))
}

/// A part of the policy, compiled in from its file under the repository's `policy/` and read once on first use:
/// `crate::part!(pub WAKE: Wake = "wake.toml");`
macro_rules! part {
  ($vis:vis $name:ident: $type:ty = $file:literal) => {
    $vis static $name: std::sync::LazyLock<$type> = std::sync::LazyLock::new(|| {
      $crate::read($file, include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../policy/", $file)))
    });
  };
}

pub(crate) use part;
