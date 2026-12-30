//! The words read in a deployment's languages: none without settings, the packs named, a deployment's own tables
//! over them, and the settings written for a deployment that has none.

use bmo_receiver::words::{Adopted, Words, adopt};

#[test]
fn with_no_pack_on_only_what_every_language_says_is_read() {
  let words = Words::read(std::path::Path::new("tests/no-such-words.toml")).unwrap();

  assert_eq!(words.commands.phrases.mute, ["member:mute"]);
  assert_eq!(words.commands.polite_tails, [".", "!"]);
  assert_eq!(words.commands.option_suffixes, Vec::<String>::new());
  assert_eq!((words.closings.as_str(), words.agreements.len()), ("", 0));
  assert!(!words.claims("I replied to it."));
}

#[test]
fn a_pack_named_adds_its_words_and_a_deployments_table_replaces_each_key_it_names() {
  let shipped = Words::parse(r#"packs = ["en"]"#).unwrap();

  assert!(shipped.claims("I replied to it.") && shipped.agreements.contains(&"mhm".to_owned()));

  let own = Words::parse(
    r#"
packs = ["en"]

[en]
agreements = ["aye"]

[tlh]
claim = "jIjang"

[tlh.phrases]
mute = ["tam"]
"#,
  )
  .unwrap();

  assert_eq!(own.agreements, ["aye"]);
  assert_eq!(own.commands.phrases.mute, ["member:mute", "tam"]);
  assert!(own.claims("I replied to it.") && own.claims("jIjang"));
}

#[test]
fn every_pack_the_release_carries_reads() {
  let words = Words::parse(r#"packs = ["en", "ja", "ko", "zh-CN"]"#).unwrap();

  // A language's own endings are tried before the marks every language ends on.
  assert_eq!(words.commands.polite_tails.last().map(String::as_str), Some("!"));
  assert!(words.commands.phrases.mute.len() > 1);
}

#[test]
fn a_file_that_cannot_be_read_as_meant_is_refused() {
  for wrong in [
    r#"packs = ["xx"]"#,
    "[en]\nagreement = []",
    "[en]\nclaim = \"(\"",
    "[en]\npolite_tails = [\"\"]",
    "pack = []",
  ] {
    assert!(Words::parse(wrong).is_err(), "{wrong}");
  }
}

#[test]
fn settings_are_written_once_with_every_pack_where_the_receiver_was_in_use() {
  let data = tempfile::tempdir().unwrap();
  let release = tempfile::tempdir().unwrap();
  let used = data.path().join("used/words.toml");

  assert_eq!(adopt(&used, release.path()).unwrap(), Adopted::EveryPack);
  assert!(!Words::read(&used).unwrap().closings.is_empty());
  assert_eq!(adopt(&used, &data.path().join("none")).unwrap(), Adopted::Kept);
  assert!(!Words::read(&used).unwrap().agreements.is_empty());

  let new = data.path().join("new/words.toml");

  assert_eq!(adopt(&new, &data.path().join("none")).unwrap(), Adopted::NoPack);
  assert!(Words::read(&new).unwrap().agreements.is_empty());
}
