//! What a talk is looked back over by: what the code counts and the talk's lines (docs/messages.md, 「Looking back
//! over a talk」).

use std::collections::{BTreeMap, BTreeSet};

use receiver_policy::talk_review::TALK_REVIEW;
use serde_json::Value;

use crate::chat::live::{self, Part};
use crate::chat::shape::Reading;
use crate::receiver::{Receiver, rows};
use crate::{Fault, all};

/// A talk waiting to be looked back over, as its review row keeps it.
#[derive(Clone, Debug)]
pub struct Review {
  pub talk: String,
  pub room: i64,
  pub agent: String,
  pub account: i64,
  pub first_line: Option<i64>,
  pub opened_at: i64,
}

/// What was found in a talk someone spoke in.
#[derive(Debug, Default)]
pub struct Findings {
  /// What the code counts, a line each; numbers and codes alone.
  pub facts: Vec<String>,
  /// The talk's lines as a session reads them.
  pub lines: Vec<String>,
  /// How many earlier lines were left out.
  pub left_out: usize,
}

struct Row {
  id: i64,
  sent_at: i64,
  kind: Option<String>,
  live: Option<String>,
  deleted: bool,
}

impl Row {
  fn part(&self, talk: &str) -> Option<Part> {
    let live = self.live.as_deref().filter(|_| self.kind.as_deref() == Some(live::LIVE))?;

    serde_json::from_str::<Part>(live).ok().filter(|part| part.talk == talk)
  }

  fn said(&self) -> Option<Value> {
    let live = self.live.as_deref().filter(|_| self.kind.as_deref() == Some(live::SAID))?;

    serde_json::from_str(live).ok()
  }
}

struct Traced {
  kind: String,
  code: String,
  line: Option<i64>,
  detail: Value,
}

// The room's rows written after the talk opened and before the room's next talk did, in the order they were heard.
async fn window(receiver: &Receiver, review: &Review) -> Result<Vec<Row>, Fault> {
  let rows = all(
    receiver.db(),
    r#"SELECT "message_id", "sent_at", "kind", "live", "deleted_at" FROM "messages"
       WHERE "chat_id" = $1 AND "kind" IS DISTINCT FROM 'thinking' AND "live"::jsonb -> 'unwoken' IS NULL
         AND "rowid" > COALESCE((SELECT "rowid" FROM "messages" WHERE "chat_id" = $1 AND "message_id" = $2), 0)
         AND "rowid" <= COALESCE((SELECT "m"."rowid" FROM "live_talk_reviews" "r"
           JOIN "messages" "m" ON "m"."chat_id" = "r"."chat_id" AND "m"."message_id" = "r"."first_line"
           WHERE "r"."chat_id" = $1 AND "r"."opened_at" > $3 ORDER BY "r"."opened_at" LIMIT 1),
           9223372036854775807)
       ORDER BY "sent_at", "rowid""#,
    vec![review.room.into(), review.first_line.into(), review.opened_at.into()],
  )
  .await?;

  rows
    .iter()
    .map(|row| {
      Ok(Row {
        id: row.try_get("", "message_id")?,
        sent_at: row.try_get("", "sent_at")?,
        kind: row.try_get("", "kind")?,
        live: row.try_get("", "live")?,
        deleted: row.try_get::<Option<i64>>("", "deleted_at")?.is_some(),
      })
    })
    .collect()
}

async fn traced(receiver: &Receiver, talk: &str) -> Result<Vec<Traced>, Fault> {
  let rows = all(
    receiver.db(),
    r#"SELECT "kind", "code", "message_id", "detail" FROM "live_talk_traces" WHERE "talk" = $1 ORDER BY "id""#,
    vec![talk.into()],
  )
  .await?;

  rows
    .iter()
    .map(|row| {
      let detail: String = row.try_get("", "detail")?;

      Ok(Traced {
        kind: row.try_get("", "kind")?,
        code: row.try_get("", "code")?,
        line: row.try_get("", "message_id")?,
        detail: serde_json::from_str(&detail).unwrap_or_default(),
      })
    })
    .collect()
}

/// The talk's lines as they were spoken, the person's and the agent's, without the deleted ones.
pub async fn spoken_lines(receiver: &Receiver, review: &Review) -> Result<Vec<i64>, Fault> {
  let rows = window(receiver, review).await?;
  let spoken = rows
    .into_iter()
    .filter(|row| !row.deleted && matches!(row.kind.as_deref(), Some(live::LIVE | live::SAID)));

  Ok(spoken.map(|row| row.id).collect())
}

fn numbered(lines: &[i64]) -> String {
  lines.iter().map(i64::to_string).collect::<Vec<_>>().join(", ")
}

// What the traces tell: the lines taken back, what was refused or never said, and the voices.
fn of_traces(traces: &[Traced], facts: &mut Vec<String>) {
  let lines = |kind: &str| -> Vec<i64> {
    traces
      .iter()
      .filter(|trace| trace.kind == kind)
      .filter_map(|trace| trace.line)
      .collect()
  };
  let taken_back = lines("taken-back");

  if !taken_back.is_empty() {
    facts.push(format!("taken back before it was heard: message {}", numbered(&taken_back)));
  }

  for (kind, told) in [
    ("refused", "speak refused"),
    ("unsaid", "not said aloud"),
    ("voice-fault", "sound failed"),
  ] {
    let mut codes: BTreeMap<&str, usize> = BTreeMap::new();

    for trace in traces.iter().filter(|trace| trace.kind == kind) {
      *codes.entry(&trace.code).or_default() += 1;
    }

    for (code, count) in codes {
      let longest = longest_gap(traces.iter().filter(|trace| trace.kind == kind && trace.code == code));

      facts.push(format!("{told}: {code}, {count} time(s){longest}"));
    }
  }

  let voices: BTreeSet<String> = traces
    .iter()
    .filter(|trace| trace.kind == "voice")
    .map(|trace| match trace.detail["service"].as_i64() {
      Some(service) => format!("{} {service}", trace.code),
      None => trace.code.clone(),
    })
    .collect();

  if voices.len() > 1 {
    facts.push(format!(
      "the voice changed during the talk: {}",
      voices.into_iter().collect::<Vec<_>>().join(", ")
    ));
  }
}

// The longest gap of those faults, and the stage that added most of the wait before it; empty where none had one.
fn longest_gap<'a>(traces: impl Iterator<Item = &'a Traced>) -> String {
  let number = |trace: &Traced, name: &str| trace.detail[name].as_i64();
  let Some(trace) = traces
    .filter(|trace| number(trace, "gapMs").is_some())
    .max_by_key(|trace| number(trace, "gapMs"))
  else {
    return String::new();
  };
  let mut told = format!(", longest gap {}ms", number(trace, "gapMs").unwrap_or_default());
  // Each is a wait for the same piece, counted one stage further along, so the differences are each stage's own.
  let mut before = None;
  let mut late: Option<(&str, i64)> = None;

  for (name, stage) in [
    ("nodeWaitMs", "making the sound"),
    ("engineWaitMs", "the road from its node"),
    ("listenerWaitMs", "the road to the listener"),
  ] {
    let Some(waited) = number(trace, name) else { continue };
    let added = waited - before.unwrap_or_default();
    let stage = match (name, before) {
      ("engineWaitMs", None) => "making the sound or the road from its node",
      ("listenerWaitMs", None) => "anywhere up to the listener",
      _ => stage,
    };

    if late.is_none_or(|(_, most)| added > most) {
      late = Some((stage, added));
    }

    before = Some(waited);
  }

  if let (Some((stage, _)), Some(waited)) = (late, before) {
    told.push_str(&format!(" after a wait of {waited}ms, most of it added by {stage}"));
  }

  told
}

// How long each thing said waited for its answer: what was said on without an answer between counts as one.
fn waits(talk: &str, rows: &[Row], facts: &mut Vec<String>) {
  let mut heard: Vec<(i64, bool, i64)> = rows
    .iter()
    .filter(|row| !row.deleted)
    .filter_map(|row| match row.part(talk) {
      Some(part) => Some((part.ended_at.unwrap_or(row.sent_at), false, row.id)),
      None => row.said().map(|_| (row.sent_at, true, row.id)),
    })
    .collect();
  let mut waiting: Option<(i64, i64)> = None;

  heard.sort_by_key(|&(at, said, _)| (at, said));

  for (at, said, id) in heard {
    if !said {
      waiting = Some((at, id));
    } else if let Some((ended, part)) = waiting.take()
      && at - ended > TALK_REVIEW.late_ms
    {
      facts.push(format!("late answer: message {part} waited {}ms, answered by message {id}", at - ended));
    }
  }

  if let Some((_, part)) = waiting {
    facts.push(format!("no answer: message {part}"));
  }
}

// The words spoken over the agent's own, and the stages of each answer as its total and longest one.
fn of_rows(talk: &str, rows: &[Row], facts: &mut Vec<String>) {
  for row in rows {
    if let Some(cut) = row.part(talk).and_then(|part| part.cut) {
      facts.push(format!("spoken over: message {} by message {}", cut.message_id, row.id));
    }

    let Some(said) = row.said() else { continue };
    let Some(stages) = said["stages"].as_object() else { continue };
    let longest = stages
      .iter()
      .filter(|(name, _)| *name != "totalMs")
      .filter_map(|(name, spent)| Some((name.trim_end_matches("Ms"), spent.as_i64()?)))
      .max_by_key(|&(_, spent)| spent);

    if let (Some(total), Some((name, spent))) = (stages.get("totalMs").and_then(Value::as_i64), longest) {
      facts.push(format!("answer message {}: {total}ms to its sound, longest {name} {spent}ms", row.id));
    }
  }
}

/// What the talk left, none where nobody spoke in it.
pub async fn of(receiver: &Receiver, review: &Review) -> Result<Option<Findings>, Fault> {
  let mut rows = window(receiver, review).await?;
  let Some(last) = rows
    .iter()
    .filter_map(|row| Some(row.part(&review.talk)?.ended_at.unwrap_or(row.sent_at)))
    .max()
  else {
    return Ok(None);
  };

  rows.retain(|row| row.sent_at <= last + TALK_REVIEW.tail_ms);

  let traces = traced(receiver, &review.talk).await?;
  let mut facts = Vec::new();

  of_traces(&traces, &mut facts);
  waits(&review.talk, &rows, &mut facts);
  of_rows(&review.talk, &rows, &mut facts);

  // A line removed is read only where the talk's own trace says it was taken back unheard.
  let taken_back: BTreeSet<i64> = traces
    .iter()
    .filter(|trace| trace.kind == "taken-back")
    .filter_map(|trace| trace.line)
    .collect();

  rows.retain(|row| !row.deleted || taken_back.contains(&row.id));

  let left_out = rows.len().saturating_sub(TALK_REVIEW.lines_most);
  let mut messages = Vec::new();

  for row in &rows[left_out..] {
    messages.extend(rows::message(receiver.db(), review.room, row.id, "").await?);
  }

  let lines = Reading { receiver }.lines(&messages).await?;

  Ok(Some(Findings {
    facts,
    lines,
    left_out,
  }))
}
