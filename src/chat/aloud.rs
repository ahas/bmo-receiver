//! The words a text is said in (docs/voiced-notices.md, 「The words a text is said in」): a text written for the eye
//! asked of the agency's narrator in the writing rules of the `speak` and `brief` manual with the letters the engine
//! cannot read named, and asked once more where the answer still cannot stand. No answer is kept whose figures are
//! not the text's.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::future::join_all;
use pulldown_cmark::{Event, Parser, Tag};
use receiver_policy::fill_marks;
use receiver_policy::scripts::{SCRIPTS, holds_any};
use receiver_policy::voice_briefing::VOICE_BRIEFING;
use receiver_ports::http::PortFailure;
use receiver_ports::speech::{Conversion, LeftWord, NewConversion, SpeechEngine};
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
  unreadable(conversion).map(|left| left.written.as_str()).collect()
}

fn unreadable(conversion: &Conversion) -> impl Iterator<Item = &LeftWord> {
  let korean = conversion.language.starts_with(Language::Korean.code());
  let foreign_letter =
    move |one: char| one.is_alphabetic() && !(korean && holds_any(&SCRIPTS.hangul_letters, one));

  conversion
    .left
    .iter()
    .filter(move |left| left.written.chars().any(|one| foreign_letter(one) || (korean && one.is_numeric())))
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
  Read(Vec<LeftWord>),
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
    Ok(conversion) => Reading::Read(unreadable(&conversion).cloned().collect()),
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
// Every answer is held to the text as written, never to an earlier answer.
async fn word(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  unsaid: Unsaid<'_>,
  owner: Option<i64>,
  written: &str,
  (draft, at): (&Draft, usize),
) -> bool {
  // Words already said aloud are not held to the shape of their item numbers.
  let numbered = if unsaid.spoken { vec![] } else { items(written) };
  let (mend, left) = match read(engine, unsaid, written).await {
    Reading::Read(left) => {
      let note = if unsaid.spoken {
        &VOICE_BRIEFING.unread_note
      } else {
        &VOICE_BRIEFING.first_unread_note
      };
      let mend = mending(written, &numbered, &left, note);

      if mend.is_none() && unsaid.spoken {
        return true;
      }

      (mend, left)
    }
    Reading::Refused(why) => {
      return spelled(receiver, engine, unsaid, owner, written, &why, (draft, at)).await;
    }
    Reading::Unchecked if unsaid.spoken => return false,
    Reading::Unchecked => (None, vec![]),
  };
  let note = noted(&[Some(&VOICE_BRIEFING.figures_note), mend.as_ref()]);
  let Some(answer) = narrate(receiver, unsaid, owner, written, &note).await else {
    return false;
  };
  let off = strayed(written, &answer, &numbered, &left);

  if !off.is_nothing() {
    let can_stand = off.figures.is_empty();

    if can_stand {
      draft.put(at, &answer);
    }

    let changed = [off.figures, off.items].concat().join(", ");
    let changed = fill_marks(&VOICE_BRIEFING.changed_note, &[("words", &changed)]);
    let again = narrate(receiver, unsaid, owner, written, &format!("{note}\n\n{changed}"))
      .await
      .filter(|again| strayed(written, again, &numbered, &left).figures.is_empty());

    if let Some(again) = &again {
      draft.put(at, again);
    } else if !can_stand {
      eprintln!(
        "a line of {} is not worded for the ear: the answer's figures are not the text's",
        unsaid.agent
      );
      return false;
    }

    return true;
  }

  draft.put(at, &answer);

  let (mend, answer_stands) = match read(engine, unsaid, &answer).await {
    Reading::Read(unread) => {
      // A figure left in digits is the engine's to read; only letters are asked again.
      let letters: Vec<LeftWord> = unread.into_iter().filter(|word| word.readings.is_empty()).collect();
      let Some(mend) = mending(&answer, &numbered, &letters, &VOICE_BRIEFING.unread_note) else {
        return true;
      };

      (noted(&[Some(&VOICE_BRIEFING.figures_note), Some(&mend)]), true)
    }
    Reading::Refused(why) => {
      (noted(&[Some(&fill_marks(&VOICE_BRIEFING.refused_note, &[("why", &why)]))]), false)
    }
    Reading::Unchecked => return false,
  };
  let again = narrate(receiver, unsaid, owner, &answer, &mend)
    .await
    .filter(|again| strayed(written, again, &numbered, &left).is_nothing());

  match again {
    Some(again) => {
      draft.put(at, &again);
      true
    }
    None => answer_stands,
  }
}

// A part in a language the engine has no reading rules for, whose figures are spelled out: the answer is read back
// into digits by the narrator and put in the draft only where those are the text's.
async fn spelled(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  unsaid: Unsaid<'_>,
  owner: Option<i64>,
  written: &str,
  why: &str,
  (draft, at): (&Draft, usize),
) -> bool {
  let note = if unsaid.spoken {
    &VOICE_BRIEFING.refused_note
  } else {
    &VOICE_BRIEFING.first_refused_note
  };
  let note = noted(&[Some(&fill_marks(note, &[("why", why)]))]);
  let Some(mut answer) = narrate(receiver, unsaid, owner, written, &note).await else {
    return false;
  };
  let mut taken = read(engine, unsaid, &answer).await;

  if let Reading::Refused(why) = &taken {
    let mend = noted(&[Some(&fill_marks(&VOICE_BRIEFING.refused_note, &[("why", why)]))]);

    if let Some(again) = narrate(receiver, unsaid, owner, &answer, &mend).await {
      taken = read(engine, unsaid, &again).await;
      answer = again;
    }
  }

  let Some(back) = narrate(receiver, unsaid, owner, &answer, &VOICE_BRIEFING.read_back_note).await else {
    return false;
  };

  if !strayed(written, &back, &[], &[]).figures.is_empty() {
    eprintln!(
      "a line of {} is not worded for the ear: the answer reads back to other figures",
      unsaid.agent
    );
    return false;
  }

  draft.put(at, &answer);

  matches!(taken, Reading::Read(_))
}

// The writing rules, with what is to be said after them.
fn noted(more: &[Option<&String>]) -> String {
  more.iter().flatten().fold(rules().to_owned(), |note, more| format!("{note}\n\n{more}"))
}

// What the narrator is told of the words of a text the voice cannot read, `note` wording those named by their
// letters; none where there is nothing to name. Item numbers stay as written.
fn mending(text: &str, numbered: &[String], left: &[LeftWord], note: &str) -> Option<String> {
  let rest = numbered.iter().fold(text.to_owned(), |rest, item| rest.replace(item, " "));
  let (mut letters, mut readings) = (vec![], vec![]);

  for word in left.iter().filter(|word| rest.contains(word.written.as_str())) {
    let (named, into) = if word.readings.is_empty() {
      (shaped(&word.written), &mut letters)
    } else {
      (vec![format!("{} ({})", word.written, word.readings.join(" / "))], &mut readings)
    };

    for named in named {
      if !into.contains(&named) {
        into.push(named);
      }
    }
  }

  let told: Vec<String> = [(note, letters), (&VOICE_BRIEFING.readings_note, readings)]
    .into_iter()
    .filter(|(_, words)| !words.is_empty())
    .map(|(note, words)| fill_marks(note, &[("words", &words.join(", "))]))
    .collect();

  (!told.is_empty()).then(|| told.join("\n\n"))
}

// How a word the voice cannot read is named: each run of it that holds letters, by those alone, or among figures by
// the shape it is to take, its figures kept. Nothing of an address, code or an item number.
fn shaped(word: &str) -> Vec<String> {
  if word.contains("://") || word.contains(['`', '#']) {
    return vec![];
  }

  let letter = |one: char| one.is_alphabetic() && !holds_any(&SCRIPTS.hangul_letters, one);

  word
    .split(|one: char| !(letter(one) || one.is_numeric() || "._-,".contains(one)))
    .filter(|run| run.contains(letter))
    .map(|run| shape_of(run.trim_matches(|one: char| "._-,".contains(one)), letter))
    .collect()
}

fn shape_of(run: &str, letter: impl Fn(char) -> bool) -> String {
  if !run.contains(|one: char| one.is_numeric()) {
    return run.to_owned();
  }

  let mut shape = String::new();
  let mut rest = run;

  while let Some(first) = rest.chars().next() {
    let letters = letter(first);
    let end = rest.find(|one: char| letter(one) != letters).unwrap_or(rest.len());
    let (piece, after) = rest.split_at(end);

    if shape.ends_with('>') && (letters || first.is_numeric()) {
      shape.push(' ');
    }

    if letters {
      shape.push_str(&fill_marks(&VOICE_BRIEFING.sounded_letters, &[("letters", piece)]));
    } else {
      shape.push_str(piece);
    }

    rest = after;
  }

  fill_marks(&VOICE_BRIEFING.shaped_word, &[("word", run), ("shape", &shape)])
}

// A word that is plainly a file path: one from a root or a folder, or one of several folders. A single slash, as in
// `A100/H100` or `40MB/s`, keeps its figures held.
fn is_path(word: &str) -> bool {
  let word = word.trim_start_matches(['(', '[', '"', '\'']);

  ["/", "~/", "./", "../"].iter().any(|start| word.starts_with(start))
    || (word.starts_with(|one: char| one.is_ascii_alphabetic()) && word.matches('/').count() > 1)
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

// A figure of an address, code or a path may be dropped, and one the engine reads two ways may stand as one of
// those readings.
fn strayed(text: &str, answer: &str, numbered: &[String], left: &[LeftWord]) -> Strayed {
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

  let mut spoken = Spoken::new(answer);
  let mut two_ways: Vec<(Vec<String>, &[String])> = left
    .iter()
    .filter(|word| !word.readings.is_empty())
    .map(|word| (digits(&word.written), word.readings.as_slice()))
    .collect();
  let readings: HashSet<&str> =
    two_ways.iter().flat_map(|(_, readings)| readings.iter()).map(String::as_str).collect();

  // A reading the text already says in words of its own covers no figure.
  for reading in readings {
    let mut own = Spoken::new(text);

    while own.take(reading) && spoken.take(reading) {}
  }

  let mut changed: Vec<String> = held
    .into_iter()
    .filter(|figure| !figure.free)
    .filter(|figure| {
      let said = two_ways.iter().position(|(digits, readings)| {
        digits.first() == Some(&figure.digits) && readings.iter().any(|reading| spoken.take(reading))
      });

      said.map(|at| two_ways.remove(at)).is_none()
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

// An answer's words run together, a reading found in them only from the start of a word, and only once.
struct Spoken {
  joined: String,
  starts: Vec<usize>,
}

impl Spoken {
  fn new(answer: &str) -> Self {
    let mut joined = String::new();
    let mut starts = vec![];

    for word in answer.split_whitespace() {
      let marks = word.len() - word.trim_start_matches(|one: char| !one.is_alphanumeric()).len();

      starts.push(joined.len() + marks);
      joined.push_str(word);
    }

    Self { joined, starts }
  }

  fn take(&mut self, reading: &str) -> bool {
    let at = self.starts.iter().position(|&start| self.joined[start..].starts_with(reading));

    at.map(|at| self.starts.remove(at)).is_some()
  }
}

// A run of digits, its leading zeros taken off, in the word it is written in; `free` where an answer may leave it
// out.
struct Figure<'a> {
  digits: String,
  written: &'a str,
  free: bool,
}

// Where the code of a text stands, spans and blocks.
fn code(text: &str) -> Vec<Range<usize>> {
  Parser::new(text)
    .into_offset_iter()
    .filter(|(event, _)| matches!(event, Event::Code(_) | Event::Start(Tag::CodeBlock(_))))
    .map(|(_, range)| range)
    .collect()
}

// The figures of a text, thousands parted by commas read as one. A list's own numbering is said as the order, so
// it holds none; the digits of an address, code or a path are free.
fn figures(text: &str) -> Vec<Figure<'_>> {
  let code = code(text);
  let mut found = vec![];

  for line in text.lines() {
    let line = line.trim_start();
    let unnumbered = line.trim_start_matches(|one: char| one.is_ascii_digit());
    let line = match unnumbered.strip_prefix(". ").or_else(|| unnumbered.strip_prefix(") ")) {
      Some(item) if unnumbered.len() < line.len() => item,
      _ => line,
    };

    for written in words(line) {
      let start = written.as_ptr().addr() - text.as_ptr().addr();
      let coded = code.iter().any(|range| range.start < start + written.len() && start < range.end);
      let free = coded || written.contains("://") || is_path(written);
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
        let run = run.trim_end_matches('.');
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
