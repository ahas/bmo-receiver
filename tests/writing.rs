//! The writing systems a line's language is told by.

use room_calls::writing::{main_writing, written_in};

fn line(key: &str) -> String {
  let said: toml::Table =
    include_str!("fixtures/line-languages.toml").parse().expect("the fixture is TOML");

  said[key].as_str().expect("words").to_owned()
}

#[test]
fn a_language_is_named_only_for_words_written_in_its_letters() {
  let (done, mixed) = (line("done"), line("mixed"));
  let [japanese, chinese, russian] = ["japanese_done", "chinese_done", "russian_done"].map(line);

  for (code, text, written) in [
    ("de", "Alles ist fertig.", true),
    ("de", done.as_str(), false),
    ("ko", done.as_str(), true),
    ("ko", mixed.as_str(), false),
    ("ja", japanese.as_str(), true),
    ("zh-CN", japanese.as_str(), false),
    ("zh-CN", chinese.as_str(), true),
    ("ru", russian.as_str(), true),
    ("en", "12:30", false),
    ("und", "Alles ist fertig.", false),
  ] {
    assert_eq!(written_in(code, text), written, "{code}: {text}");
  }
}

#[test]
fn latin_names_do_not_change_what_writing_a_text_is_in() {
  assert_eq!(main_writing(&line("mixed")), main_writing(&line("plain")));
  assert_eq!(main_writing("Build finished."), None);
}
