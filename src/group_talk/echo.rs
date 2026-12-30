//! What a microphone hears of words already heard: a supervisor's voice played beside it, or a person another
//! microphone heard first.

use std::collections::{HashSet, VecDeque};

use receiver_policy::chat_round::{CHAT_ROUND, GroupLane};

use crate::receiver::Receiver;

fn policy() -> &'static GroupLane {
  &CHAT_ROUND.group_lane
}

// Words heard in the talk and when, in epoch milliseconds; none of the seat for a supervisor's line.
struct Said {
  seat: Option<u32>,
  line: i64,
  words: String,
  from: i64,
  to: i64,
  // A line's speaker seat and its words as written.
  by: u32,
  text: String,
}

#[derive(Default)]
pub(super) struct Echoes(VecDeque<Said>);

fn letters(words: &str) -> String {
  words.chars().filter(|one| one.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn threes(words: &str) -> HashSet<[char; 3]> {
  let letters: Vec<char> = words.chars().collect();

  letters.windows(3).map(|three| [three[0], three[1], three[2]]).collect()
}

/// Whether `now` goes on from `before` and begins no new utterance: at least half of the shorter begins both.
pub(super) fn goes_on(before: &str, now: &str) -> bool {
  let (before, now) = (letters(before), letters(now));
  let shared = before.chars().zip(now.chars()).take_while(|(one, other)| one == other).count();

  shared * 2 >= before.chars().count().min(now.chars().count())
}

// Whether most of `heard` stands in `said`, a short answer never taken for a repeat.
fn holds(said: &str, heard: &str) -> bool {
  if heard.chars().count() < policy().echo_least_letters {
    return false;
  }

  let heard = threes(heard);
  let said = threes(said);
  let shared = heard.iter().filter(|three| said.contains(*three)).count();

  !heard.is_empty() && shared as f64 >= heard.len() as f64 * policy().echo_share
}

impl Echoes {
  fn kept_from(&mut self, now: i64) {
    let since = now - policy().echo_kept_ms;

    while self.0.front().is_some_and(|said| said.to < since) {
      self.0.pop_front();
    }
  }

  /// The line `message` of the supervisor on `by`, written `text` and said as `words`, sounding from `from` up to
  /// `to`.
  pub(super) fn line(&mut self, message: i64, (by, text): (u32, &str), words: &str, from: i64, to: i64) {
    self.kept_from(to);

    match self.0.iter_mut().find(|said| said.seat.is_none() && said.line == message) {
      Some(said) => {
        // A line noted before it sounded begins with its first sound.
        if said.from == said.to {
          said.from = from;
        }

        said.to = to;
      }
      None => self.0.push_back(Said {
        seat: None,
        line: message,
        words: letters(words),
        from,
        to,
        by,
        text: text.to_owned(),
      }),
    }
  }

  /// The line that sounded latest of those sounding between `from` and `to`.
  pub(super) fn latest_line(&self, from: i64, to: i64) -> Option<i64> {
    let sounded = |said: &&Said| said.seat.is_none() && said.from < said.to;

    self
      .0
      .iter()
      .filter(sounded)
      .filter(|said| said.from <= to && said.to >= from)
      .max_by_key(|said| said.from)
      .map(|said| said.line)
  }

  /// The speaker seat and the words of the line `message`.
  pub(super) fn said_of(&self, message: i64) -> Option<(u32, String)> {
    let said = self.0.iter().find(|said| said.seat.is_none() && said.line == message)?;

    Some((said.by, said.text.clone()))
  }

  // Whether `words` stand whole in a supervisor's line sounding as they were said, however few.
  fn part_of_line(&self, words: &str, from: i64, to: i64) -> bool {
    let words = letters(words);
    let slack = policy().echo_slack_ms;

    !words.is_empty()
      && self.0.iter().any(|said| {
        said.seat.is_none()
          && from <= said.to + slack
          && to >= said.from - slack
          && said.words.contains(&words)
      })
  }

  // Whether what was heard as `seat`'s `letters` were said, and was not its own, holds them.
  fn heard_beside(&self, seat: u32, letters: &str, from: i64, to: i64) -> bool {
    let slack = policy().echo_slack_ms;

    self.0.iter().any(|said| {
      said.seat != Some(seat)
        && from <= said.to + slack
        && to >= said.from - slack
        && holds(&said.words, letters)
    })
  }

  /// Whether `seat`'s words in progress repeat what was heard, or what `others` are saying; nothing is kept.
  pub(super) fn hears<'a>(
    &self,
    seat: u32,
    words: &str,
    (from, to): (i64, i64),
    mut others: impl Iterator<Item = &'a str>,
  ) -> bool {
    let words = letters(words);

    self.heard_beside(seat, &words, from, to) || others.any(|said| holds(&letters(said), &words))
  }

  // Whether `seat`'s words repeat what was heard as they were said; kept to be compared with where they do not.
  fn repeats(&mut self, seat: u32, words: &str, from: i64, to: i64) -> bool {
    let words = letters(words);

    self.kept_from(to);

    let again = self.heard_beside(seat, &words, from, to);

    if !again {
      self.0.push_back(Said {
        seat: Some(seat),
        line: 0,
        words,
        from,
        to,
        by: seat,
        text: String::new(),
      });
    }

    again
  }
}

/// Whether the words `seat`'s microphone heard from `from` to `to` are ones the talk already heard.
pub fn repeats(receiver: &Receiver, room: i64, seat: u32, words: &str, (from, to): (i64, i64)) -> bool {
  receiver.group_talks().with(room, |group| group.echoes.repeats(seat, words, from, to)) == Some(true)
}

/// Whether what was heard from `from` to `to` may be a piece of a line sounding then, too short to be told apart.
pub fn of_a_line(receiver: &Receiver, room: i64, words: &str, (from, to): (i64, i64)) -> bool {
  receiver.group_talks().with(room, |group| group.echoes.part_of_line(words, from, to)) == Some(true)
}
