//! The owner's setting commands read off the words typed (docs/rooms.md): a phrase of the packs' with the agent's
//! name in front of it and a polite ending after it, a number only after a mute, and the mode its own word.

use bmo_receiver::receiver::commands::{CommandKind, OwnerCommand, parse_owner_command};

use crate::integration::common::units::words;

fn addresses() -> Vec<String> {
  vec!["agent-a".to_owned(), "agent".to_owned()]
}

fn read(text: &str) -> Option<CommandKind> {
  parse(text).map(|command| command.kind)
}

fn parse(text: &str) -> Option<OwnerCommand> {
  parse_owner_command(text, &addresses(), &words().commands)
}

fn last(phrases: &[String]) -> &str {
  phrases.last().unwrap()
}

#[test]
fn a_phrase_is_read_with_the_agents_name_before_it_and_a_polite_ending_after_it() {
  let commands = words().commands;
  let (phrases, tails) = (&commands.phrases, &commands.polite_tails);

  assert_eq!(
    read(&format!("agent-a, {}{}", last(&phrases.photos_on), tails[4])),
    Some(CommandKind::PhotosOn)
  );
  assert_eq!(
    read(&format!("agent {}{}!", last(&phrases.unmute), tails[4])),
    Some(CommandKind::Unmute)
  );
  assert_eq!(read("notice:restart:off"), Some(CommandKind::NoticeRestartOff));
  assert_eq!(read("notice:rest:on"), Some(CommandKind::NoticeRestOn));
  assert_eq!(read("notice:rest:off"), Some(CommandKind::NoticeRestOff));
  assert_eq!(read(&format!("{}.", last(&phrases.photos_off))), Some(CommandKind::PhotosOff));
  assert_eq!(read(&format!("{} story{}", last(&phrases.photos_on), tails[0])), None);
}

#[test]
fn every_phrase_that_switches_photos_is_read() {
  let phrases = words().commands.phrases;

  for phrase in &phrases.photos_on {
    assert_eq!(read(phrase), Some(CommandKind::PhotosOn), "{phrase}");
  }
  for phrase in &phrases.photos_off {
    assert_eq!(read(phrase), Some(CommandKind::PhotosOff), "{phrase}");
  }
}

#[test]
fn the_longest_name_the_agent_is_called_by_is_left_off_first() {
  // Read with the shorter name alone, "agent-a" would leave "-a" in front of the phrase.
  assert_eq!(read("agent-a photos:on"), Some(CommandKind::PhotosOn));
  assert_eq!(parse_owner_command("agent-a photos:on", &["agent".to_owned()], &words().commands), None);
}

#[test]
fn only_a_mute_names_a_person_by_number() {
  let commands = words().commands;
  let mute = last(&commands.phrases.mute);

  assert_eq!(
    parse(&format!("{mute} 12345")),
    Some(OwnerCommand {
      kind: CommandKind::Mute,
      explicit_target_id: Some(12345),
    })
  );
  assert_eq!(parse("photos:on 12345"), None);
  assert_eq!(parse(mute).unwrap().explicit_target_id, None);
}
