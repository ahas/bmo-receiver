//! The configuration as the binary reads it (docs/boundary-api.md, 「Configuration」): where the brain answers,
//! named in the file or else read off the brain's own env file under the data root; and the platform mode, read off
//! its own file there.

use std::path::Path;

use bmo_receiver::config::Config;
use bmo_receiver::platform_mode::PlatformMode;
use receiver_ports::Peer;

// A configuration whose data root is `data`, with `extra` after its units.
fn configured(data: &Path, extra: &str) -> Config {
  let quoted = |text: &str| serde_json::json!(text).to_string();
  let mut lines = vec![
    format!("listen = {}", quoted("[::1]:9")),
    format!("token = {}", quoted("t")),
    format!("database = {}", quoted("postgres://nowhere/receiver")),
    format!("data_root = {}", quoted(&data.to_string_lossy())),
    "owner = 42".to_owned(),
    format!("agent = {}", quoted("agent-a")),
    format!("sender_name = {}", quoted("Agent A")),
    format!("language = {}", quoted("en")),
  ];

  for peer in ["agency", "gate", "job", "web", "warmer"] {
    lines.extend([format!("[{peer}]"), format!("base = {}", quoted("http://[::1]:9"))]);
  }

  lines.push(extra.to_owned());

  let folder = tempfile::tempdir().unwrap();
  let at = folder.path().join("settings.toml");

  std::fs::write(&at, lines.join("\n")).unwrap();

  Config::read(&at).unwrap()
}

#[test]
fn the_brain_is_the_one_the_file_names_else_the_one_its_env_file_names_else_none() {
  let data = tempfile::tempdir().unwrap();

  assert_eq!(configured(data.path(), "").brain(), None, "neither names it");

  std::fs::create_dir_all(data.path().join("env")).unwrap();
  std::fs::write(
    data.path().join("env/brain.env"),
    "BRAIN_ADDRESS=http://[::1]:7\nBRAIN_TOKEN=brain-token\n",
  )
  .unwrap();

  assert_eq!(
    configured(data.path(), "").brain(),
    Some(Peer {
      base: "http://[::1]:7".to_owned(),
      token: "brain-token".to_owned(),
      old_token: None,
    }),
    "the brain's own env file stands in"
  );
  assert_eq!(
    configured(data.path(), "[brain]\nbase = \"http://127.0.0.1:8\"\ntoken = \"named\"").brain(),
    Some(Peer {
      base: "http://127.0.0.1:8".to_owned(),
      token: "named".to_owned(),
      old_token: None,
    }),
    "the configuration's own stands over it"
  );

  std::fs::write(data.path().join("env/brain.env"), "BRAIN_TOKEN=brain-token\n").unwrap();

  assert_eq!(
    configured(data.path(), "").brain(),
    None,
    "an env file naming no address names no brain"
  );
}

#[test]
fn the_platform_mode_is_the_word_kept_under_the_data_root_and_console_mode_for_anything_else() {
  let data = tempfile::tempdir().unwrap();
  let config = configured(data.path(), "");
  let kept = data.path().join(bmo_receiver::platform_mode::FILE);

  assert_eq!(config.platform_mode(), PlatformMode::Console, "a missing file is console mode");

  std::fs::create_dir_all(kept.parent().unwrap()).unwrap();

  for (word, mode) in [
    ("standalone\n", PlatformMode::Standalone),
    (" console \n", PlatformMode::Console),
    ("", PlatformMode::Console),
    ("Standalone", PlatformMode::Console),
    ("open", PlatformMode::Console),
  ] {
    std::fs::write(&kept, word).unwrap();

    assert_eq!(config.platform_mode(), mode, "{word:?}");
  }
}

#[test]
fn a_unit_the_configuration_lists_as_keyed_is_called_under_the_receivers_key_and_every_other_under_its_token()
 {
  let data = tempfile::tempdir().unwrap();
  let identity = data.path().join("env/identity");

  std::fs::create_dir_all(&identity).unwrap();
  std::fs::write(identity.join("receiver.token"), "receivers-key\n").unwrap();

  let named = |name: &str, token: &str| format!("[{name}]\nbase = \"http://[::1]:7\"\ntoken = \"{token}\"");
  let config = configured(
    data.path(),
    &format!("{}\n{}", named("voice", "voice-token"), named("brain", "brain-token")),
  );
  let mut keyed = config.clone();

  keyed.keyed = vec!["agency".to_owned(), "brain".to_owned(), "roads.road-a".to_owned()];

  let peer = |token: &str| Peer {
    base: "http://[::1]:7".to_owned(),
    token: token.to_owned(),
    old_token: None,
  };
  let keyed_over = |key: &str, old: Option<&str>| Peer {
    old_token: old.map(str::to_owned),
    ..peer(key)
  };

  assert_eq!(
    keyed.reaching("agency", &peer("agency-token")),
    keyed_over("receivers-key", Some("agency-token")),
    "the key first, the unit's token held for the one retry"
  );
  assert_eq!(
    keyed.reaching("roads.road-a", &peer("road-token")),
    keyed_over("receivers-key", Some("road-token"))
  );
  assert_eq!(
    keyed.reaching("agency", &peer("")),
    keyed_over("receivers-key", None),
    "a unit with no token has no old one to retry under"
  );
  assert_eq!(keyed.reaching("gate", &peer("gate-token")), peer("gate-token"), "a unit not listed");
  assert_eq!(config.reaching("agency", &peer("agency-token")), peer("agency-token"), "nothing listed");
  assert!(
    keyed
      .peers()
      .iter()
      .any(|peer| peer.token == "receivers-key" && peer.old_token.is_some()),
    "the holders are reached as the units are"
  );

  std::fs::remove_file(identity.join("receiver.token")).unwrap();

  assert_eq!(
    keyed.reaching("agency", &peer("agency-token")),
    peer(""),
    "a key that cannot be read leaves no credential, never the token"
  );
}
