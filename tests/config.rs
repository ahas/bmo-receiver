//! The configuration as the binary reads it (docs/boundary-api.md, 「Configuration」): where the brain answers,
//! named in the file or else read off the brain's own env file under the data root; and the platform mode, read off
//! its own file there.

use std::path::Path;
use std::sync::{Arc, Mutex};

use bmo_receiver::config::Config;
use bmo_receiver::platform_mode::PlatformMode;
use bmo_receiver::service_start::Standing;
use bmo_receiver::words::Words;
use receiver_ports::Peer;

use crate::integration::common::Scratch;

// A configuration whose data root is `data`, with `extra` after its units.
fn configured(data: &Path, extra: &str) -> Config {
  read(data, extra).unwrap()
}

fn read(data: &Path, extra: &str) -> Result<Config, String> {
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

  for peer in ["agency", "gate", "job", "web"] {
    lines.extend([format!("[{peer}]"), format!("base = {}", quoted("http://[::1]:9"))]);
  }

  lines.push(extra.to_owned());

  let folder = tempfile::tempdir().unwrap();
  let at = folder.path().join("settings.toml");

  std::fs::write(&at, lines.join("\n")).unwrap();

  Config::read(&at)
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
fn a_unit_is_called_under_the_receivers_key_and_with_no_credential_where_the_key_cannot_be_read() {
  let data = tempfile::tempdir().unwrap();
  let identity = data.path().join("env/identity");

  std::fs::create_dir_all(&identity).unwrap();
  std::fs::write(identity.join("receiver.token"), "receivers-key\n").unwrap();

  let config = configured(data.path(), "[brain]\nbase = \"http://[::1]:7\"\ntoken = \"brain-token\"");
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
    config.reaching(&peer("agency-token")),
    keyed_over("receivers-key", Some("agency-token")),
    "the key first, the unit's token held for the one retry"
  );
  assert_eq!(
    config.reaching(&peer("")),
    keyed_over("receivers-key", None),
    "a unit with no token has no old one to retry under"
  );
  assert!(
    config
      .peers()
      .iter()
      .any(|peer| peer.token == "receivers-key" && peer.old_token.is_some()),
    "the holders are reached as the units are"
  );

  std::fs::remove_file(identity.join("receiver.token")).unwrap();

  assert_eq!(
    config.reaching(&peer("agency-token")),
    peer(""),
    "a key that cannot be read leaves no credential, never the token"
  );
}

#[tokio::test]
async fn the_start_reads_the_agency_under_the_receivers_key() {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let identity = data.path().join("env/identity");

  std::fs::create_dir_all(&identity).unwrap();
  std::fs::write(identity.join("receiver.token"), "receivers-key\n").unwrap();

  let heard = Arc::<Mutex<Vec<(String, String)>>>::default();
  let seen = heard.clone();
  let agency = axum::Router::new().fallback(move |request: axum::extract::Request| {
    let bearer = request
      .headers()
      .get("authorization")
      .and_then(|value| value.to_str().ok())
      .unwrap_or_default()
      .to_owned();

    seen.lock().unwrap().push((request.uri().path().to_owned(), bearer));
    std::future::ready(axum::http::StatusCode::NOT_FOUND)
  });
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let base = format!("http://{}", listener.local_addr().unwrap());

  tokio::spawn(async move { axum::serve(listener, agency).await });

  let mut config = configured(data.path(), "");

  config.agency = Peer {
    base,
    token: "agency-token".to_owned(),
    old_token: None,
  };

  // The stand-in answers nothing the start can go on with; what it was asked under is what is read.
  let _ = Standing::stood(&config, scratch.db().clone()).await;

  let heard = heard.lock().unwrap().clone();

  assert_eq!(
    heard.first(),
    Some(&("/supervisors".to_owned(), "Bearer receivers-key".to_owned())),
    "the call names the agent is called by are read off: {heard:?}"
  );
}

/// The command of the declared deploy step `id`.
fn declared_step(id: &str) -> String {
  let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("testbed.toml")).unwrap();
  let declaration: toml::Table = toml::from_str(&text).unwrap();
  let steps = declaration["deploy"]["step"].as_array().unwrap();
  let step = steps.iter().find(|step| step["id"].as_str() == Some(id)).unwrap();

  step["command"].as_str().unwrap().to_owned()
}

#[test]
fn a_deployment_takes_the_retired_keys_out_once_and_keeps_the_file_as_it_stood() {
  let folder = tempfile::tempdir().unwrap();
  let release = folder.path().join("release");
  let held = folder.path().join("receiver.toml");
  let mut lines: Vec<String> = [
    "listen = \"[::1]:9\"",
    "token = \"t\"",
    "database = \"postgres://nowhere/receiver\"",
    "data_root = \"/nowhere\"",
    "owner = 42",
    "agent = \"agent-a\"",
    "sender_name = \"Agent A\"",
    "language = \"en\"",
  ]
  .map(str::to_owned)
  .to_vec();

  for peer in ["agency", "gate", "job", "web"] {
    lines.extend([format!("[{peer}]"), "base = \"http://[::1]:9\"".to_owned()]);
  }

  let kept = lines.join("\n") + "\n[roads]\n";
  let before = format!(
    "keyed = [\"agency\"]\n{}\n[warmer]\nbase = \"http://[::1]:9\"\n[voice]\nbase = \"http://[::1]:9\"\n[roads]\n",
    lines.join("\n")
  );

  std::fs::create_dir_all(release.join("bin")).unwrap();
  std::fs::write(&held, &before).unwrap();
  std::os::unix::fs::symlink(&held, release.join("settings.toml")).unwrap();
  std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_bmo-receiver"), release.join("bin/bmo-receiver")).unwrap();

  for _ in 0..2 {
    let ran = std::process::Command::new("sh")
      .args(["-c", &declared_step("retired-settings")])
      .current_dir(&release)
      .output()
      .unwrap();

    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
  }

  assert!(release.join("settings.toml").is_symlink(), "the link stays a link");
  assert_eq!(std::fs::read_to_string(&held).unwrap(), kept);
  assert_eq!(
    std::fs::read_to_string(held.with_extension(bmo_receiver::retired::KEPT)).unwrap(),
    before,
    "the release before this one reads the file as it stood"
  );
}

/// Runs the step `register-tools` in a home holding the named stand-ins, with `exits` for how they end.
fn registering(stands: &[&str], exits: &[(&str, &str)]) -> (tempfile::TempDir, std::process::Output) {
  let home = tempfile::tempdir().unwrap();

  for name in stands {
    let folder = home.path().join(format!(".local/share/{name}/deploy/bin"));
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/register-tools").join(name);

    std::fs::create_dir_all(&folder).unwrap();
    std::os::unix::fs::symlink(fixture, folder.join(name)).unwrap();
  }

  let ran = std::process::Command::new("sh")
    .args(["-c", &declared_step("register-tools")])
    .current_dir(home.path())
    .env("HOME", home.path())
    .env("BMO_DATA_DIR", home.path().join("data"))
    .env_remove("RECEIVER_ADDRESS")
    .env_remove("RECEIVER_TOKEN")
    .envs(exits.iter().copied())
    .output()
    .unwrap();

  (home, ran)
}

fn logged(home: &tempfile::TempDir, file: &str) -> Vec<String> {
  let text = std::fs::read_to_string(home.path().join(file)).unwrap_or_default();

  text.lines().map(str::to_owned).collect()
}

#[test]
fn a_machine_whose_tool_host_cannot_register_passes_and_tells_the_supervisor() {
  for (stands, exits) in [
    (&["bmo-testbed"][..], &[][..]),
    (&["bmo-pocket", "bmo-testbed"][..], &[("PROBE_EXIT", "2")][..]),
  ] {
    let (home, ran) = registering(stands, exits);

    assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
    assert!(logged(&home, "put.log").is_empty());
    assert_eq!(logged(&home, "notice.log"), ["notice receiver-tools-unregistered"]);

    let told: serde_json::Value =
      serde_json::from_str(&std::fs::read_to_string(home.path().join("notice.json")).unwrap()).unwrap();

    assert_eq!(told["repository"], "bmo-receiver");
    assert_eq!(told["tools"], serde_json::json!(["rooms", "send", "wait"]));
    assert!(!told["why"].as_str().unwrap().is_empty());
  }

  for (stands, exits) in [(&[][..], &[][..]), (&["bmo-testbed"][..], &[("NOTICE_EXIT", "1")][..])] {
    let (_home, ran) = registering(stands, exits);

    assert!(ran.status.success(), "a notice that cannot be given holds no deployment back");
  }
}

#[test]
fn a_tool_host_that_takes_the_options_registers_all_three_and_its_failure_fails_the_step() {
  let (home, ran) = registering(&["bmo-pocket", "bmo-testbed"], &[]);

  assert!(ran.status.success(), "{}", String::from_utf8_lossy(&ran.stderr));
  assert_eq!(
    logged(&home, "put.log"),
    [
      "put --service receiver --placed --allow room.tools tools/rooms/.placed",
      "put --service receiver --placed --allow room.tools --allow room.chat --allow room.send tools/send/.placed",
      "put --service receiver --placed --allow room.tools tools/wait/.placed",
    ]
  );
  assert!(logged(&home, "notice.log").is_empty());

  let (home, ran) = registering(&["bmo-pocket", "bmo-testbed"], &[("PUT_EXIT", "1")]);

  assert!(!ran.status.success());
  assert!(logged(&home, "notice.log").is_empty());
}

#[tokio::test]
async fn the_agents_the_file_names_for_the_sounds_are_heard_with_them_and_none_where_it_names_none() {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let plain = configured(data.path(), "");
  let named = Config {
    alert_agents: vec!["agent-a".to_owned()],
    ..plain.clone()
  };
  let heard = |config: &Config, agent: &str| {
    config.receiver(scratch.db().clone(), Words::default()).sounds_alerts_for(agent)
  };

  assert!(!heard(&plain, "agent-a"));
  assert!(heard(&named, "agent-a"));
  assert!(!heard(&named, "agent-b"));
}

#[tokio::test]
async fn a_limit_is_told_in_the_rooms_only_where_the_file_says_so() {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let plain = configured(data.path(), "");
  let named = Config {
    limit_told_in_rooms: true,
    ..plain.clone()
  };
  let told =
    |config: &Config| config.receiver(scratch.db().clone(), Words::default()).tells_limits_in_rooms();

  assert!(!told(&plain));
  assert!(told(&named));
}

#[tokio::test]
async fn first_words_are_asked_for_unless_the_file_turns_them_off() {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let plain = configured(data.path(), "");
  let off = Config {
    first_words: false,
    ..plain.clone()
  };
  let asked = |config: &Config| {
    config.receiver(scratch.db().clone(), Words::default()).first_words_within().is_some()
  };

  assert!(asked(&plain));
  assert!(!asked(&off));
}

#[test]
fn the_federation_address_names_the_server_and_an_empty_one_turns_it_off() {
  let data = tempfile::tempdir().unwrap();
  let named = |address: &str| {
    let table = format!("[federation]\naddress = \"{address}\"");

    configured(data.path(), &table).server_name().unwrap().map(|name| name.to_string())
  };

  assert_eq!(configured(data.path(), "").server_name(), Ok(None));
  assert_eq!(named(""), None);
  assert_eq!(named("https://console.example/bmo/").as_deref(), Some("console.example/bmo"));
  assert_eq!(named("http://console.example:8080/").as_deref(), Some("console.example:8080"));
}

#[test]
fn with_no_sound_section_no_stun_server_is_asked_and_one_that_is_no_address_is_refused() {
  let data = tempfile::tempdir().unwrap();
  let stun = |named: &str| format!("[sound]\nstun = \"{named}\"");

  assert_eq!(configured(data.path(), "").sound.stun_servers().count(), 0);
  let named = configured(data.path(), &stun("stun.example.net:3478, [::1]:3478"));
  assert_eq!(named.sound.stun_servers().count(), 2);

  for wrong in ["stun.example.net", "stun.example.net:0", "stun.example.net:3478/x", "http://stun:1"] {
    assert!(read(data.path(), &stun(wrong)).is_err(), "{wrong}");
  }

  // The socket is IPv4's, so no other address could be offered.
  for wrong in ["somewhere", "::1"] {
    assert!(read(data.path(), &format!("[sound]\naddress = \"{wrong}\"")).is_err(), "{wrong}");
  }
}
