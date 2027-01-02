//! Where the time of a talk's answer went (docs/messages.md, 「The live talk」): from the end of the part answered
//! to the first sound heard of the answer, the stages of it that are known.

use receiver_ports::agency::RunLine;
use receiver_ports::http::PortFailure;
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::attach::answered_within;
use super::first_words;
use super::live::{self, Line};
use super::talk_floor;
use crate::receiver::{Receiver, rows};
use crate::{Fault, one};

/// The stages of one answer in milliseconds, which add up to the total.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stages {
  /// The silence waited on before the part was cut.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub quiet_ms: Option<i64>,
  /// Turning the part into words.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub hearing_ms: Option<i64>,
  /// Storing it.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub kept_ms: Option<i64>,
  /// From there, its wait for the parts before it among them, to its entering the program.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub entered_ms: Option<i64>,
  /// The program held by a memory read.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub recall_ms: Option<i64>,
  /// Other tools running between the words entering and the call of `speak`.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub tools_ms: Option<i64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub thinking_ms: Option<i64>,
  /// From the call of `speak` to the line in the room.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub speak_ms: Option<i64>,
  /// Making its first sound.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub voice_ms: Option<i64>,
  /// From that sound at the listener to its playing.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub play_ms: Option<i64>,
  /// What of the total no other stage holds; none on a line kept before it was counted.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub rest_ms: Option<i64>,
  pub total_ms: i64,
}

/// What is known of when an answer's way was passed, in epoch milliseconds where it is a moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Moments {
  pub ended: i64,
  pub quiet_ms: Option<i64>,
  pub hear_ms: Option<i64>,
  pub kept_ms: Option<i64>,
  pub entered: Option<i64>,
  pub recall_ms: Option<i64>,
  /// The spans other tools ran.
  pub tools: Vec<(i64, i64)>,
  pub called: Option<i64>,
  pub spoke: i64,
  pub sounded: i64,
  pub play_ms: Option<i64>,
}

impl Moments {
  /// The stages between them, each moment held between the one before it and the sounding.
  pub fn stages(&self) -> Stages {
    let mut at = self.ended;
    let sounded = self.sounded.max(self.ended);
    let mut passed = |moment: Option<i64>| {
      moment.map(|moment| {
        at = moment.clamp(at, sounded);
        at
      })
    };
    let ended = Some(self.ended);
    let cut = passed(self.quiet_ms.zip(self.hear_ms).map(|(quiet, hear)| self.ended + quiet - hear));
    let told = passed(self.quiet_ms.map(|quiet| self.ended + quiet));
    let stored = passed(self.quiet_ms.zip(self.kept_ms).map(|(quiet, kept)| self.ended + quiet + kept));
    let entered = passed(self.entered);
    let called = passed(self.called);
    let spoke = passed(Some(self.spoke));
    let first = passed(Some(sounded - self.play_ms.unwrap_or_default().max(0)));
    let between = |from: Option<i64>, to: Option<i64>| from.zip(to).map(|(from, to)| to - from);
    let working = between(entered, called);
    let recall = working.map(|working| self.recall_ms.unwrap_or_default().clamp(0, working));

    let tools = entered
      .zip(called)
      .zip(working.zip(recall))
      .map(|((from, to), (working, recall))| covered(&self.tools, from, to).min(working - recall));
    let mut stages = Stages {
      quiet_ms: between(ended, cut),
      hearing_ms: between(cut, told),
      kept_ms: between(told, stored),
      entered_ms: between(stored.or(told), entered),
      recall_ms: recall,
      tools_ms: tools,
      thinking_ms: working
        .zip(recall)
        .zip(tools)
        .map(|((working, recall), tools)| working - recall - tools),
      speak_ms: between(called, spoke),
      voice_ms: between(spoke, first),
      play_ms: self.play_ms.and(between(first, Some(sounded))),
      rest_ms: None,
      total_ms: sounded - self.ended,
    };
    let known: i64 = [
      stages.quiet_ms,
      stages.hearing_ms,
      stages.kept_ms,
      stages.entered_ms,
      stages.recall_ms,
      stages.tools_ms,
      stages.thinking_ms,
      stages.speak_ms,
      stages.voice_ms,
      stages.play_ms,
    ]
    .into_iter()
    .flatten()
    .sum();

    stages.rest_ms = Some(stages.total_ms - known);
    stages
  }
}

// How much of `from` to `to` the spans cover, what two of them share counted once.
fn covered(spans: &[(i64, i64)], from: i64, to: i64) -> i64 {
  let mut spans = spans.to_vec();
  let (mut at, mut sum) = (from, 0);

  spans.sort_unstable();

  for (start, end) in spans {
    let (start, end) = (start.max(at), end.min(to));

    if end > start {
      sum += end - start;
      at = end;
    }
  }

  sum
}

#[derive(Deserialize)]
struct Hook {
  hook: String,
  at: i64,
  #[serde(default, rename = "recallMs")]
  recall_ms: Option<i64>,
  #[serde(default)]
  tool: Option<String>,
  #[serde(default)]
  refused: bool,
}

impl Hook {
  fn speaks(&self) -> bool {
    self.tool.as_deref().is_some_and(|tool| tool.ends_with("speak"))
  }
}

// When `speak` was called for the line put in the room at `spoke`, by the hook before it; none where that call had
// returned before the line was, being an earlier line's.
fn speak_called(hooks: &[&Hook], spoke: i64) -> Option<i64> {
  let speaking = || hooks.iter().filter(|hook| hook.speaks() && !hook.refused);
  let before = speaking()
    .filter(|hook| hook.hook == "before" && hook.at <= spoke)
    .map(|hook| hook.at)
    .max()?;
  let returned = speaking().any(|hook| hook.hook == "call" && (before..spoke).contains(&hook.at));

  (!returned).then_some(before)
}

// The spans other tools than `speak` ran, from the hook before each call to the one after it. A call with no hook
// after it is running at `until` where it began once the words had entered; an older one never told its end.
fn other_calls(hooks: &[&Hook], entered: Option<i64>, until: i64) -> Vec<(i64, i64)> {
  let mut ordered: Vec<&Hook> =
    hooks.iter().copied().filter(|hook| !hook.speaks() && !hook.refused).collect();
  let (mut open, mut spans) = (Vec::<(&Option<String>, i64)>::new(), Vec::new());

  ordered.sort_by_key(|hook| hook.at);

  for hook in ordered {
    match hook.hook.as_str() {
      "before" => open.push((&hook.tool, hook.at)),
      "call" => {
        if let Some(found) = open.iter().rposition(|(tool, _)| *tool == &hook.tool) {
          spans.push((open.remove(found).1, hook.at));
        }
      }
      _ => {}
    }
  }

  let running = open.into_iter().filter(|&(_, from)| entered.is_some_and(|entered| from >= entered));

  spans.extend(running.map(|(_, from)| (from, until)));
  spans
}

// One `time` line of a run's log (the agency's `docs/run-records.md`, 「A live talk's times」).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Timed {
  messages: Vec<i64>,
  #[serde(default)]
  received_at: Option<i64>,
  #[serde(default)]
  entered_at: Option<i64>,
  #[serde(default)]
  hooks: Vec<Hook>,
}

fn field<'a>(line: &'a RunLine, name: &str) -> &'a str {
  line.get(name).and_then(Value::as_str).unwrap_or_default()
}

async fn message_round(
  receiver: &Receiver,
  chat_id: i64,
  message_id: i64,
) -> Result<Option<String>, Fault> {
  let row = one(
    receiver.db(),
    r#"SELECT "round" FROM "messages" WHERE "chat_id" = $1 AND "message_id" = $2"#,
    vec![chat_id.into(), message_id.into()],
  )
  .await?;

  Ok(row.map(|row| row.try_get::<Option<String>>("", "round")).transpose()?.flatten())
}

// The log of the run that wrote the message, empty where it cannot be read.
async fn run_lines(receiver: &Receiver, chat_id: i64, message_id: i64) -> Result<Vec<RunLine>, Fault> {
  Ok(match message_round(receiver, chat_id, message_id).await? {
    Some(round) => round_lines(receiver, chat_id, message_id, &round).await,
    None => Vec::new(),
  })
}

async fn round_lines(receiver: &Receiver, chat_id: i64, message_id: i64, round: &str) -> Vec<RunLine> {
  let agency = receiver.units().agency.clone();
  let bound = receiver.answer_within();
  let read = async {
    let runs = answered_within(bound, "the round's runs", agency.round_runs(round)).await?;
    let Some(run) = runs.into_iter().max() else {
      return Ok::<_, PortFailure>(Vec::new());
    };

    run_log_whole(receiver, &run.to_string()).await
  };

  read.await.unwrap_or_else(|why| {
    eprintln!("chat {chat_id}: the times of message {message_id}'s run were not read: {why}");
    Vec::new()
  })
}

/// Every line of a run's log, which one read answers only a page of, from the oldest on.
pub(super) async fn run_log_whole(receiver: &Receiver, run: &str) -> Result<Vec<RunLine>, PortFailure> {
  let agency = receiver.units().agency.clone();
  let (mut lines, mut after) = (Vec::<RunLine>::new(), None);
  let id = |line: &RunLine| line.get("id").and_then(Value::as_i64);

  loop {
    let page =
      answered_within(receiver.answer_within(), "the run's log", agency.run_log(run, after)).await?;
    let last = page.last().and_then(id);

    lines.extend(page.into_iter().filter(|line| after.is_none() || id(line) > after));

    if last <= after {
      return Ok(lines);
    }

    after = last;
  }
}

// The latest written of the talk's `parts`, given latest first, that is among `among`.
async fn part_answered(
  db: &DatabaseConnection,
  chat_id: i64,
  parts: &[i64],
  among: Option<&[i64]>,
) -> Result<Option<(i64, live::Part)>, Fault> {
  for &message in parts {
    if among.is_some_and(|among| !among.contains(&message)) {
      continue;
    }

    if let Some(Line::Part(part)) = live::line_of(db, chat_id, message).await? {
      return Ok(Some((message, part)));
    }
  }

  Ok(None)
}

/// A line of a talk as it was heard.
pub struct Sounding<'a> {
  pub chat_id: i64,
  pub talk: &'a str,
  pub message_id: i64,
  pub spoke: i64,
  pub sounded: i64,
  pub play_ms: Option<i64>,
  /// When the call that said it was received, where that is remembered.
  pub called: Option<i64>,
  /// How it was let go, where it was held: it then answers the part that held it last, its way ending as it was let
  /// go.
  pub kept: Option<talk_floor::Kept>,
}

/// The part the line answers, the stages from its end to the sounding, and whether the line is that answer's first
/// words: none where the line answers no part of the talk, and no stages where an earlier line answered that part,
/// first words apart.
pub async fn of(
  receiver: &Receiver,
  line: Sounding<'_>,
) -> Result<(Option<i64>, Option<Stages>, bool), Fault> {
  let Sounding {
    chat_id,
    talk,
    message_id,
    spoke,
    sounded,
    play_ms,
    called,
    kept,
  } = line;
  let db = receiver.db();

  // First words come of no run, so their stages are told from the asking.
  if let Some(first) = first_words::line(receiver, chat_id, talk, message_id).await {
    let stages = match live::line_of(db, chat_id, first.part).await? {
      Some(Line::Part(part)) => part.ended_at.map(|ended| {
        Moments {
          ended,
          quiet_ms: part.quiet_ms,
          hear_ms: part.hear_ms,
          kept_ms: part.kept_ms,
          entered: Some(first.asked_at),
          called: Some(first.came_at),
          spoke,
          sounded,
          play_ms,
          ..Moments::default()
        }
        .stages()
      }),
      _ => None,
    };

    return Ok((Some(first.part), stages, true));
  }

  let mut lines = run_lines(receiver, chat_id, message_id).await?;

  // A line let go in a later round is timed by that round's log too.
  if let Some(round) = kept.as_ref().and_then(|kept| kept.round.as_deref())
    && message_round(receiver, chat_id, message_id).await?.as_deref() != Some(round)
  {
    lines.extend(round_lines(receiver, chat_id, message_id, round).await);
  }
  let timed: Vec<Timed> = lines
    .iter()
    .filter(|line| field(line, "kind") == "time")
    .filter_map(|line| serde_json::from_str(field(line, "text")).ok())
    .collect();
  let hooks: Vec<&Hook> = timed.iter().flat_map(|timed| &timed.hooks).collect();
  let (called, spoke) = match &kept {
    Some(kept) => (Some(kept.at), kept.at),
    None => (speak_called(&hooks, spoke).or(called.filter(|&at| at <= spoke)), spoke),
  };
  let by = called.unwrap_or(spoke);
  let mut entered: Vec<&Timed> = timed
    .iter()
    .filter(|timed| timed.entered_at.is_some_and(|entered| entered <= by))
    .collect();

  entered.sort_by_key(|timed| std::cmp::Reverse(timed.entered_at));

  // The latest words in that carry a part: a sound's words may have gone in after them.
  // A line let go answers the part that held it, which may have been written after the line.
  let parts = match &kept {
    Some(kept) => vec![kept.by],
    None => live::parts_before(db, chat_id, talk, message_id).await?,
  };
  let among = entered
    .iter()
    .find(|word| word.messages.iter().any(|message| parts.contains(message)))
    .map(|word| word.messages.as_slice());
  let found = part_answered(db, chat_id, &parts, among).await?;

  let Some((answers, part)) = found else { return Ok((None, None, false)) };
  let Some(ended) = part.ended_at else { return Ok((Some(answers), None, false)) };

  if rows::answered_aloud(db, chat_id, answers).await? {
    return Ok((Some(answers), None, false));
  }

  let word = entered.iter().find(|word| word.messages.contains(&answers));
  let received = word.and_then(|word| word.received_at);
  let recalled: i64 = hooks
    .iter()
    .filter(|hook| hook.hook != "behind" && received.is_some_and(|from| hook.at >= from) && hook.at <= by)
    .filter_map(|hook| hook.recall_ms)
    .sum();
  let moments = Moments {
    ended,
    quiet_ms: part.quiet_ms,
    hear_ms: part.hear_ms,
    kept_ms: part.kept_ms,
    entered: word.and_then(|word| word.entered_at),
    recall_ms: Some(recalled),
    tools: other_calls(&hooks, word.and_then(|word| word.entered_at), by),
    called,
    spoke,
    sounded,
    play_ms,
  };

  Ok((Some(answers), Some(moments.stages()), false))
}
