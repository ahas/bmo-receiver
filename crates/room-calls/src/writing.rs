//! The writing systems words stand in, told by the Unicode script of their letters.

use icu_locale::{Locale, LocaleExpander, subtags};
use unicode_script::{Script, UnicodeScript};

/// The writing a letter belongs to, the kana and Bopomofo counted with the Han characters they are mixed with;
/// none for what is no letter of one writing.
pub fn writing(character: char) -> Option<Script> {
  if !character.is_alphabetic() {
    return None;
  }

  match character.script() {
    Script::Common | Script::Inherited => None,
    Script::Hiragana | Script::Katakana | Script::Bopomofo => Some(Script::Han),
    script => Some(script),
  }
}

/// The writing other than Latin that most of those letters of `text` stand in; none where it has no such letter.
pub fn main_writing(text: &str) -> Option<Script> {
  let mut counts: Vec<(Script, usize)> = vec![];

  for script in text.chars().filter_map(writing).filter(|script| *script != Script::Latin) {
    match counts.iter_mut().find(|(counted, _)| *counted == script) {
      Some((_, count)) => *count += 1,
      None => counts.push((script, 1)),
    }
  }

  counts.into_iter().max_by_key(|(_, count)| *count).map(|(script, _)| script)
}

/// The writing the language `code` is written in, none where the code names no language.
pub fn script_of(code: &str) -> Option<subtags::Script> {
  let mut locale = code.parse::<Locale>().ok()?;

  LocaleExpander::new_extended().maximize(&mut locale.id);
  locale.id.script
}

/// Whether the letters of `text` are those the language `code` is written in: for a language of the Latin script
/// every letter, for another most of them. Letters alone cannot tell two languages of one script apart.
pub fn written_in(code: &str, text: &str) -> bool {
  let Some(script) = script_of(code) else {
    return false;
  };
  let kana = || text.chars().any(|one| matches!(one.script(), Script::Hiragana | Script::Katakana));
  // ISO 15924 gives a writing that mixes scripts one code of its own.
  let own = match script.as_str() {
    "Kore" => Script::Hangul,
    "Jpan" if kana() => Script::Han,
    "Hans" | "Hant" if !kana() => Script::Han,
    "Jpan" | "Hans" | "Hant" => return false,
    short => match Script::from_short_name(short) {
      Some(script) => script,
      None => return false,
    },
  };
  let letters: Vec<Script> = text.chars().filter_map(writing).collect();
  let owned = letters.iter().filter(|letter| **letter == own).count();

  if own == Script::Latin {
    owned > 0 && owned == letters.len()
  } else {
    owned * 2 > letters.len()
  }
}
