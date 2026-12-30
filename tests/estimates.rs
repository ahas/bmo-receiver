//! How long words are taken to sound, and where a name ends in any writing.

use bmo_receiver::chat::talk_floor::sounding;
use bmo_receiver::receiver::wake::agents::names_word;

fn line(key: &str) -> String {
  let said: toml::Table =
    include_str!("fixtures/line-languages.toml").parse().expect("the fixture is TOML");

  said[key].as_str().expect("words").to_owned()
}

#[test]
fn a_line_of_one_meaning_is_taken_to_sound_about_as_long_in_either_language() {
  let english = sounding("I finished the test run and sent you the result.").as_millis();
  let korean = sounding(&line("told")).as_millis();
  let japanese = sounding(&line("japanese_told")).as_millis();

  for other in [korean, japanese] {
    assert!(other * 10 >= english * 7 && other * 10 <= english * 13, "{other} against {english}");
  }
}

#[test]
fn a_name_ends_where_a_particle_or_another_writing_begins() {
  let [called, name_called, asked, shown, longer, short] =
    ["called", "name", "japanese_asked", "japanese_shown", "russian_longer", "russian_name"].map(line);

  for (text, name, named) in [
    (called.as_str(), name_called.as_str(), true),
    (asked.as_str(), "Mira", true),
    (shown.as_str(), "Mira", true),
    ("Miranda asked first", "Mira", false),
    (longer.as_str(), short.as_str(), false),
  ] {
    assert_eq!(names_word(text, name), named, "{name} in {text}");
  }
}
