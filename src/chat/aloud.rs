//! The words a text is said in (docs/voiced-notices.md, 「The words a text is said in」): a text written for the eye
//! asked of the agency's narrator in the writing rules of the `speak` and `brief` manual, and any words the engine
//! could not read asked once more.

use futures_util::future::join_all;
use receiver_policy::fill_marks;
use receiver_policy::scripts::{SCRIPTS, holds_any};
use receiver_policy::voice_briefing::VOICE_BRIEFING;
use receiver_ports::http::PortFailure;
use receiver_ports::speech::{Conversion, NewConversion, SpeechEngine};
use room_calls::output_language::{Language, foreign};

use super::briefing::cut;
use super::output_language::spoken_code;
use crate::accounts::{Concerned, concerned_with};
use crate::receiver::Receiver;

const MANUAL: &str = include_str!("../../tools/send/aloud.md");

const RULES_HEADING: &str = "## How words are said aloud\n";

/// The most characters of a text one narration takes.
pub const PART: usize = 1_200;

// The code the engine refuses a line with that it says only from written-out words.
const SPOKEN_NEEDED: &str = "spoken-needed";

/// A text on its way to the voice.
#[derive(Debug, Clone, Copy)]
pub struct Unsaid<'a> {
  /// The agent whose line it is.
  pub agent: &'a str,
  pub text: &'a str,
  /// The language it is said in; its own where none holds it.
  pub language: Option<Language>,
  /// Whether its words are already sentences said aloud, so only unread words are asked of the narrator.
  pub spoken: bool,
  /// The voice that says it.
  pub voice: &'a str,
}

/// The writing rules of the manual, as the narrator is handed them.
pub fn rules() -> &'static str {
  let from = MANUAL.split_once(RULES_HEADING).map_or("", |(_, from)| from);

  from.split_once("\n## ").map_or(from, |(rules, _)| rules).trim()
}

/// The words of a converted line the voice cannot read: those holding a letter, and in Korean those holding a
/// figure, which an English voice says as written.
pub fn unread(conversion: &Conversion) -> Vec<&str> {
  let korean = conversion.language.starts_with(Language::Korean.code());

  conversion
    .left
    .iter()
    .map(|left| left.written.as_str())
    .filter(|word| word.chars().any(char::is_alphabetic) || (korean && word.chars().any(char::is_numeric)))
    .collect()
}

/// The words a text came to, and whether every part of it was worded, so they are worth keeping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worded {
  pub text: String,
  pub whole: bool,
}

/// The text the engine is to be handed for `unsaid`, part by part; a part no answer came for within the bound
/// stands as it was written.
pub async fn worded(receiver: &Receiver, engine: &dyn SpeechEngine, unsaid: Unsaid<'_>) -> Worded {
  let owner = match concerned_with(receiver, unsaid.agent).await {
    Concerned::Account(account) => Some(account),
    Concerned::Administrator => None,
  };
  let parts = cut(unsaid.text, PART);
  let mut said: Vec<String> = parts.iter().map(|part| (*part).to_owned()).collect();
  let work = join_all(
    said
      .iter_mut()
      .filter(|part| !part.trim().is_empty())
      .map(|part| word(receiver, engine, unsaid, owner, part)),
  );

  let whole = match tokio::time::timeout(receiver.aloud_within(), work).await {
    Ok(parts) => parts.into_iter().all(|whole| whole),
    Err(_) => {
      eprintln!("a line of {} is said as far as it was worded: the bound passed", unsaid.agent);
      false
    }
  };

  Worded {
    text: said.concat(),
    whole,
  }
}

// One part worded in place; whether it was.
async fn word(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  unsaid: Unsaid<'_>,
  owner: Option<i64>,
  part: &mut String,
) -> bool {
  if !unsaid.spoken && !narrate(receiver, unsaid, owner, (rules(), ""), part).await {
    return false;
  }

  let asked = NewConversion {
    text: part.trim().to_owned(),
    spoken: None,
    laughs: None,
    cries: None,
    language: spoken_code(unsaid.language, part),
    voice_name: Some(unsaid.voice.to_owned()),
  };
  let (mend, may_go) = match engine.convert(&asked).await {
    Ok(conversion) => {
      let words = unread(&conversion);

      if words.is_empty() {
        return true;
      }

      let named = words.join(", ");

      (fill_marks(&VOICE_BRIEFING.unread_note, &[("words", &named)]), named)
    }
    Err(PortFailure::Answered {
      answer: Some(refused),
      ..
    }) if refused.code == SPOKEN_NEEDED => {
      (fill_marks(&VOICE_BRIEFING.refused_note, &[("why", &refused.error)]), refused.error)
    }
    Err(why) => {
      eprintln!("a line of {} goes on unchecked by the voice engine: {why}", unsaid.agent);
      return false;
    }
  };

  let note = format!("{}\n\n{mend}", rules());

  narrate(receiver, unsaid, owner, (&note, &may_go), part).await
}

// The part replaced by the narrator's answer, the white space around it kept; whether it was. `may_go` holds the
// words the narrator was asked to write out, whose figures the answer may drop.
async fn narrate(
  receiver: &Receiver,
  unsaid: Unsaid<'_>,
  owner: Option<i64>,
  (note, may_go): (&str, &str),
  part: &mut String,
) -> bool {
  let language = unsaid.language.map_or("the language the text is written in", Language::name);
  let text = part.trim();
  let answer = match receiver.units().agency.aloud(language, text, note, owner).await {
    Ok(answer) => answer,
    Err(why) => {
      eprintln!("a line of {} is not worded for the ear: {why}", unsaid.agent);
      return false;
    }
  };
  let answer = answer.trim();

  if answer.is_empty() || !same_language(unsaid.language, text, answer) {
    eprintln!(
      "a line of {} is not worded for the ear: the answer is empty or in another language",
      unsaid.agent
    );
    return false;
  }

  if !figures_stand(text, answer, may_go) {
    eprintln!(
      "a line of {} is not worded for the ear: the answer's figures are not the text's",
      unsaid.agent
    );
    return false;
  }

  let lead = part.len() - part.trim_start().len();
  let tail = part.trim_end().len();
  *part = format!("{}{answer}{}", &part[..lead], &part[tail..]);

  true
}

// Whether an answer stands in the language held, or, where none is, holds Hangul just where its text does.
fn same_language(held: Option<Language>, text: &str, answer: &str) -> bool {
  let hangul = |words: &str| words.chars().any(|one| holds_any(&SCRIPTS.hangul_letters, one));

  match held {
    Some(held) => foreign(held, answer, &[]).is_none(),
    None => hangul(text) == hangul(answer),
  }
}

// Whether the answer adds no figure to the text and drops none but those of `may_go`. Numbers, item numbers and
// dates are compared as their runs of digits.
fn figures_stand(text: &str, answer: &str, may_go: &str) -> bool {
  let mut gone = figures(text);

  for figure in figures(answer) {
    let Some(at) = gone.iter().position(|one| *one == figure) else {
      return false;
    };

    gone.swap_remove(at);
  }

  let mut may_go = figures(may_go);

  gone
    .into_iter()
    .all(|figure| may_go.iter().position(|one| *one == figure).map(|at| may_go.swap_remove(at)).is_some())
}

// The digit runs of a text, thousands parted by commas read as one; a web address is said as what it opens and a
// list's own numbering as the order, so neither holds a figure.
fn figures(text: &str) -> Vec<String> {
  let mut found = vec![];

  for line in text.lines() {
    let line = line.trim_start();
    let unnumbered = line.trim_start_matches(|one: char| one.is_ascii_digit());
    let line = match unnumbered.strip_prefix(". ").or_else(|| unnumbered.strip_prefix(") ")) {
      Some(item) if unnumbered.len() < line.len() => item,
      _ => line,
    };

    for word in line.split_whitespace().filter(|word| !word.contains("://")) {
      let mut run = String::new();
      let mut marks = word.chars().peekable();

      while let Some(mark) = marks.next() {
        if mark.is_ascii_digit() {
          run.push(mark);
        } else if mark == ',' && !run.is_empty() && marks.peek().is_some_and(char::is_ascii_digit) {
          continue;
        } else if !run.is_empty() {
          found.push(std::mem::take(&mut run));
        }
      }

      if !run.is_empty() {
        found.push(run);
      }
    }
  }

  found
}
