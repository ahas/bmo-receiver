//! The words a text is said in (docs/voiced-notices.md, 「The words a text is said in」): a text written for the eye
//! asked of the agency's narrator in the writing rules of the `speak` and `brief` manual with the letters the engine
//! cannot read named, and asked once more where the answer still cannot stand. No answer is kept whose figures or
//! speech level are not the text's, and a part that can be said as written is not asked at all.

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
use receiver_ports::speech::{Closing, Conversion, LeftWord, NewConversion, SpeechEngine};
use room_calls::output_language::{Language, foreign};

use super::briefing::cut;
use super::output_language::spoken_code;
use super::speech_kept::{level_of, markup, speech_faults};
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

  let marked = markup(unsaid.text);
  let work = async {
    // The level is the whole text's; a text of one part reads it off that part.
    let level = if parts.len() > 1 {
      match read(engine, unsaid, unsaid.text).await {
        Reading::Read { closings, .. } => Some(level_of(&closings)),
        _ => Some(None),
      }
    } else {
      None
    };
    let mut end = 0;
    let works = parts.iter().enumerate().filter_map(|(at, part)| {
      let start = end;

      end += part.len();

      let plain = !part.contains("://") && !marked.iter().any(|mark| mark.start < end && start < mark.end);
      let whole = Whole { level, plain };

      (!part.trim().is_empty())
        .then(|| word(receiver, engine, unsaid, owner, part.trim(), whole, (draft, at)))
    });

    join_all(works).await
  };

  match tokio::time::timeout(Duration::from_millis(VOICE_BRIEFING.aloud_made_within_ms), work).await {
    Ok(parts) => parts.into_iter().all(|whole| whole),
    Err(_) => {
      eprintln!("a line of {} is said as far as it was worded: the bound passed", unsaid.agent);
      false
    }
  }
}

// What the whole text tells of one of its parts.
#[derive(Clone, Copy)]
struct Whole {
  // The speech level of the whole text, where it was read apart from the part.
  level: Option<Option<bool>>,
  // Whether the part holds no markup or address.
  plain: bool,
}

// What the engine makes of a text before or after it is narrated, `left` being the words no voice reads.
enum Reading {
  Read {
    left: Vec<LeftWord>,
    closings: Vec<Closing>,
  },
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
    Ok(conversion) => Reading::Read {
      left: unreadable(&conversion).cloned().collect(),
      closings: conversion.closings,
    },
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

// What an answer on a part is held to.
struct Held<'a> {
  written: &'a str,
  numbered: Vec<String>,
  left: Vec<LeftWord>,
  closings: Vec<Closing>,
  level: Option<bool>,
}

impl Held<'_> {
  fn strayed(&self, answer: &str, taken: &Reading) -> Strayed {
    let said = match taken {
      Reading::Read { closings, .. } => closings.as_slice(),
      _ => &[],
    };

    Strayed {
      speech: speech_faults((self.written, &self.closings), (answer, said), self.level),
      ..strayed(self.written, answer, &self.numbered, &self.left)
    }
  }

  // Whether what an answer's speech is held to could be told from the engine's reading of it.
  fn judged(&self, taken: &Reading) -> bool {
    (self.closings.is_empty() && self.level.is_none()) || matches!(taken, Reading::Read { .. })
  }

  fn level_note(&self) -> Option<&'static String> {
    self
      .level
      .map(|polite| if polite { &VOICE_BRIEFING.polite_note } else { &VOICE_BRIEFING.casual_note })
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
  whole: Whole,
  (draft, at): (&Draft, usize),
) -> bool {
  // Words already said aloud are not held to the shape of their item numbers.
  let numbered = if unsaid.spoken { vec![] } else { items(written) };
  let (mend, left, closings) = match read(engine, unsaid, written).await {
    Reading::Read { left, closings } => {
      if !unsaid.spoken && whole.plain && sayable(written, &numbered, &left) {
        return true;
      }

      let note = if unsaid.spoken {
        &VOICE_BRIEFING.unread_note
      } else {
        &VOICE_BRIEFING.first_unread_note
      };
      let mend = mending(written, &numbered, &left, note);

      if mend.is_none() && unsaid.spoken {
        return true;
      }

      (mend, left, closings)
    }
    Reading::Refused(why) => {
      return spelled(receiver, engine, unsaid, owner, written, &why, (draft, at)).await;
    }
    Reading::Unchecked if unsaid.spoken => return false,
    Reading::Unchecked => (None, vec![], vec![]),
  };
  let level = whole.level.unwrap_or_else(|| level_of(&closings));
  let held = Held {
    written,
    numbered,
    left,
    closings,
    level,
  };
  let note = noted(&[Some(&VOICE_BRIEFING.figures_note), mend.as_ref(), held.level_note()]);
  let Some(answer) = narrate(receiver, unsaid, owner, written, &note).await else {
    return false;
  };
  let taken = read(engine, unsaid, &answer).await;
  let off = held.strayed(&answer, &taken);

  if !off.is_nothing() {
    let can_stand = off.holds_the_text() && held.judged(&taken);

    if can_stand {
      draft.put(at, &answer);
    }

    let mut note = note;

    for (told, words) in [
      (&VOICE_BRIEFING.changed_note, [off.figures, off.items].concat()),
      (&VOICE_BRIEFING.speech_note, off.speech),
    ] {
      if !words.is_empty() {
        note = format!("{note}\n\n{}", fill_marks(told, &[("words", &words.join(", "))]));
      }
    }

    let mut again = narrate(receiver, unsaid, owner, written, &note).await;

    if let Some(said) = &again {
      let taken = read(engine, unsaid, said).await;

      if !(held.judged(&taken) && held.strayed(said, &taken).holds_the_text()) {
        again = None;
      }
    }

    if let Some(again) = &again {
      draft.put(at, again);
    } else if !can_stand {
      eprintln!(
        "a line of {} is not worded for the ear: the answer's figures or speech are not the text's",
        unsaid.agent
      );
      return false;
    }

    return true;
  }

  if held.judged(&taken) {
    draft.put(at, &answer);
  }

  let (mend, answer_stands) = match taken {
    Reading::Read { left: unread, .. } => {
      // A figure left in digits is the engine's to read; only letters are asked again.
      let letters: Vec<LeftWord> = unread.into_iter().filter(|word| word.readings.is_empty()).collect();
      let Some(mend) = mending(&answer, &held.numbered, &letters, &VOICE_BRIEFING.unread_note) else {
        return true;
      };

      (noted(&[Some(&VOICE_BRIEFING.figures_note), Some(&mend), held.level_note()]), true)
    }
    Reading::Refused(why) => {
      let mend = fill_marks(&VOICE_BRIEFING.refused_note, &[("why", &why)]);

      (noted(&[Some(&mend), held.level_note()]), false)
    }
    Reading::Unchecked => return false,
  };

  if let Some(again) = narrate(receiver, unsaid, owner, &answer, &mend).await {
    let taken = read(engine, unsaid, &again).await;

    if held.judged(&taken) && held.strayed(&again, &taken).is_nothing() {
      draft.put(at, &again);
      return true;
    }
  }

  answer_stands
}

// Whether a part with no markup can be said as it is written: no word outside its item numbers is unread.
fn sayable(written: &str, numbered: &[String], left: &[LeftWord]) -> bool {
  let rest = outside(written, numbered);

  !left.iter().any(|word| rest.contains(word.written.as_str()))
}

// A text with its item numbers taken out.
fn outside(text: &str, numbered: &[String]) -> String {
  numbered.iter().fold(text.to_owned(), |rest, item| rest.replace(item, " "))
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

  matches!(taken, Reading::Read { .. })
}

// The writing rules, with what is to be said after them.
fn noted(more: &[Option<&String>]) -> String {
  more.iter().flatten().fold(rules().to_owned(), |note, more| format!("{note}\n\n{more}"))
}

// What the narrator is told of the words of a text the voice cannot read, `note` wording those named by their
// letters; none where there is nothing to name. Item numbers stay as written.
fn mending(text: &str, numbered: &[String], left: &[LeftWord], note: &str) -> Option<String> {
  let rest = outside(text, numbered);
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

// Where an answer left its text: the figures dropped or added, the item numbers not kept as written and where it
// speaks otherwise.
struct Strayed {
  figures: Vec<String>,
  items: Vec<String>,
  speech: Vec<String>,
}

impl Strayed {
  fn is_nothing(&self) -> bool {
    self.holds_the_text() && self.items.is_empty()
  }

  // Whether the answer may be said, its item numbers aside.
  fn holds_the_text(&self) -> bool {
    self.figures.is_empty() && self.speech.is_empty()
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
    speech: vec![],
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
