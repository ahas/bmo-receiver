//! Who answers a line said in a talk of several (docs/messages.md, 「The talk of several」).

use crate::receiver::wake::agents::{Designated, names_word};

/// How much a supervisor speaks up without being called.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Forwardness {
  /// Only where it is called, asked or already being talked with.
  #[default]
  Asked,
  /// Also where nobody takes up what was said.
  Pauses,
  /// On every line.
  Free,
}

impl Forwardness {
  /// The setting's word, `asked` for one that is missing or unknown.
  pub fn of(word: Option<&str>) -> Self {
    match word {
      Some("pauses") => Self::Pauses,
      Some("free") => Self::Free,
      _ => Self::Asked,
    }
  }

  pub fn word(self) -> &'static str {
    match self {
      Self::Asked => "asked",
      Self::Pauses => "pauses",
      Self::Free => "free",
    }
  }
}

/// A supervisor seated in the talk, in the order of its seat.
#[derive(Clone, Debug)]
pub struct Seated {
  pub agent: Designated,
  pub forwardness: Forwardness,
  pub muted: bool,
  /// Whether the speaker brought it: it is theirs.
  pub speakers_own: bool,
}

/// The supervisor the speaker was just talking with, and when either of the two last spoke.
#[derive(Clone, Copy, Debug)]
pub struct Exchange<'a> {
  pub agent: &'a str,
  pub at: i64,
}

/// One person's words as they are judged.
#[derive(Clone, Copy, Debug)]
pub struct Line<'a> {
  pub words: &'a str,
  /// What the other people in the talk are called.
  pub people: &'a [String],
  /// None once another person has spoken since.
  pub exchange: Option<Exchange<'a>>,
  /// The supervisor that spoke last in the talk.
  pub spoke_last: Option<&'a str>,
  /// The supervisor these words stopped, asked whoever else they name.
  pub stopped: Option<&'a str>,
  pub at: i64,
  pub follow_ms: i64,
}

/// Who is given a turn, and who is only where nobody speaks on.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Turns {
  /// Called by name or talked with, in the order they answer.
  pub asked: Vec<String>,
  /// Given the line to decide whether to say something.
  pub free: Vec<String>,
  /// The one asked where nobody speaks on, to answer only what is put to a supervisor.
  pub candidate: Option<String>,
  /// Given the line along with the candidate, to decide whether to say something.
  pub pausing: Vec<String>,
}

pub fn turns(line: &Line<'_>, seats: &[Seated]) -> Turns {
  let words = line.words.to_lowercase();
  let mut called: Vec<((usize, usize), &Seated)> = seats
    .iter()
    .filter_map(|seat| Some((seat.agent.called_at(line.words)?, seat)))
    .collect();

  called.sort_by_key(|((at, _), _)| *at);

  let heard = |seat: &&Seated| !seat.muted;
  let mut turns = Turns::default();
  let mut open = false;

  let stopped = line
    .stopped
    .and_then(|agent| seats.iter().filter(heard).find(|seat| seat.agent.name == agent));

  if !called.is_empty() || stopped.is_some() {
    turns.asked = called.iter().map(|(_, seat)| *seat).filter(heard).map(name).collect();

    if let Some(seat) = stopped.filter(|seat| !turns.asked.contains(&seat.agent.name)) {
      turns.asked.push(name(seat));
    }
  } else if !line.people.iter().any(|person| names_word(&words, &person.to_lowercase())) {
    let follows = line
      .exchange
      .filter(|exchange| line.at - exchange.at <= line.follow_ms)
      .and_then(|exchange| seats.iter().filter(heard).find(|seat| seat.agent.name == exchange.agent));

    match follows {
      Some(seat) => turns.asked = vec![name(seat)],
      None => open = true,
    }
  }

  let others = |turns: &Turns, seat: &&Seated| {
    !turns.asked.contains(&seat.agent.name) && turns.candidate.as_ref() != Some(&seat.agent.name)
  };

  if open {
    let spoke_last = line
      .spoke_last
      .and_then(|last| seats.iter().filter(heard).find(|s| s.agent.name == last));

    turns.candidate = spoke_last
      .or_else(|| seats.iter().filter(heard).find(|seat| seat.speakers_own))
      .or_else(|| seats.iter().find(heard))
      .map(name);
    turns.pausing = seats
      .iter()
      .filter(heard)
      .filter(|seat| seat.forwardness == Forwardness::Pauses && others(&turns, seat))
      .map(name)
      .collect();
  }

  turns.free = seats
    .iter()
    .filter(heard)
    .filter(|seat| seat.forwardness == Forwardness::Free && others(&turns, seat))
    .map(name)
    .collect();

  turns
}

fn name(seat: &Seated) -> String {
  seat.agent.name.clone()
}
