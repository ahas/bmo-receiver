//! The words of a text the voice engine reads two ways (docs/voiced-notices.md, 「The words a text is said in」):
//! where each stands, and the narrator asked which reading the text means. It picks and writes no text.

use std::ops::Range;

use futures_util::future::join_all;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag};
use receiver_policy::fill_marks;
use receiver_policy::voice_briefing::VOICE_BRIEFING;
use receiver_ports::speech::{LeftWord, SpeechEngine};
use room_calls::output_language::Language;

use super::aloud::{Reading, Unsaid, read, words};
use super::draft::{Draft, Part};
use crate::receiver::Receiver;

// A word the answer gave no reading for is asked once more.
const ASKINGS: usize = 2;

/// A word read two ways, where it stands in its text, and the reading picked for it.
#[derive(Debug, Clone)]
pub(super) struct TwoWay {
  pub at: usize,
  pub written: String,
  pub readings: Vec<String>,
  pub picked: Option<usize>,
}

/// The two-way words among `left`, each placed in the text given back: `text` itself, or, where a word cannot be
/// placed in it, `text` without its emphasis marks, which the engine drops before it lists a word. None where one
/// still cannot be placed for certain.
async fn placed(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  unsaid: Unsaid<'_>,
  text: &str,
  left: &[LeftWord],
) -> Option<(String, Vec<TwoWay>)> {
  if let Some(found) = placed_in(receiver, engine, unsaid, text, left).await {
    return Some((text.to_owned(), found));
  }

  let bare = bare(text);

  placed_in(receiver, engine, unsaid, &bare, left).await.map(|found| (bare, found))
}

// The engine lists words by their letters alone, so where a text writes those letters more often than it lists
// them, each place is read again with the word after it.
async fn placed_in(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  unsaid: Unsaid<'_>,
  text: &str,
  left: &[LeftWord],
) -> Option<Vec<TwoWay>> {
  let listed: Vec<&LeftWord> = left.iter().filter(|word| !word.readings.is_empty()).collect();
  let skipped = fenced(text);
  let mut found = vec![];

  for (nth, word) in listed.iter().enumerate() {
    if listed[..nth].iter().any(|one| one.written == word.written) {
      continue;
    }

    let same: Vec<&&LeftWord> = listed.iter().filter(|one| one.written == word.written).collect();
    let mut places = places(text, &word.written, &skipped);

    if places.len() > same.len() {
      let mut open = vec![];

      for at in places {
        if read_two_ways(receiver, engine, unsaid, &text[at..], &word.written).await {
          open.push(at);
        }
      }

      places = open;
    }

    if places.len() != same.len() {
      return None;
    }

    found.extend(places.into_iter().zip(same).map(|(at, one)| TwoWay {
      at,
      written: one.written.clone(),
      readings: one.readings.clone(),
      picked: None,
    }));
  }

  found.sort_by_key(|word| word.at);

  Some(found)
}

// The fenced code blocks of a text, which the engine leaves unsaid; it reads every other kind of code.
fn fenced(text: &str) -> Vec<Range<usize>> {
  Parser::new(text)
    .into_offset_iter()
    .filter(|(event, _)| matches!(event, Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_)))))
    .map(|(_, range)| range)
    .collect()
}

fn bare(text: &str) -> String {
  let mut marks: Vec<Range<usize>> = Parser::new_ext(text, Options::ENABLE_STRIKETHROUGH)
    .into_offset_iter()
    .filter_map(|(event, range)| {
      let width = match event {
        Event::Start(Tag::Emphasis) => 1,
        Event::Start(Tag::Strong) => 2,
        Event::Start(Tag::Strikethrough) => {
          text[range.clone()].bytes().take_while(|&one| one == b'~').count()
        }
        _ => return None,
      };

      Some([range.start..range.start + width, range.end - width..range.end])
    })
    .flatten()
    .collect();
  let mut bare = text.to_owned();

  marks.sort_by_key(|mark| mark.start);

  for mark in marks.into_iter().rev() {
    bare.replace_range(mark, "");
  }

  bare
}

// Where a word stands as a whole: not inside a longer figure or word, a fenced block or an address.
fn places(text: &str, written: &str, code: &[Range<usize>]) -> Vec<usize> {
  let addresses: Vec<Range<usize>> = words(text)
    .filter(|word| word.contains("://"))
    .map(|word| {
      let start = word.as_ptr().addr() - text.as_ptr().addr();

      start..start + word.len()
    })
    .collect();

  text
    .match_indices(written)
    .map(|(at, _)| at)
    .filter(|&at| {
      let mut before = text[..at].chars().rev();
      let last = before.next();
      let in_figure = written.starts_with(char::is_numeric)
        && (last.is_some_and(char::is_numeric)
          || matches!(last, Some('.' | ',')) && before.next().is_some_and(char::is_numeric));

      !in_figure
        && !text[at + written.len()..].starts_with(char::is_alphanumeric)
        && !code.iter().chain(&addresses).any(|range| range.contains(&at))
    })
    .collect()
}

async fn read_two_ways(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  unsaid: Unsaid<'_>,
  from: &str,
  written: &str,
) -> bool {
  let line = from.lines().next().unwrap_or_default();
  let snippet = line.split_whitespace().take(2).collect::<Vec<_>>().join(" ");

  match read(receiver, engine, unsaid, &snippet).await {
    Reading::Read { left, .. } => {
      left.iter().any(|word| word.written == written && !word.readings.is_empty())
    }
    _ => false,
  }
}

// Asks the narrator which reading each two-way word of the draft has, and puts each it names into the draft.
async fn pick(receiver: &Receiver, unsaid: Unsaid<'_>, owner: Option<i64>, draft: &Draft) {
  let mut open: Vec<_> = draft.two_ways().into_iter().enumerate().collect();
  let language = unsaid.language.map_or("the language the text is written in", Language::name);

  for _ in 0..ASKINGS {
    if open.is_empty() {
      return;
    }

    let rows: Vec<String> = open
      .iter()
      .map(|(nth, (_, word))| format!("{}. {}: {}", nth + 1, word.written, word.readings.join(" / ")))
      .collect();
    let note = fill_marks(&VOICE_BRIEFING.pick_note, &[("words", &rows.join("\n"))]);
    let answer = match receiver.units().agency.aloud(language, unsaid.text, &note, owner).await {
      Ok(answer) => answer,
      Err(why) => {
        eprintln!("the readings of a line of {} are not picked: {why}", unsaid.agent);
        continue;
      }
    };

    open.retain(|(nth, (place, word))| match picked(&answer, nth + 1, &word.readings) {
      Some(reading) => {
        draft.pick(*place, reading);
        false
      }
      None => true,
    });
  }
}

/// The parts of a draft as the engine read them, each two-way word placed.
pub(super) async fn examined(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  unsaid: Unsaid<'_>,
  parts: &[String],
  readings: &[Option<Reading>],
) -> Vec<Part> {
  join_all(parts.iter().zip(readings).map(|(part, reading)| async move {
    let Some(Reading::Read { left, .. }) = reading else {
      return Part::unread(part.clone());
    };

    match placed(receiver, engine, unsaid, part, left).await {
      Some((text, words)) => Part::new(text, Some(words)),
      None => {
        eprintln!("a line of {} holds a two-way word that cannot be placed", unsaid.agent);
        Part::new(part.clone(), None)
      }
    }
  }))
  .await
}

/// `narrating` run with the readings picked beside it; a pick nothing waits for any longer is let go with its end.
pub(super) async fn beside_pick<T>(
  receiver: &Receiver,
  unsaid: Unsaid<'_>,
  owner: Option<i64>,
  draft: &Draft,
  narrating: impl Future<Output = T>,
) -> T {
  let picking = pick(receiver, unsaid, owner, draft);

  tokio::pin!(narrating, picking);

  tokio::select! {
    narrated = &mut narrating => {
      if draft.text().is_none() {
        picking.await;
      }

      narrated
    }
    () = &mut picking => narrating.await,
  }
}

/// An answer put in its part of the draft with the two-way words it leaves. Where the part has such a word, an
/// answer the engine has not read, or whose own cannot be placed, does not stand in for it.
pub(super) async fn put(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  unsaid: Unsaid<'_>,
  (draft, at): (&Draft, usize),
  answer: &str,
  taken: &Reading,
) {
  let said = match taken {
    Reading::Read { left, .. } => placed(receiver, engine, unsaid, answer, left).await,
    _ => (!draft.has_two_ways(at)).then(|| (answer.to_owned(), vec![])),
  };

  if let Some((answer, left)) = said {
    draft.put(at, &answer, left);
  }
}

pub(super) fn one_way(left: &[LeftWord]) -> Vec<LeftWord> {
  left.iter().filter(|word| word.readings.is_empty()).cloned().collect()
}

/// Readings as an answer may say them: of what they share at their end only the first letter is held, since the
/// answer may go on from it otherwise than the written word does.
pub(super) fn stems(readings: &[String]) -> Vec<String> {
  let shared = readings.first().map_or(0, |first| {
    let tail =
      |other: &String| first.chars().rev().zip(other.chars().rev()).take_while(|(a, b)| a == b).count();

    readings.iter().skip(1).map(tail).min().unwrap_or(0)
  });

  readings
    .iter()
    .map(|reading| {
      let kept = reading.chars().count() - shared.saturating_sub(1);

      reading.chars().take(kept).filter(|one| !one.is_whitespace()).collect()
    })
    .collect()
}

// The reading the line numbered `number` ends on.
fn picked(answer: &str, number: usize, readings: &[String]) -> Option<usize> {
  answer.lines().find_map(|line| {
    let line = line.trim_start_matches(|one: char| !one.is_alphanumeric());
    let rest = line.trim_start_matches(|one: char| one.is_ascii_digit());

    if line[..line.len() - rest.len()].parse() != Ok(number) || rest.starts_with(char::is_alphanumeric) {
      return None;
    }

    let last = rest.split_whitespace().last()?.trim_start_matches(|one: char| !one.is_alphanumeric());

    (0..readings.len())
      .filter(|&at| last.starts_with(readings[at].as_str()))
      .max_by_key(|&at| readings[at].len())
  })
}
