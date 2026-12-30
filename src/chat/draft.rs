//! The words a text has come to so far (docs/voiced-notices.md, 「The words a text is said in」): each part as
//! written or as the narrator answered it, every two-way word in the reading picked for it. No words are handed on
//! while a reading is open.

use std::sync::Arc;

use tokio::sync::watch;

use super::aloud::digits;
use super::two_ways::TwoWay;

/// Which part of a draft, and which of its two-way words.
pub(super) type Place = (usize, usize);

/// A text's words as they are made, which whoever stops waiting for the rest is answered from.
#[derive(Debug, Clone)]
pub struct Draft(Arc<watch::Sender<Option<Vec<Part>>>>);

#[derive(Debug)]
pub(super) struct Part {
  written: String,
  // None where a two-way word of it cannot be placed, so the written part can never be said.
  words: Option<Vec<TwoWay>>,
  answer: Option<(String, Vec<TwoWay>)>,
  // Whether the engine read the written part, so its two-way words are known.
  read: bool,
}

impl Part {
  pub(super) fn new(written: String, words: Option<Vec<TwoWay>>) -> Self {
    Self {
      written,
      words,
      answer: None,
      read: true,
    }
  }

  // A part the engine did not read is said as it stands.
  pub(super) fn unread(written: String) -> Self {
    Self {
      read: false,
      ..Self::new(written, Some(vec![]))
    }
  }

  fn said(&self) -> Option<String> {
    let as_written = || filled(&self.written, self.words.as_deref()?);
    let Some((answer, left)) = &self.answer else { return as_written() };
    let answered = if left.is_empty() {
      Some(answer.clone())
    } else {
      self
        .words
        .as_deref()
        .and_then(|words| carried(words, left))
        .and_then(|left| filled(answer, &left))
    };
    // The white space around the written part is kept.
    let lead = self.written.len() - self.written.trim_start().len();
    let tail = self.written.trim_end().len();

    answered
      .map(|answered| format!("{}{answered}{}", &self.written[..lead], &self.written[tail..]))
      .or_else(as_written)
  }
}

// A text with each two-way word in its picked reading; none while one is open.
fn filled(text: &str, words: &[TwoWay]) -> Option<String> {
  words.iter().rev().try_fold(text.to_owned(), |mut text, word| {
    let reading = word.readings.get(word.picked?)?;

    text.replace_range(word.at..word.at + word.written.len(), reading);

    Some(text)
  })
}

// The words an answer left in digits, each given the pick of the written word of its figure: the one all of that
// figure share, else place by place where the answer holds as many of it.
fn carried(written: &[TwoWay], answered: &[TwoWay]) -> Option<Vec<TwoWay>> {
  answered
    .iter()
    .enumerate()
    .map(|(nth, word)| {
      let figure = digits(&word.written);
      let same = |one: &&TwoWay| digits(&one.written) == figure;
      let picks: Vec<usize> = written.iter().filter(same).map(|one| one.picked).collect::<Option<_>>()?;
      let first = *picks.first()?;
      let picked = if picks.iter().all(|&one| one == first) {
        first
      } else if answered.iter().filter(same).count() == picks.len() {
        picks[answered[..nth].iter().filter(same).count()]
      } else {
        return None;
      };

      Some(TwoWay {
        picked: Some(picked),
        ..word.clone()
      })
    })
    .collect()
}

fn said(parts: &Option<Vec<Part>>) -> Option<String> {
  parts.as_ref()?.iter().map(Part::said).collect()
}

impl Default for Draft {
  fn default() -> Self {
    Self(Arc::new(watch::Sender::new(None)))
  }
}

impl Draft {
  /// The words as far as they have got; none before the engine has read the text, or while a reading is open.
  pub fn text(&self) -> Option<String> {
    said(&self.0.borrow())
  }

  /// The words, as soon as no reading is open.
  pub async fn settled(&self) -> String {
    let mut parts = self.0.subscribe();

    loop {
      if let Some(words) = said(&parts.borrow_and_update()) {
        return words;
      }

      // The sender is this draft's own, so it outlives the wait.
      let _ = parts.changed().await;
    }
  }

  pub(super) fn examined(&self, parts: Vec<Part>) {
    self.0.send_replace(Some(parts));
  }

  pub(super) fn has_two_ways(&self, at: usize) -> bool {
    let parts = self.0.borrow();
    let words = parts.as_ref().and_then(|parts| parts[at].words.as_ref());

    words.is_none_or(|words| !words.is_empty())
  }

  /// The narrator's words for a part, with the two-way words they leave.
  pub(super) fn put(&self, at: usize, answer: &str, left: Vec<TwoWay>) {
    self.0.send_modify(|parts| {
      if let Some(parts) = parts {
        let part = &mut parts[at];

        // Words an answer shows of a part never read have no written word to take a pick from.
        if !part.read && !left.is_empty() {
          part.words = None;
        }

        part.answer = Some((answer.to_owned(), left));
      }
    });
  }

  /// The two-way words of the written text, in its order.
  pub(super) fn two_ways(&self) -> Vec<(Place, TwoWay)> {
    let parts = self.0.borrow();

    parts
      .iter()
      .flatten()
      .enumerate()
      .flat_map(|(at, part)| {
        part
          .words
          .iter()
          .flatten()
          .enumerate()
          .map(move |(nth, word)| ((at, nth), word.clone()))
      })
      .collect()
  }

  pub(super) fn pick(&self, (at, nth): Place, reading: usize) {
    self.0.send_modify(|parts| {
      if let Some(words) = parts.as_mut().and_then(|parts| parts[at].words.as_mut()) {
        words[nth].picked = Some(reading);
      }
    });
  }
}
