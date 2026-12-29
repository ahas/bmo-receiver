//! The words a text is said in (docs/voiced-notices.md, 「The words a text is said in」): a text written for the eye
//! asked of the agency's narrator in the writing rules of the `speak` and `brief` manual with the words the engine
//! cannot read named, and asked once more where the answer still cannot stand.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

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
/// figure or a letter that is not Hangul, since an English voice says a figure as written.
pub fn unread(conversion: &Conversion) -> Vec<&str> {
  let korean = conversion.language.starts_with(Language::Korean.code());
  let foreign_letter =
    |one: char| one.is_alphabetic() && !(korean && holds_any(&SCRIPTS.hangul_letters, one));

  conversion
    .left
    .iter()
    .map(|left| left.written.as_str())
    .filter(|word| word.chars().any(|one| foreign_letter(one) || (korean && one.is_numeric())))
    .collect()
}

/// The words a text has come to so far, part by part, which whoever stops waiting for the rest is answered with.
#[derive(Debug, Clone)]
pub struct Draft(Arc<Mutex<Vec<String>>>);

impl Draft {
  pub fn new(text: &str) -> Self {
    Self(Arc::new(Mutex::new(vec![text.to_owned()])))
  }

  pub fn text(&self) -> String {
    self.parts().concat()
  }

  fn parts(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
    self.0.lock().unwrap_or_else(PoisonError::into_inner)
  }

  // A part's words replaced, the white space around them kept.
  fn put(&self, at: usize, words: &str) {
    let part = &mut self.parts()[at];
    let lead = part.len() - part.trim_start().len();
    let tail = part.trim_end().len();
    *part = format!("{}{words}{}", &part[..lead], &part[tail..]);
  }
}

/// The text the engine is to be handed for `unsaid`, put into `draft` part by part; whether every part of it was
/// worded, so it is worth keeping. A part no answer came for within the bound of the work stands as it was written.
pub async fn worded(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  unsaid: Unsaid<'_>,
  draft: &Draft,
) -> bool {
  let owner = match concerned_with(receiver, unsaid.agent).await {
    Concerned::Account(account) => Some(account),
    Concerned::Administrator => None,
  };
  let parts: Vec<String> = cut(unsaid.text, PART).into_iter().map(str::to_owned).collect();

  draft.parts().clone_from(&parts);

  let work = join_all(
    parts
      .iter()
      .enumerate()
      .filter(|(_, part)| !part.trim().is_empty())
      .map(|(at, part)| word(receiver, engine, unsaid, owner, part.trim(), (draft, at))),
  );

  match tokio::time::timeout(Duration::from_millis(VOICE_BRIEFING.aloud_made_within_ms), work).await {
    Ok(parts) => parts.into_iter().all(|whole| whole),
    Err(_) => {
      eprintln!("a line of {} is said as far as it was worded: the bound passed", unsaid.agent);
      false
    }
  }
}

// What the engine makes of a text before or after it is narrated.
enum Reading {
  Read(Vec<String>),
  Refused(String),
  Unchecked,
}

async fn read(engine: &dyn SpeechEngine, unsaid: Unsaid<'_>, text: &str) -> Reading {
  let asked = NewConversion {
    text: text.to_owned(),
    spoken: None,
    laughs: None,
    cries: None,
    language: spoken_code(unsaid.language, text),
    voice_name: Some(unsaid.voice.to_owned()),
  };

  match engine.convert(&asked).await {
    Ok(conversion) => Reading::Read(unread(&conversion).into_iter().map(str::to_owned).collect()),
    Err(PortFailure::Answered {
      answer: Some(refused),
      ..
    }) if refused.code == SPOKEN_NEEDED => Reading::Refused(refused.error),
    Err(why) => {
      eprintln!("a line of {} goes on unchecked by the voice engine: {why}", unsaid.agent);
      Reading::Unchecked
    }
  }
}

// One part worded into its place in the draft, in two askings of the narrator at the most; whether it was. An
// answer that can be said is put there at once, so it stands for whoever stops waiting during the second asking.
async fn word(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  unsaid: Unsaid<'_>,
  owner: Option<i64>,
  written: &str,
  (draft, at): (&Draft, usize),
) -> bool {
  let first = read(engine, unsaid, written).await;
  // Words already said aloud are not held to the shape of their item numbers.
  let numbered = if unsaid.spoken { vec![] } else { items(written) };
  let (mend, may_go) = match &first {
    Reading::Read(words) => {
      let named = outside(written, &numbered, words);

      if named.is_empty() {
        if unsaid.spoken {
          return true;
        }

        (None, vec![])
      } else {
        let note = if unsaid.spoken {
          &VOICE_BRIEFING.unread_note
        } else {
          &VOICE_BRIEFING.first_unread_note
        };

        (Some(fill_marks(note, &[("words", &named.join(", "))])), digits_of(written, &named))
      }
    }
    Reading::Refused(why) => {
      let note = if unsaid.spoken {
        &VOICE_BRIEFING.refused_note
      } else {
        &VOICE_BRIEFING.first_refused_note
      };
      let may_go = digits(why);

      (Some(fill_marks(note, &[("why", why)])), may_go)
    }
    Reading::Unchecked if unsaid.spoken => return false,
    Reading::Unchecked => (None, vec![]),
  };
  let note = noted(mend.as_deref());
  let Some(answer) = narrate(receiver, unsaid, owner, written, &note).await else {
    return false;
  };
  let off = strayed(written, &answer, &numbered, &may_go);

  if !off.is_nothing() {
    let can_stand = off.figures.is_empty();

    if can_stand {
      draft.put(at, &answer);
    }

    let changed = [off.figures, off.items].concat().join(", ");
    let changed = fill_marks(&VOICE_BRIEFING.changed_note, &[("words", &changed)]);
    let again = narrate(receiver, unsaid, owner, written, &format!("{note}\n\n{changed}"))
      .await
      .filter(|again| strayed(written, again, &numbered, &may_go).figures.is_empty());

    if let Some(again) = &again {
      draft.put(at, again);
    } else if !can_stand {
      eprintln!(
        "a line of {} is not worded for the ear: the answer's figures are not the text's",
        unsaid.agent
      );
      return false;
    }

    let kept = again.as_deref().unwrap_or(&answer);

    return !matches!(first, Reading::Refused(_))
      || !matches!(read(engine, unsaid, kept).await, Reading::Refused(_));
  }

  draft.put(at, &answer);

  let (mend, may_go, answer_stands) = match read(engine, unsaid, &answer).await {
    Reading::Read(words) => {
      let known: &[String] = match &first {
        Reading::Read(known) => known,
        Reading::Refused(_) | Reading::Unchecked => &[],
      };
      let new: Vec<String> = words.into_iter().filter(|word| !known.contains(word)).collect();
      let new = outside(&answer, &numbered, &new);

      if new.is_empty() {
        return true;
      }

      let mend = fill_marks(&VOICE_BRIEFING.unread_note, &[("words", &new.join(", "))]);

      (mend, digits_of(&answer, &new), true)
    }
    Reading::Refused(why) => {
      (fill_marks(&VOICE_BRIEFING.refused_note, &[("why", &why)]), digits(&why), false)
    }
    Reading::Unchecked => return false,
  };
  let again = narrate(receiver, unsaid, owner, &answer, &noted(Some(&mend)))
    .await
    .filter(|again| strayed(&answer, again, &numbered, &may_go).is_nothing());

  match again {
    Some(again) => {
      draft.put(at, &again);
      true
    }
    None => answer_stands,
  }
}

fn noted(mend: Option<&str>) -> String {
  match mend {
    Some(mend) => format!("{}\n\n{mend}", rules()),
    None => rules().to_owned(),
  }
}

// The narrator's answer on a text, where it gave one in the language held.
async fn narrate(
  receiver: &Receiver,
  unsaid: Unsaid<'_>,
  owner: Option<i64>,
  text: &str,
  note: &str,
) -> Option<String> {
  let language = unsaid.language.map_or("the language the text is written in", Language::name);
  let answer = match receiver.units().agency.aloud(language, text, note, owner).await {
    Ok(answer) => answer,
    Err(why) => {
      eprintln!("a line of {} is not worded for the ear: {why}", unsaid.agent);
      return None;
    }
  };
  let answer = answer.trim();

  if answer.is_empty() || !same_language(unsaid.language, text, answer) {
    eprintln!(
      "a line of {} is not worded for the ear: the answer is empty or in another language",
      unsaid.agent
    );
    return None;
  }

  Some(answer.to_owned())
}

// Whether an answer stands in the language held, or, where none is, holds Hangul just where its text does.
fn same_language(held: Option<Language>, text: &str, answer: &str) -> bool {
  let hangul = |words: &str| words.chars().any(|one| holds_any(&SCRIPTS.hangul_letters, one));

  match held {
    Some(held) => foreign(held, answer, &[]).is_none(),
    None => hangul(text) == hangul(answer),
  }
}

// The words the narrator is to be told of: those the text holds outside its item numbers, which stay as written.
fn outside(text: &str, numbered: &[String], words: &[String]) -> Vec<String> {
  let rest = numbered.iter().fold(text.to_owned(), |rest, item| rest.replace(item, " "));
  let mut named: Vec<String> = vec![];

  for word in words {
    if rest.contains(word.as_str()) && !named.contains(word) {
      named.push(word.clone());
    }
  }

  named
}

// The figures of the named words, once for every place the text holds one.
fn digits_of(text: &str, named: &[String]) -> Vec<String> {
  named.iter().flat_map(|word| text.matches(word.as_str()).flat_map(digits)).collect()
}

fn digits(text: &str) -> Vec<String> {
  figures(text).into_iter().map(|figure| figure.digits).collect()
}

// The words of a text, a link's label parted from its address.
fn words(text: &str) -> impl Iterator<Item = &str> {
  text.split_whitespace().flat_map(|word| word.split("]("))
}

// The item numbers of a text, each with the word joined to its `#`.
fn items(text: &str) -> Vec<String> {
  let mut found = vec![];

  for word in words(text).filter(|word| !word.contains("://")) {
    for (at, _) in word.match_indices('#') {
      let number: String = word[at + 1..].chars().take_while(char::is_ascii_digit).collect();

      if number.is_empty() {
        continue;
      }

      let named = word[..at].trim_end_matches(char::is_alphabetic).len();

      found.push(format!("{}#{number}", &word[named..at]));
    }
  }

  found
}

// Where an answer left its text: the figures dropped or added, and the item numbers not kept as written.
struct Strayed {
  figures: Vec<String>,
  items: Vec<String>,
}

impl Strayed {
  fn is_nothing(&self) -> bool {
    self.figures.is_empty() && self.items.is_empty()
  }
}

// Figures of `may_go` may be dropped, as may those a figure's own writing lets go.
fn strayed(text: &str, answer: &str, numbered: &[String], may_go: &[String]) -> Strayed {
  let mut held = figures(text);
  let mut added = vec![];

  held.sort_by_key(|figure| figure.free);

  for said in figures(answer).into_iter().filter(|figure| !figure.written.contains("://")) {
    match held.iter().position(|one| one.digits == said.digits) {
      Some(at) => {
        held.remove(at);
      }
      None => added.push(said.digits),
    }
  }

  let mut may_go = may_go.to_vec();
  let mut changed: Vec<String> = held
    .into_iter()
    .filter(|figure| !figure.free)
    .filter(|figure| {
      may_go
        .iter()
        .position(|one| *one == figure.digits)
        .map(|at| may_go.swap_remove(at))
        .is_none()
    })
    .map(|figure| figure.written.to_owned())
    .collect();

  changed.extend(added);

  let mut said = items(answer);
  let lost = numbered
    .iter()
    .filter(|item| said.iter().position(|one| one == *item).map(|at| said.swap_remove(at)).is_none())
    .cloned()
    .collect();

  Strayed {
    figures: changed,
    items: lost,
  }
}

// A run of digits, its leading zeros taken off, in the word it is written in; `free` where an answer may leave it
// out.
struct Figure<'a> {
  digits: String,
  written: &'a str,
  free: bool,
}

// The figures of a text, thousands parted by commas read as one. A list's own numbering is said as the order, so
// it holds none; the digits of a web address, and those written together with Latin letters, are free.
fn figures(text: &str) -> Vec<Figure<'_>> {
  let mut found = vec![];

  for line in text.lines() {
    let line = line.trim_start();
    let unnumbered = line.trim_start_matches(|one: char| one.is_ascii_digit());
    let line = match unnumbered.strip_prefix(". ").or_else(|| unnumbered.strip_prefix(") ")) {
      Some(item) if unnumbered.len() < line.len() => item,
      _ => line,
    };

    for written in words(line) {
      let address = written.contains("://");
      let mut joined = String::new();
      let mut marks = written.chars().peekable();

      while let Some(mark) = marks.next() {
        let parts_thousands = mark == ','
          && joined.ends_with(|one: char| one.is_ascii_digit())
          && marks.peek().is_some_and(char::is_ascii_digit);

        if !parts_thousands {
          joined.push(mark);
        }
      }

      for run in joined.split(|one: char| !one.is_ascii_alphanumeric() && one != '.') {
        let free = address || run.contains(|one: char| one.is_ascii_alphabetic());
        let decimal = run.matches('.').count() == 1;

        let groups = run.split(|one: char| !one.is_ascii_digit()).filter(|group| !group.is_empty());

        for (place, group) in groups.enumerate() {
          // The zeros that lead a fraction are part of its value.
          let digits = match group.trim_start_matches('0') {
            _ if decimal && place == 1 => group,
            "" => "0",
            trimmed => trimmed,
          };

          found.push(Figure {
            digits: digits.to_owned(),
            written,
            free,
          });
        }
      }
    }
  }

  found
}
