//! How a text speaks, which an answer said for it has to keep, and the markup that keeps a text from being said as
//! it is written.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag};
use receiver_policy::scripts::{SCRIPTS, holds_any};
use receiver_ports::speech::Closing;

use super::briefing::sentence_ends;

const END_MARKS: [char; 7] = ['.', '?', '!', '…', '。', '？', '！'];

/// The one speech level every sentence closes in; none where they differ or there is no sentence.
pub fn level_of(closings: &[Closing]) -> Option<bool> {
  let first = closings.first()?.polite;

  closings.iter().all(|closing| closing.polite == first).then_some(first)
}

/// Where an answer speaks otherwise than its text: a sentence closing on no word of the text outside its level, a
/// closing word of the text said fewer times, a sentence said more often than the text says it.
pub fn speech_faults(
  (text, written): (&str, &[Closing]),
  (answer, said): (&str, &[Closing]),
  level: Option<bool>,
) -> Vec<String> {
  let mut faults = vec![];

  if let Some(polite) = level {
    let own: HashSet<String> = text.split_whitespace().map(hangul).collect();

    faults.extend(
      said
        .iter()
        .filter(|closing| closing.polite != polite && !own.contains(&closing.word))
        .map(|closing| closing.word.clone()),
    );
  }

  let joined = hangul(answer);
  let mut owed: HashMap<&str, usize> = HashMap::new();

  for closing in written {
    *owed.entry(&closing.word).or_default() += 1;
  }

  faults.extend(
    owed
      .into_iter()
      .filter(|(word, count)| joined.matches(word).count() < *count)
      .map(|(word, _)| word.to_owned()),
  );

  let mut told: HashMap<String, usize> = HashMap::new();

  for (sentence, _) in sentences(text) {
    *told.entry(sentence).or_default() += 1;
  }

  let mut heard: HashMap<String, usize> = HashMap::new();

  for (sentence, closed) in sentences(answer) {
    if !closed {
      continue;
    }

    let count = heard.entry(sentence.clone()).or_default();

    *count += 1;

    if *count == told.get(&sentence).copied().unwrap_or(0).max(1) + 1 {
      faults.push(sentence);
    }
  }

  faults
}

/// Where a text holds more than plain paragraphs and bold words.
pub fn markup(text: &str) -> Vec<Range<usize>> {
  Parser::new_ext(text, Options::ENABLE_TABLES)
    .into_offset_iter()
    .filter(|(event, _)| {
      !matches!(
        event,
        Event::Text(_)
          | Event::SoftBreak
          | Event::HardBreak
          | Event::Start(Tag::Paragraph | Tag::Strong)
          | Event::End(_)
      )
    })
    .map(|(_, range)| range)
    .collect()
}

fn hangul(text: &str) -> String {
  text.chars().filter(|one| holds_any(&SCRIPTS.hangul_letters, *one)).collect()
}

// The sentences of a text, each by its letters and figures alone, with whether an end mark closes it.
fn sentences(text: &str) -> impl Iterator<Item = (String, bool)> + '_ {
  text.lines().flat_map(|line| {
    let mut start = 0;

    sentence_ends(line).chain([line.len()]).filter_map(move |end| {
      let sentence = line[start..end].trim();

      start = end;

      let letters: String = sentence.chars().filter(|one| one.is_alphanumeric()).collect();

      (!letters.is_empty()).then(|| (letters, sentence.ends_with(END_MARKS)))
    })
  })
}
