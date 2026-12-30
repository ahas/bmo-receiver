//! An answer's own sentences, with code and quotations set aside (docs/answer-checks.md).

use std::sync::LazyLock;

use regex::Regex;

use bmo_text::js::{chars, is_space};
use receiver_policy::scripts::SCRIPTS;

// What in an answer is not its own words: code, and anything quoted. A single-quoted span is read apart, since
// it does not count where a syllable stands right before it.
static NOT_OWN: LazyLock<Vec<Regex>> = LazyLock::new(|| {
  [
    r"(?s)```.*?(?:```|\z)",
    r"`[^`\n]*`",
    r"「[^」]*」",
    r"『[^』]*』",
    r#""[^"\n]*""#,
    r"“[^”\n]*”",
    r"‘[^’\n]*’",
  ]
  .iter()
  .map(|pattern| Regex::new(pattern).expect("a quotation pattern"))
  .collect()
});

// Where a sentence of the answer ends: after one of these, or at white space after one of the closing syllables.
const SENTENCE_ENDS: [char; 5] = ['.', '!', '?', '。', '\n'];

fn syllable(character: char) -> Option<u32> {
  let span = SCRIPTS.syllables;
  let code = u32::from(character).checked_sub(span.first)?;

  (code < span.count()).then_some(code)
}

fn is_syllable(character: char) -> bool {
  syllable(character).is_some()
}

// Single-quoted spans set aside, but for one that stands right after a syllable.
fn without_single_quotes(text: &str) -> String {
  let characters = chars(text);
  let mut kept = String::new();
  let mut at = 0;

  while at < characters.len() {
    let opens = characters[at] == '\'' && (at == 0 || !is_syllable(characters[at - 1]));
    let closes = opens
      .then(|| {
        characters[at + 1..]
          .iter()
          .position(|character| *character == '\'' || *character == '\n')
          .filter(|found| characters[at + 1 + found] == '\'')
      })
      .flatten();

    match closes {
      Some(found) => {
        kept.push(' ');
        at += found + 2;
      }
      None => {
        kept.push(characters[at]);
        at += 1;
      }
    }
  }

  kept
}

/// An answer's own words, sentence by sentence, with code and quotations set aside; `closings` are the syllables a
/// sentence also ends on where white space follows them.
pub fn own_sentences(text: &str, closings: &str) -> Vec<String> {
  let bare = NOT_OWN
    .iter()
    .fold(text.to_owned(), |rest, pattern| pattern.replace_all(&rest, " ").into_owned());
  let bare = without_single_quotes(&bare);
  let mut sentences = vec![];
  let mut sentence = String::new();
  let characters = chars(&bare);

  for (at, character) in characters.iter().copied().enumerate() {
    if is_space(character) && at > 0 && closings.contains(characters[at - 1]) {
      sentences.push(std::mem::take(&mut sentence));
    } else {
      sentence.push(character);

      // A mark at the very end splits nothing off: there is nothing after it.
      if SENTENCE_ENDS.contains(&character) && at + 1 < characters.len() {
        sentences.push(std::mem::take(&mut sentence));
      }
    }
  }

  sentences.push(sentence);

  sentences
}
