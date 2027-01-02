//! A live voice talk on the record (docs/messages.md, 「The live talk」): the talks held open, and what is kept of
//! each part said in one.

use super::talk_floor;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::fill_marks;
use receiver_policy::roads::ROADS;
use receiver_ports::speech::WordMark;
use sea_orm::{DatabaseConnection, QueryResult};
use serde::{Deserialize, Serialize};

use crate::chat::live_sound::Connection;
use crate::chat::shape::said_words;
use crate::data_root::{inside, room_path};
use crate::group_talk::{group_name, unseated_name};
use crate::receiver::{Inbound, Receiver, hearing, word_times};
use crate::roads::providers::SaidBy;
use crate::{Fault, all, now_ms, one, run};

/// The kind of a part said in a live talk.
pub const LIVE: &str = "live";

/// The kind of an agent's line once it was heard sounding in a live talk, whose `sent_at` is that moment.
pub const SAID: &str = "live-said";

/// The kind of a sound that is no speech, heard in a live talk.
pub const SOUND: &str = "live-sound";

/// The kind of an agent's line taken back before it was heard, its words kept and marked deleted.
pub const TAKEN_BACK: &str = "live-taken-back";

// The code of a sound that is a device's speech.
const BACKGROUND_SPEECH: &str = "speech";

// The kind older rows of a live talk were handed on under.
const LIVE_HANDED: &str = "live-handed";

/// The samples a second of a talk's sound holds.
pub const SAMPLE_RATE: u64 = 16_000;

// How far from a sound a pause may begin and still be the one it was heard in.
const PAUSE_SLACK_MS: u64 = 200;

// How much later than its line's time a sound of the older records, which kept no samples, was heard.
const CLOCK_LAG_MS: i64 = 300;

// A lock for each sound being restored, kept while somebody holds it.
type Restores = HashMap<(i64, i64), Weak<tokio::sync::Mutex<()>>>;

// The talks held open at once.
const TALKS: usize = 64;

/// The agent's voice a part was said over: its message and how many seconds of it were heard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cut {
  pub message_id: i64,
  pub seconds: f64,
  /// Where in the line's words it was heard to, in UTF-16 code units; none where the line's length is unknown.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub at: Option<u64>,
}

/// How a part of a live talk was said.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Part {
  /// The silence between the speaker's part before and this one; none for a talk's first.
  pub after_ms: Option<u64>,
  /// Whether the speaker did not sound finished, or was speaking on already.
  pub more: bool,
  pub cut: Option<Cut>,
  /// Whether the engine has no more to tell of who said it; a line kept with no word of it is so.
  #[serde(default = "nothing_more")]
  pub settled: bool,
  /// The talk it was said in.
  #[serde(default)]
  pub talk: String,
  /// When its speaker stopped, in epoch milliseconds; a line kept without it has only when it began.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub ended_at: Option<i64>,
  /// How long after that the engine told it, and of that how long turning it into words took.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub quiet_ms: Option<i64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub hear_ms: Option<i64>,
  /// Whether the language it was heard in can be relied on; absent counts as true.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub language_sure: Option<bool>,
  /// Whether its words are in the language they were heard in; false where they may be another's.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub language_clear: Option<bool>,
  /// How long storing it took, from its turn among the talk's parts.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub kept_ms: Option<i64>,
  /// Whether the quiet after it has woken the talk's session.
  #[serde(default, skip_serializing_if = "std::ops::Not::not")]
  pub rested: bool,
  /// Whether it was not made out and woke nobody.
  #[serde(default, skip_serializing_if = "std::ops::Not::not")]
  pub unwoken: bool,
  /// Set where what was heard before it is told in one note.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub unmade: Option<Unmade>,
  /// The sounds heard before it that woke nobody.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub sounds: Vec<Unheard>,
  /// The hearing's number for it, by which the same part posted again is known.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub id: Option<i64>,
  /// The sample of all the talk's sound it ends before.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub end: Option<u64>,
  /// The sample of all the talk's sound it begins at.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub begin: Option<u64>,
  /// The pauses its speaker went on after, in the order made.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub pauses: Vec<Pause>,
}

/// How many parts before one woke nobody, and the times what was heard meanwhile spans, in epoch milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Unmade {
  pub count: usize,
  pub from: i64,
  pub to: i64,
}

/// A pause within a part.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pause {
  /// The sample of all the talk's sound it begins at.
  pub from: u64,
  /// Where in the part's words it stands, in UTF-16 code units.
  pub at: u64,
}

/// Where a sound stands inside a part's words.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Within {
  /// The hearing's number for the part.
  pub part: i64,
  /// The place in its words, in UTF-16 code units.
  pub at: u64,
}

/// Where in a part's words a sound heard `heard_ms` into its recording stands, in UTF-16 code units. By the
/// words' own times where `marks` holds them: before the first word whose middle is still to come. Else at a pause
/// begun beside it, or estimated by characters between the pauses and moved to the nearest word's beginning.
/// `pauses` are each the moment one began and its place in the words, in order.
pub fn place_in(
  words: &str,
  marks: &[WordMark],
  pauses: &[(u64, u64)],
  length_ms: u64,
  heard_ms: u64,
) -> u64 {
  let length = words.encode_utf16().count() as u64;
  let mut read = 0;
  let timed: Vec<(u64, u64)> = marks
    .iter()
    .filter_map(|mark| {
      let word = mark.text.trim();
      let at = read + words[read..].find(word).filter(|_| !word.is_empty())?;

      read = at + word.len();

      Some(((mark.start_ms + mark.end_ms) / 2, words[..at].encode_utf16().count() as u64))
    })
    .collect();

  if !timed.is_empty() {
    return match timed.iter().position(|(middle, _)| *middle > heard_ms) {
      Some(0) => 0,
      Some(next) => timed[next].1,
      None => length,
    };
  }

  if let Some((_, at)) = pauses.iter().rev().find(|(began, _)| began.abs_diff(heard_ms) <= PAUSE_SLACK_MS) {
    return (*at).min(length);
  }

  let (mut began, mut from) = (0, 0);
  let mut estimate = length;

  for &(ends, to) in pauses.iter().chain([&(length_ms, length)]) {
    if heard_ms < ends {
      estimate = from + to.saturating_sub(from) * (heard_ms - began) / (ends - began);
      break;
    }

    (began, from) = (ends, to);
  }

  word_starts(words)
    .into_iter()
    .min_by_key(|start| start.abs_diff(estimate))
    .unwrap_or_default()
}

/// `cut` with the place in the words said of the line's `text` it was heard to, by the words' own times where they are kept and
/// else by how much of the line's `length_ms` was heard.
pub async fn placed(
  db: &DatabaseConnection,
  room: i64,
  mut cut: Cut,
  text: &str,
  length_ms: Option<u64>,
) -> Cut {
  // The times are kept under the line's text whole.
  let marks = match word_times::kept_marks(db, (room, cut.message_id), text).await {
    Ok(marks) => marks.flatten().unwrap_or_default(),
    Err(why) => {
      eprintln!("chat {room}: the word times of a cut line were not read: {}", why.detail);
      Vec::new()
    }
  };
  let length = length_ms.or_else(|| marks.last().map(|mark| mark.end_ms));

  let heard_ms = (cut.seconds * 1_000.0) as u64;

  cut.at = length.map(|length| place_in(said_words(text), &marks, &[], length, heard_ms));
  cut
}

// Where a word of the words may be stood before, their end included: any character where they hold no space.
fn word_starts(words: &str) -> Vec<u64> {
  let spaced = words.contains(char::is_whitespace);
  let (mut at, mut after_space) = (0, true);
  let mut starts = Vec::new();

  for letter in words.chars() {
    if !spaced || (after_space && !letter.is_whitespace()) {
      starts.push(at);
    }

    after_space = letter.is_whitespace();
    at += letter.len_utf16() as u64;
  }

  starts.push(at);

  starts
}

// A kept part a sound may have been heard in.
struct Spoken {
  message: i64,
  sent_at: i64,
  words: String,
  seconds: Option<f64>,
  part: Part,
}

impl Spoken {
  // How far into the part's recording the sound was heard, and how long that runs, both in milliseconds; none
  // where it was not heard during it. By samples where both kept theirs, by their lines' times where neither did.
  fn heard(&self, noise: &Noise, sent_at: i64) -> Option<(u64, u64)> {
    let spoken = self.seconds.map(|seconds| (seconds * SAMPLE_RATE as f64) as u64);
    let sample = noise.at.or(noise.span.map(|(from, _)| from));
    let begin = self.part.begin.or_else(|| self.part.end?.checked_sub(spoken?));
    let (heard, length) = match (sample, begin) {
      (Some(sample), Some(begin)) => {
        let end = self.part.end.or_else(|| Some(begin + spoken?))?;
        let millis = |samples: u64| samples * 1_000 / SAMPLE_RATE;

        (millis(sample.checked_sub(begin)?), millis(end.saturating_sub(begin)))
      }
      (None, None) => {
        let heard = u64::try_from(sent_at - self.sent_at + CLOCK_LAG_MS).ok()?;

        (heard, (self.seconds? * 1_000.0) as u64)
      }
      _ => return None,
    };

    (heard < length).then_some((heard, length))
  }

  // The pauses by milliseconds into the recording.
  fn pauses(&self) -> Vec<(u64, u64)> {
    let Some(begin) = self.part.begin else {
      return Vec::new();
    };

    self
      .part
      .pauses
      .iter()
      .map(|pause| (pause.from.saturating_sub(begin) * 1_000 / SAMPLE_RATE, pause.at))
      .collect()
  }
}

/// One label of a sound, as the engine tells it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Label {
  pub name: String,
  pub code: String,
  pub score: f64,
}

/// What is kept of a sound heard in a live talk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Noise {
  pub talk: String,
  pub sounds: Vec<Label>,
  /// The talk's number for the voice, where it is a device's speech.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub voice: Option<i64>,
  /// The message its words were restored as.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub restored: Option<i64>,
  /// Whether it woke the room as it came; one that did not waits for the talk's next part.
  pub woke: bool,
  /// The hearing's number for it, as a part's.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub id: Option<i64>,
  /// The samples of all the talk's sound it begins at and ends before.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub span: Option<(u64, u64)>,
  /// The sample of all the talk's sound it is placed by: where nobody spoke longest as it was first heard.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub at: Option<u64>,
  /// Its place inside the part it was heard in, none for one between parts.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub within: Option<Within>,
}

impl Noise {
  pub fn names(&self) -> Vec<String> {
    self.sounds.iter().map(|label| label.name.clone()).collect()
  }

  /// Whether it is a device's speech, which is nobody's words and wakes nobody.
  pub fn background(&self) -> bool {
    background(&self.sounds)
  }
}

/// Whether a sound of these labels is a device's speech.
pub fn background(sounds: &[Label]) -> bool {
  sounds.iter().any(|label| label.code == BACKGROUND_SPEECH)
}

/// A sound that waits to be told: its message and the names of its labels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Unheard {
  pub message_id: i64,
  pub names: Vec<String>,
  /// When it was heard, told where it is read off the room and not kept under a part.
  #[serde(skip)]
  pub at: i64,
}

/// A line of the record as a live talk left it.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
  Part(Part),
  Sound(Noise),
}

fn nothing_more() -> bool {
  true
}

/// The line kept as a part of a live talk.
pub async fn keep_part(
  db: &DatabaseConnection,
  chat_id: i64,
  message_id: i64,
  part: &Part,
) -> Result<(), Fault> {
  keep_line(db, chat_id, message_id, LIVE, part).await
}

/// The line kept as a sound heard in a live talk.
pub async fn keep_sound(
  db: &DatabaseConnection,
  chat_id: i64,
  message_id: i64,
  noise: &Noise,
) -> Result<(), Fault> {
  keep_line(db, chat_id, message_id, SOUND, noise).await
}

async fn keep_line(
  db: &DatabaseConnection,
  chat_id: i64,
  message_id: i64,
  kind: &str,
  live: &impl Serialize,
) -> Result<(), Fault> {
  let live = serde_json::to_string(live).map_err(|why| Fault::new(why.to_string()))?;

  run(
    db,
    r#"UPDATE "messages" SET "kind" = $3, "live" = $4 WHERE "chat_id" = $1 AND "message_id" = $2"#,
    vec![chat_id.into(), message_id.into(), kind.into(), live.into()],
  )
  .await
  .map(drop)
}

fn read<T: serde::de::DeserializeOwned>(live: &str) -> Result<T, Fault> {
  serde_json::from_str(live).map_err(|why| Fault::new(why.to_string()))
}

/// What a live talk left of a line, none for a line that is neither a part nor a sound of one.
pub async fn line_of(
  db: &DatabaseConnection,
  chat_id: i64,
  message_id: i64,
) -> Result<Option<Line>, Fault> {
  let row = one(
    db,
    r#"SELECT "kind", "live" FROM "messages"
       WHERE "chat_id" = $1 AND "message_id" = $2 AND "live" IS NOT NULL AND "kind" IS DISTINCT FROM $3"#,
    vec![chat_id.into(), message_id.into(), SAID.into()],
  )
  .await?;
  let Some(row) = row else {
    return Ok(None);
  };
  let kind: Option<String> = row.try_get("", "kind")?;
  let live: String = row.try_get("", "live")?;

  Ok(Some(match kind.as_deref() {
    Some(SOUND) => Line::Sound(read(&live)?),
    _ => Line::Part(read(&live)?),
  }))
}

/// The live talk a line of the given kind was said or heard in, the same for every seat of a talk of several;
/// none for a line of no talk. An agent's line keeps no name, so it is the talk that stood when it was spoken.
pub async fn talk_of(
  db: &DatabaseConnection,
  chat_id: i64,
  message_id: i64,
  kind: Option<&str>,
) -> Result<Option<String>, Fault> {
  if !matches!(kind, Some(LIVE | LIVE_HANDED | SOUND | SAID | TAKEN_BACK)) {
    return Ok(None);
  }

  let row = one(
    db,
    r#"SELECT "live"::jsonb ->> 'talk' AS "talk", "agent_name",
         COALESCE(("live"::jsonb ->> 'spokeAt')::bigint, "sent_at") AS "spoke_at"
       FROM "messages" WHERE "chat_id" = $1 AND "message_id" = $2"#,
    vec![chat_id.into(), message_id.into()],
  )
  .await?;
  let Some(row) = row else {
    return Ok(None);
  };

  let name: Option<String> = match kind {
    Some(SAID | TAKEN_BACK) => {
      standing_at(db, chat_id, row.try_get("", "agent_name")?, row.try_get("", "spoke_at")?).await?
    }
    _ => row.try_get("", "talk")?,
  };

  Ok(name.filter(|name| !name.is_empty()).map(|name| unseated_name(&name).to_owned()))
}

// The talk of several open in the room at that moment, else the talk of the agent's there opened last by then.
async fn standing_at(
  db: &DatabaseConnection,
  chat_id: i64,
  agent: Option<String>,
  at: i64,
) -> Result<Option<String>, Fault> {
  let several = one(
    db,
    r#"SELECT "id" FROM "group_talks"
       WHERE "chat_id" = $1 AND "opened_at" <= $2 AND ("ended_at" IS NULL OR "ended_at" >= $2)
       ORDER BY "opened_at" DESC LIMIT 1"#,
    vec![chat_id.into(), at.into()],
  )
  .await?;

  if let Some(row) = several {
    return Ok(Some(group_name(chat_id, row.try_get("", "id")?)));
  }

  let of_one = one(
    db,
    r#"SELECT "talk" FROM "live_talk_reviews" WHERE "chat_id" = $1 AND "agent" = $2 AND "opened_at" <= $3
       ORDER BY "opened_at" DESC LIMIT 1"#,
    vec![chat_id.into(), agent.into(), at.into()],
  )
  .await?;

  Ok(of_one.map(|row| row.try_get("", "talk")).transpose()?)
}

/// The given lines of a room marked taken back and deleted, those not deleted before: their numbers, in order.
pub async fn keep_taken_back(
  db: &DatabaseConnection,
  chat_id: i64,
  message_ids: &[i64],
) -> Result<Vec<i64>, Fault> {
  let at = now_ms();
  let mut marked = vec![];

  for message_id in message_ids {
    let changed = run(
      db,
      r#"UPDATE "messages" SET "kind" = $4, "deleted_at" = $3
         WHERE "chat_id" = $1 AND "message_id" = $2 AND "deleted_at" IS NULL"#,
      vec![chat_id.into(), (*message_id).into(), at.into(), TAKEN_BACK.into()],
    )
    .await?;

    if changed > 0 {
      marked.push(*message_id);
    }
  }

  Ok(marked)
}

/// A line an agent said, by when it was sent, with what is kept of its sounding once it was heard.
pub struct SaidLine {
  pub sent_at: i64,
  pub kept: Option<String>,
}

/// The agent's standing line of that number, one of no other kind.
pub async fn said_line(
  db: &DatabaseConnection,
  chat_id: i64,
  message_id: i64,
  agent: &str,
) -> Result<Option<SaidLine>, Fault> {
  let row = one(
    db,
    r#"SELECT "sent_at", "live" FROM "messages"
       WHERE "chat_id" = $1 AND "message_id" = $2 AND "agent_name" = $3 AND "deleted_at" IS NULL
         AND ("kind" IS NULL OR "kind" = $4)"#,
    vec![chat_id.into(), message_id.into(), agent.into(), SAID.into()],
  )
  .await?;

  row
    .map(|row| {
      Ok(SaidLine {
        sent_at: row.try_get("", "sent_at")?,
        kept: row.try_get("", "live")?,
      })
    })
    .transpose()
}

/// The line timed by when it was heard, its place as a read position counts it left where it was written.
pub async fn keep_said(
  db: &DatabaseConnection,
  chat_id: i64,
  message_id: i64,
  sent_at: i64,
  kept: &impl Serialize,
) -> Result<(), Fault> {
  let kept = serde_json::to_string(kept).map_err(|why| Fault::new(why.to_string()))?;

  run(
    db,
    r#"UPDATE "messages" SET "kind" = $3, "live" = $4, "sent_at" = $5 WHERE "chat_id" = $1 AND "message_id" = $2
         AND "kind" IS NULL AND "deleted_at" IS NULL"#,
    vec![chat_id.into(), message_id.into(), SAID.into(), kept.into(), sent_at.into()],
  )
  .await
  .map(drop)
}

/// A line said aloud and then said again, ordered by when it is now heard.
pub async fn retime_said(
  db: &DatabaseConnection,
  chat_id: i64,
  message_id: i64,
  sent_at: i64,
) -> Result<(), Fault> {
  run(
    db,
    r#"UPDATE "messages" SET "sent_at" = $3 WHERE "chat_id" = $1 AND "message_id" = $2 AND "kind" = $4
         AND "deleted_at" IS NULL"#,
    vec![chat_id.into(), message_id.into(), sent_at.into(), SAID.into()],
  )
  .await
  .map(drop)
}

/// The talk's parts written before the line, the latest written first.
pub async fn parts_before(
  db: &DatabaseConnection,
  chat_id: i64,
  talk: &str,
  line: i64,
) -> Result<Vec<i64>, Fault> {
  let rows = all(
    db,
    r#"SELECT "p"."message_id" FROM "messages" "p"
       JOIN "messages" "l" ON "l"."chat_id" = $1 AND "l"."message_id" = $2
       WHERE "p"."chat_id" = $1 AND "p"."kind" = $3 AND "p"."live"::jsonb ->> 'talk' = $4
         AND "p"."deleted_at" IS NULL AND "p"."rowid" < "l"."rowid"
       ORDER BY "p"."rowid" DESC LIMIT 20"#,
    vec![chat_id.into(), line.into(), LIVE.into(), talk.into()],
  )
  .await?;

  rows.iter().map(|row| Ok(row.try_get("", "message_id")?)).collect()
}

/// The part taken as rested, once: where it is the talk's last, its speaker did not sound finished and no agent
/// has said anything since but the lines `held`, which nobody heard.
pub async fn rest(
  db: &DatabaseConnection,
  chat_id: i64,
  talk: &str,
  message_id: i64,
  held: &[i64],
) -> Result<bool, Fault> {
  let Some(Line::Part(part)) = line_of(db, chat_id, message_id).await? else {
    return Ok(false);
  };

  if !part.more || part.rested || part.talk != talk {
    return Ok(false);
  }

  let since = all(
    db,
    r#"SELECT "s"."message_id" FROM "messages" "s"
       JOIN "messages" "p" ON "p"."chat_id" = $1 AND "p"."message_id" = $2
       WHERE "s"."chat_id" = $1 AND "s"."rowid" > "p"."rowid" AND "s"."deleted_at" IS NULL
         AND "s"."kind" IS DISTINCT FROM 'thinking'
         AND (("s"."kind" = $3 AND "s"."live"::jsonb ->> 'talk' = $4 AND "s"."live"::jsonb -> 'unwoken' IS NULL)
           OR "s"."agent_name" IS NOT NULL)"#,
    vec![chat_id.into(), message_id.into(), LIVE.into(), talk.into()],
  )
  .await?;

  for row in &since {
    if !held.contains(&row.try_get("", "message_id")?) {
      return Ok(false);
    }
  }

  keep_part(
    db,
    chat_id,
    message_id,
    &Part {
      rested: true,
      ..part
    },
  )
  .await?;

  Ok(true)
}

/// The room's sounds that woke nobody and were kept after its last part that woke was, oldest first: those of
/// `talk` and after its last such part, where one is named. A device's speech is none of them.
pub async fn held_sounds(
  db: &DatabaseConnection,
  chat_id: i64,
  talk: Option<&str>,
) -> Result<Vec<Unheard>, Fault> {
  // The last part's row is found first, so only the sounds after it are read.
  let mut values = vec![chat_id.into(), SOUND.into(), LIVE.into()];
  let sql = match talk {
    Some(talk) => {
      values.push(talk.into());
      r#"SELECT "message_id", "live", "sent_at" FROM "messages"
         WHERE "chat_id" = $1 AND "kind" = $2 AND "live" IS NOT NULL AND "live"::jsonb ->> 'talk' = $4
           AND "deleted_at" IS NULL
           AND "rowid" > COALESCE((SELECT "rowid" FROM "messages"
             WHERE "chat_id" = $1 AND "kind" = $3 AND "live" IS NOT NULL AND "live"::jsonb ->> 'talk' = $4
               AND "live"::jsonb -> 'unwoken' IS NULL
             ORDER BY "rowid" DESC LIMIT 1), 0)
         ORDER BY "sent_at", "rowid""#
    }
    None => {
      r#"SELECT "message_id", "live", "sent_at" FROM "messages"
         WHERE "chat_id" = $1 AND "kind" = $2 AND "live" IS NOT NULL AND "deleted_at" IS NULL
           AND "rowid" > COALESCE((SELECT "rowid" FROM "messages"
             WHERE "chat_id" = $1 AND "kind" = $3 AND "live" IS NOT NULL AND "live"::jsonb -> 'unwoken' IS NULL
             ORDER BY "rowid" DESC LIMIT 1), 0)
         ORDER BY "sent_at", "rowid""#
    }
  };
  let rows = all(db, sql, values).await?;
  let mut held = Vec::new();

  for row in &rows {
    let noise: Noise = read(&row.try_get::<String>("", "live")?)?;

    if !noise.woke && !noise.background() {
      held.push(Unheard {
        message_id: row.try_get("", "message_id")?,
        names: noise.names(),
        at: row.try_get("", "sent_at")?,
      });
    }
  }

  Ok(held)
}

// What the hearing takes of the lines said before: how many, and the characters of each.
const HEARD_AFTER: i64 = 3;
const HEARD_AFTER_CHARS: usize = 200;

/// The last words the sender was heard saying in a talk, a line recognised as a voice other than `own` or heard in a
/// language not sure or not clear left out: the latest of that room, else of any.
pub async fn last_heard(
  db: &DatabaseConnection,
  room: i64,
  sender: i64,
  own: &str,
) -> Result<Option<String>, Fault> {
  let row = one(
    db,
    r#"SELECT "transcript" FROM "messages"
       WHERE "sender_id" = $1 AND "kind" = $2 AND "deleted_at" IS NULL AND "transcript" <> ''
         AND COALESCE("heard_speaker", $4) = $4
         AND "live"::jsonb ->> 'languageSure' IS DISTINCT FROM 'false'
         AND "live"::jsonb ->> 'languageClear' IS DISTINCT FROM 'false'
       ORDER BY "chat_id" = $3 DESC, "sent_at" DESC, "rowid" DESC LIMIT 1"#,
    vec![sender.into(), LIVE.into(), room.into(), own.into()],
  )
  .await?;

  row.map(|row| Ok(heard_after(&row.try_get::<String>("", "transcript")?))).transpose()
}

fn heard_after(words: &str) -> String {
  words.chars().take(HEARD_AFTER_CHARS).collect()
}

/// The lines the talk's hearing is told of, oldest first: what its speaker was last heard saying, then the words of
/// the last lines the talk's agent said in its room, none the talk's floor holds unsounded.
pub async fn lately_said(db: &DatabaseConnection, talk: &Talk) -> Result<Vec<String>, Fault> {
  let chat_id = talk.room;
  let held: Vec<i64> = talk.floor.held().iter().filter_map(|line| line.message).collect();
  let rows = all(
    db,
    r#"SELECT "message_id", "text" FROM "messages"
       WHERE "chat_id" = $1 AND "agent_name" = $2 AND "deleted_at" IS NULL
         AND ("kind" IS NULL OR "kind" = $3) AND "text" NOT IN ('', $4, $5)
       ORDER BY "sent_at" DESC, "rowid" DESC LIMIT $6"#,
    vec![
      chat_id.into(),
      talk.supervisor.as_str().into(),
      SAID.into(),
      ROADS.marks.voice.as_str().into(),
      ROADS.marks.picture.as_str().into(),
      (HEARD_AFTER + held.len() as i64).into(),
    ],
  )
  .await?;
  let mut heard = Vec::with_capacity(rows.len());

  for row in &rows {
    let message: i64 = row.try_get("", "message_id")?;

    if !held.contains(&message) {
      heard.push((message, row.try_get::<String>("", "text")?));
    }
  }

  heard.truncate(HEARD_AFTER as usize - usize::from(talk.heard_last.is_some()));

  let mut lines: Vec<String> = talk.heard_last.iter().cloned().collect();

  for (message, text) in heard.into_iter().rev() {
    let text = hearing::unmarked(db, chat_id, message, text).await?;

    lines.push(heard_after(&text));
  }

  Ok(lines)
}

/// A kept part's message and who it was labelled as said by.
pub struct KeptPart {
  pub message_id: i64,
  pub speaker: Option<String>,
  pub unknown: Option<i64>,
}

/// The talk's part the hearing numbered `id`, one since taken out of the room included.
pub async fn kept_part(
  db: &DatabaseConnection,
  chat_id: i64,
  talk: &str,
  id: i64,
) -> Result<Option<KeptPart>, Fault> {
  let row = one(
    db,
    r#"SELECT "message_id", "heard_speaker", "heard_unknown" FROM "messages"
       WHERE "chat_id" = $1 AND "kind" = $2 AND "live"::jsonb ->> 'talk' = $3
         AND ("live"::jsonb ->> 'id')::bigint = $4 LIMIT 1"#,
    vec![chat_id.into(), LIVE.into(), talk.into(), id.into()],
  )
  .await?;

  row
    .map(|row| {
      Ok(KeptPart {
        message_id: row.try_get("", "message_id")?,
        speaker: row.try_get("", "heard_speaker")?,
        unknown: row.try_get("", "heard_unknown")?,
      })
    })
    .transpose()
}

/// The message the talk already keeps this sound as: one of the same number, or one of a same name that lies over
/// its span, which is the same sound heard again. Two devices' voices may speak over one another, so a device's
/// speech is known by its number alone.
pub async fn kept_sound(
  db: &DatabaseConnection,
  chat_id: i64,
  noise: &Noise,
) -> Result<Option<i64>, Fault> {
  let rows = all(
    db,
    r#"SELECT "message_id", "live" FROM "messages"
       WHERE "chat_id" = $1 AND "kind" = $2 AND "live"::jsonb ->> 'talk' = $3
       ORDER BY "rowid" DESC LIMIT 20"#,
    vec![chat_id.into(), SOUND.into(), noise.talk.clone().into()],
  )
  .await?;
  let names = noise.names();

  for row in &rows {
    let kept: Noise = read(&row.try_get::<String>("", "live")?)?;
    let numbered = noise.id.is_some() && kept.id == noise.id;
    let over = matches!((noise.span, kept.span), (Some((from, to)), Some((began, ended))) if from < ended && began < to)
      && !noise.background()
      && kept.names().iter().any(|name| names.contains(name));

    if numbered || over {
      return Ok(Some(row.try_get("", "message_id")?));
    }
  }

  Ok(None)
}

/// Gives each sound heard during a kept part of its talk its place inside that part, for the sounds of one room's
/// talk or of every talk; answered with the room and number of each sound whose place changed.
pub async fn place_sounds(
  db: &DatabaseConnection,
  talk: Option<(i64, &str)>,
) -> Result<Vec<(i64, i64)>, Fault> {
  let sounds = talk_rows(db, SOUND, talk).await?;

  if sounds.is_empty() {
    return Ok(Vec::new());
  }

  let mut parts: HashMap<(i64, String), Vec<Spoken>> = HashMap::new();

  for row in talk_rows(db, LIVE, talk).await? {
    let message = row.try_get("", "message_id")?;
    let room: i64 = row.try_get("", "chat_id")?;
    let part: Part = match read(&row.try_get::<String>("", "live")?) {
      Ok(part) => part,
      Err(why) => {
        eprintln!("chat {room}: live part {message} could not be read: {}", why.detail);
        continue;
      }
    };
    let words: Option<String> = row.try_get("", "transcript")?;

    if let Some(words) = words.filter(|words| !words.is_empty())
      && part.id.is_some()
    {
      parts.entry((room, part.talk.clone())).or_default().push(Spoken {
        message,
        sent_at: row.try_get("", "sent_at")?,
        words,
        seconds: row.try_get("", "voice_seconds")?,
        part,
      });
    }
  }

  let mut placed = Vec::new();

  for row in &sounds {
    let message = row.try_get("", "message_id")?;
    let room: i64 = row.try_get("", "chat_id")?;
    let sent_at = row.try_get("", "sent_at")?;
    let noise: Noise = match read(&row.try_get::<String>("", "live")?) {
      Ok(noise) => noise,
      Err(why) => {
        eprintln!("chat {room}: live sound {message} could not be read: {}", why.detail);
        continue;
      }
    };
    let during = parts
      .get(&(room, noise.talk.clone()))
      .into_iter()
      .flatten()
      .filter_map(|spoken| Some((spoken, spoken.heard(&noise, sent_at)?)))
      .max_by_key(|(spoken, _)| (spoken.sent_at, spoken.message));
    let Some((spoken, (heard_ms, length_ms))) = during else {
      continue;
    };
    let marks = word_times::kept_marks(db, (room, spoken.message), &spoken.words).await?.flatten();
    let marks = marks.unwrap_or_default();
    let within = spoken.part.id.map(|part| Within {
      part,
      at: place_in(&spoken.words, &marks, &spoken.pauses(), length_ms, heard_ms),
    });

    if within != noise.within {
      keep_within(db, (room, message), within).await?;
      placed.push((room, message));
    }
  }

  Ok(placed)
}

/// [`place_sounds`], each sound whose place changed told as changed. A failure is logged: the sounds keep the
/// places they had.
pub async fn place(receiver: &Receiver, talk: Option<(i64, &str)>) {
  match place_sounds(receiver.db(), talk).await {
    Ok(placed) => {
      for (room, message) in placed {
        receiver.news().publish(&crate::events::message_changed(room, message));
      }
    }
    Err(why) => eprintln!("bmo-receiver: the sounds of live talks were not placed: {}", why.detail),
  }
}

// The standing rows of one kind, of one room's talk or of every talk.
async fn talk_rows(
  db: &DatabaseConnection,
  kind: &str,
  talk: Option<(i64, &str)>,
) -> Result<Vec<QueryResult>, Fault> {
  let mut sql = String::from(
    r#"SELECT "chat_id", "message_id", "sent_at", "transcript", "voice_seconds", "live" FROM "messages"
       WHERE "kind" = $1 AND "deleted_at" IS NULL AND "live" IS NOT NULL"#,
  );
  let mut values = vec![kind.into()];

  if let Some((room, talk)) = talk {
    sql.push_str(r#" AND "chat_id" = $2 AND "live"::jsonb ->> 'talk' = $3"#);
    values.extend([room.into(), talk.into()]);
  }

  all(db, &sql, values).await
}

// Writes the place alone: others write the rest of what is kept of a sound.
async fn keep_within(
  db: &DatabaseConnection,
  (room, message): (i64, i64),
  within: Option<Within>,
) -> Result<(), Fault> {
  let within = serde_json::to_string(&within).map_err(|why| Fault::new(why.to_string()))?;

  run(
    db,
    r#"UPDATE "messages" SET "live" = jsonb_set("live"::jsonb, '{within}', $3::jsonb)::text
       WHERE "chat_id" = $1 AND "message_id" = $2"#,
    vec![room.into(), message.into(), within.into()],
  )
  .await
  .map(drop)
}

/// Writes the cut its words made, alone among what is kept of them.
pub async fn keep_cut(
  db: &DatabaseConnection,
  (room, message): (i64, i64),
  cut: &Cut,
) -> Result<(), Fault> {
  let cut = serde_json::to_string(cut).map_err(|why| Fault::new(why.to_string()))?;

  run(
    db,
    r#"UPDATE "messages" SET "live" = jsonb_set("live"::jsonb, '{cut}', $3::jsonb)::text
       WHERE "chat_id" = $1 AND "message_id" = $2"#,
    vec![room.into(), message.into(), cut.into()],
  )
  .await
  .map(drop)
}

/// Removes the recording of a deleted message of a live talk, and for a part those of the sounds placed inside it,
/// each of which is told as changed. What could not be removed is logged: the delete stands either way.
pub async fn forget_recordings(receiver: &Receiver, chat_id: i64, message_id: i64) {
  if let Err(why) = forgotten(receiver, chat_id, message_id).await {
    eprintln!(
      "chat {chat_id}: the recording of deleted message {message_id} was not removed: {}",
      why.detail
    );
  }
}

async fn forgotten(receiver: &Receiver, chat_id: i64, message_id: i64) -> Result<(), Fault> {
  let db = receiver.db();
  let folder = room_path(&receiver.data_root().collected(), chat_id);
  let inner = all(
    db,
    r#"SELECT "s"."message_id" FROM "messages" "p"
       JOIN "messages" "s" ON "s"."chat_id" = "p"."chat_id" AND "s"."kind" = $3
         AND "s"."live"::jsonb ->> 'talk' = "p"."live"::jsonb ->> 'talk'
         AND "s"."live"::jsonb -> 'within' ->> 'part' = "p"."live"::jsonb ->> 'id'
       WHERE "p"."chat_id" = $1 AND "p"."message_id" = $2 AND "p"."kind" = $4"#,
    vec![chat_id.into(), message_id.into(), SOUND.into(), LIVE.into()],
  )
  .await?;

  forget_recording(db, &folder, chat_id, message_id).await?;

  for row in &inner {
    let sound = row.try_get("", "message_id")?;

    forget_recording(db, &folder, chat_id, sound).await?;
    receiver.news().publish(&crate::events::message_changed(chat_id, sound));
  }

  Ok(())
}

// The files of one message of a live talk and their rows; a file outside the room's folder is left where it is.
async fn forget_recording(
  db: &DatabaseConnection,
  folder: &Path,
  chat_id: i64,
  message_id: i64,
) -> Result<(), Fault> {
  let rows = all(
    db,
    r#"SELECT "f"."id", "f"."stored_path" FROM "collected_items" "f"
       JOIN "messages" "m" ON "m"."chat_id" = "f"."chat_id" AND "m"."message_id" = "f"."message_id"
       WHERE "f"."chat_id" = $1 AND "f"."message_id" = $2 AND "m"."kind" IN ($3, $4, $5)"#,
    vec![chat_id.into(), message_id.into(), LIVE.into(), LIVE_HANDED.into(), SOUND.into()],
  )
  .await?;

  for row in &rows {
    let stored: Option<String> = row.try_get("", "stored_path")?;

    if let Some(file) = stored.and_then(|stored| inside(folder, &stored)) {
      std::fs::remove_file(file).map_err(|why| Fault::new(why.to_string()))?;
    }

    let id: i64 = row.try_get("", "id")?;

    run(db, r#"DELETE FROM "collected_items" WHERE "id" = $1"#, vec![id.into()]).await?;
  }

  Ok(())
}

/// The sample of all the talk's sound its kept parts reach, 0 before the first.
pub async fn kept_to(db: &DatabaseConnection, chat_id: i64, talk: &str) -> Result<u64, Fault> {
  let row = one(
    db,
    r#"SELECT MAX(("live"::jsonb ->> 'end')::bigint) AS "to" FROM "messages"
       WHERE "chat_id" = $1 AND "kind" = $2 AND "live"::jsonb ->> 'talk' = $3"#,
    vec![chat_id.into(), LIVE.into(), talk.into()],
  )
  .await?;
  let to: Option<i64> = row.map(|row| row.try_get("", "to")).transpose()?.flatten();

  Ok(to.and_then(|to| u64::try_from(to).ok()).unwrap_or_default())
}

/// When the talk's speaker last stopped, in a part that woke; none before the first.
pub async fn last_said(db: &DatabaseConnection, chat_id: i64, talk: &str) -> Result<Option<i64>, Fault> {
  let row = one(
    db,
    r#"SELECT MAX(COALESCE(("live"::jsonb ->> 'endedAt')::bigint, "sent_at")) AS "at" FROM "messages"
       WHERE "chat_id" = $1 AND "kind" = $2 AND "live"::jsonb ->> 'talk' = $3
         AND "live"::jsonb -> 'unwoken' IS NULL"#,
    vec![chat_id.into(), LIVE.into(), talk.into()],
  )
  .await?;

  Ok(row.map(|row| row.try_get("", "at")).transpose()?.flatten())
}

/// When the first of `messages` was asked: where one is a part of a live talk the moment its speaker stopped, else
/// when it was sent.
pub async fn asked_at(db: &DatabaseConnection, messages: &[Inbound]) -> Option<i64> {
  let mut first: Option<i64> = None;

  for message in messages {
    let ended = match line_of(db, message.chat_id, message.message_id).await {
      Ok(Some(Line::Part(part))) => part.ended_at,
      _ => None,
    };
    let at = ended.unwrap_or(message.sent_at);

    first = Some(first.map_or(at, |first| first.min(at)));
  }

  first
}

/// Whether a part of a live talk is among `messages`, whichever rooms they are of; a sound is none, and so is a line
/// not read.
pub async fn holds_part(db: &DatabaseConnection, messages: &[Inbound]) -> bool {
  for message in messages {
    if matches!(line_of(db, message.chat_id, message.message_id).await, Ok(Some(Line::Part(_)))) {
      return true;
    }
  }

  false
}

/// The held lines as the agent is told them.
pub fn held_items(lines: &[talk_floor::Held]) -> String {
  let lane = &CHAT_ROUND.live_lane;
  let items: Vec<String> = lines
    .iter()
    .map(|line| match line.message {
      Some(message) => {
        fill_marks(&lane.held_item, &[("message", &message.to_string()), ("words", &line.words)])
      }
      None => fill_marks(&lane.held_draft, &[("words", &line.words)]),
    })
    .collect();

  items.join("; ")
}

/// The line under a part said to its end, by what it finds of the agent's lines in its talk.
pub fn asked_of(talk: Option<&Talk>) -> String {
  let lane = &CHAT_ROUND.live_lane;

  match talk.map(|talk| talk.floor.standing()) {
    Some(talk_floor::Standing::Held(lines)) => fill_marks(&lane.held, &[("lines", &held_items(&lines))]),
    Some(talk_floor::Standing::Answered) => lane.answer_new.clone(),
    Some(talk_floor::Standing::Clear) | None => lane.answer_first.clone(),
  }
}

/// The line under a part, by the first words `said` of its answer where any were.
pub fn line_under(talk: Option<&Talk>, said: Option<&str>) -> String {
  let Some(words) = said else { return asked_of(talk) };
  let lane = &CHAT_ROUND.live_lane;
  let line = fill_marks(&lane.first_said, &[("words", words)]);

  match talk.map(|talk| talk.floor.standing()) {
    Some(talk_floor::Standing::Held(lines)) => {
      format!("{line}\n{}", fill_marks(&lane.held, &[("lines", &held_items(&lines))]))
    }
    _ => line,
  }
}

/// The one line `agent` is asked by where a part among `messages` was said to its end.
pub async fn answer_first(
  receiver: &Receiver,
  agent: &str,
  messages: &[Inbound],
) -> Result<Option<String>, Fault> {
  // Words another server heard are no part here, so a stop they made is told beside them.
  if let Some(line) = crate::group_talk::far_cut_line(receiver, agent, messages) {
    return Ok(Some(line));
  }

  for message in messages.iter().rev() {
    if let Some(Line::Part(Part { more, .. })) =
      line_of(receiver.db(), message.chat_id, message.message_id).await?
      && (!more || receiver.group_talks().seats(message.chat_id, agent))
    {
      let turn = match crate::group_talk::turn_line(receiver, message.chat_id, agent) {
        Some(turn) => turn,
        None => {
          // Parts handed over together may each have had theirs said.
          let mut heard = Vec::new();

          for one in messages.iter().filter(|one| one.chat_id == message.chat_id) {
            heard.extend(super::first_words::said(receiver, one.chat_id, agent, one.message_id).await);
          }

          let said = (!heard.is_empty()).then(|| heard.join(" "));
          let talk = receiver.live_talks().talk_in(message.chat_id, agent);

          line_under(talk.as_deref(), said.as_deref())
        }
      };

      return Ok(Some(match receiver.talk_lanes().missed(message.chat_id, agent) {
        true => format!("{turn}\n{}", CHAT_ROUND.live_lane.missed),
        false => turn,
      }));
    }
  }

  Ok(None)
}

/// The sounds that the parts among `messages` name as heard before them.
pub async fn told_by(db: &DatabaseConnection, messages: &[Inbound]) -> Result<HashSet<i64>, Fault> {
  let mut told = HashSet::new();

  for message in messages {
    if let Some(Line::Part(part)) = line_of(db, message.chat_id, message.message_id).await? {
      told.extend(part.sounds.iter().map(|sound| sound.message_id));
    }
  }

  Ok(told)
}

/// The lines among `messages` of one room that were said or heard in a live talk.
pub async fn live_lines(
  db: &DatabaseConnection,
  chat_id: i64,
  messages: &[Inbound],
) -> Result<HashSet<i64>, Fault> {
  lines_of(db, chat_id, messages, &[LIVE, LIVE_HANDED, SOUND]).await
}

/// The lines among `messages` of one room that are sounds of a live talk.
pub async fn sound_lines(
  db: &DatabaseConnection,
  chat_id: i64,
  messages: &[Inbound],
) -> Result<HashSet<i64>, Fault> {
  lines_of(db, chat_id, messages, &[SOUND]).await
}

/// The lines among `messages` of one room that are a device's speech, which no hand-over of a talk tells.
pub async fn background_lines(
  db: &DatabaseConnection,
  chat_id: i64,
  messages: &[Inbound],
) -> Result<HashSet<i64>, Fault> {
  let mut background = HashSet::new();

  for message_id in sound_lines(db, chat_id, messages).await? {
    if let Some(Line::Sound(noise)) = line_of(db, chat_id, message_id).await?
      && noise.background()
    {
      background.insert(message_id);
    }
  }

  Ok(background)
}

async fn lines_of(
  db: &DatabaseConnection,
  chat_id: i64,
  messages: &[Inbound],
  kinds: &[&str],
) -> Result<HashSet<i64>, Fault> {
  let Some(first) = messages.iter().map(|message| message.sent_at).min() else {
    return Ok(HashSet::new());
  };
  let marks: Vec<String> = (0..kinds.len()).map(|at| format!("${}", at + 3)).collect();
  let sql = format!(
    r#"SELECT "message_id" FROM "messages" WHERE "chat_id" = $1 AND "sent_at" >= $2 AND "kind" IN ({})"#,
    marks.join(", ")
  );
  let mut values = vec![chat_id.into(), first.into()];

  values.extend(kinds.iter().map(|&kind| kind.into()));

  let rows = all(db, &sql, values).await?;

  rows.iter().map(|row| Ok(row.try_get("", "message_id")?)).collect()
}

/// A live talk held open: who speaks in it, in which room and to whom.
pub struct Talk {
  /// The name it is held under, set as it opens.
  pub key: String,
  pub room: i64,
  pub account: i64,
  pub supervisor: String,
  /// The sender its parts are kept under, the name beside them and who the room's other providers are told said
  /// them.
  pub sender_id: i64,
  pub name: String,
  pub said_by: SaidBy,
  /// What the agent talked to is called by.
  pub called: Vec<String>,
  /// What its speaker was last heard saying as it opened.
  pub heard_last: Option<String>,
  /// Held while a part is kept and handed to the room, so a talk's parts go in one at a time.
  pub order: Arc<tokio::sync::Mutex<()>>,
  pub floor: talk_floor::Floor,
}

struct Open {
  name: String,
  talk: Arc<Talk>,
  // When its listener was last said to be connected, and when a word was last said in it.
  renewed: i64,
  said: i64,
  // The connection the agent's voice goes to its listener over, where it made one.
  sound: Option<Arc<Connection>>,
}

// The talks held open, and the ones let go whose end is still to come, each under its ticket.
#[derive(Default)]
struct Held {
  open: VecDeque<Open>,
  parked: Vec<(u64, String, Arc<Talk>)>,
  tickets: u64,
  // Until when each room's talk last let go is waited for.
  released: HashMap<i64, i64>,
}

/// The spans a talk counts as standing by, in milliseconds.
#[derive(Clone, Copy, Debug)]
pub struct Spans {
  pub lease: i64,
  pub idle: i64,
  pub grace: i64,
  pub away: i64,
}

/// What opening a talk left behind.
pub struct Opened {
  pub name: String,
  pub talk: Arc<Talk>,
  /// The room left with no talk where the oldest was let go to make room, and that talk.
  pub evicted: Option<(Arc<Talk>, bool)>,
}

/// A talk let go: the ticket its end is asked by, and whether it left the room with no talk.
pub struct Closed {
  pub ticket: u64,
  pub emptied: bool,
  /// How long its web is waited for before it is ended.
  pub wait: Duration,
}

/// The live talks held open, the oldest let go past the cap.
#[derive(Clone)]
pub struct Talks {
  held: Arc<Mutex<Held>>,
  // Held by room and message while a sound's words are written, so one sound is restored once.
  restoring: Arc<Mutex<Restores>>,
  // When a talk was last let go; the process's start until one is, since what stood before it is unknown.
  let_go: Arc<AtomicI64>,
}

impl Default for Talks {
  fn default() -> Self {
    Talks {
      held: Arc::default(),
      restoring: Arc::default(),
      let_go: Arc::new(AtomicI64::new(now_ms())),
    }
  }
}

impl Open {
  // When it stops standing unless its sound or a word is heard of again.
  fn stands_until(&self, spans: Spans) -> i64 {
    (self.renewed + spans.lease).min(self.said + spans.idle)
  }
}

impl Talks {
  fn held(&self) -> std::sync::MutexGuard<'_, Held> {
    self.held.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// The talk of one seat of a talk of several, under the name given. The cap on talks held lets none of them go.
  pub fn open_grouped(&self, name: &str, mut talk: Talk) {
    let now = now_ms();
    let mut talks = self.held();

    if let Some(before) = talks.open.iter().find(|open| open.name == name) {
      talk.floor = before.talk.floor.clone();
      // What was being heard went with the seat's earlier connection, which tells no end of it.
      talk.floor.unheard();
      talk.order = before.talk.order.clone();
    }

    name.clone_into(&mut talk.key);
    talks.open.retain(|open| open.name != name);
    talks.open.push_back(Open {
      name: name.to_owned(),
      talk: Arc::new(talk),
      renewed: now,
      said: now,
      sound: None,
    });
  }

  /// The talk named let go, with nothing owed at its end.
  pub fn drop_named(&self, name: &str) {
    self.held().open.retain(|open| open.name != name);
  }

  /// The listener of the named talk is still there.
  pub fn touch(&self, name: &str, account: i64, now: i64) {
    if let Some(open) = self
      .held()
      .open
      .iter_mut()
      .find(|open| open.name == name && open.talk.account == account)
    {
      open.renewed = now;
    }
  }

  /// When the named talk's listener was last said to be there, or a word in it.
  pub fn touched(&self, name: &str) -> Option<i64> {
    self
      .held()
      .open
      .iter()
      .find(|open| open.name == name)
      .map(|open| open.renewed.max(open.said))
  }

  /// When a talk last stood, none while an open one stands at `now`.
  pub fn quiet_since(&self, now: i64, spans: Spans) -> Option<i64> {
    let held = self.held();

    held.open.iter().try_fold(self.let_go.load(Ordering::Relaxed), |last, open| {
      let until = open.stands_until(spans);

      (now >= until).then(|| last.max(until))
    })
  }

  /// The name of the talk switched on in `room` at `since`.
  pub fn name(room: i64, since: i64) -> String {
    format!("{room}-{since}")
  }

  /// The talk held under its name. One opened again under the same name goes on with the floor it had.
  pub fn open(&self, since: i64, mut talk: Talk) -> Opened {
    let name = Self::name(talk.room, since);
    let now = now_ms();
    let mut talks = self.held();
    let parked = talks
      .parked
      .iter()
      .position(|(_, held, before)| *held == name && before.account == talk.account)
      .map(|at| talks.parked.remove(at).2);
    let before = parked.or_else(|| {
      let found = talks.open.iter().find(|open| open.name == name && open.talk.account == talk.account);

      found.map(|open| open.talk.clone())
    });

    if let Some(before) = before {
      talk.floor = before.floor.clone();
      // A talk opened again under its name waits for the part still being kept under it.
      talk.order = before.order.clone();
    }

    talk.key = name.clone();

    let held = talks.open.iter().find(|open| open.name == name && open.talk.account == talk.account);
    let sound = held.and_then(|open| open.sound.clone());

    talks.open.retain(|open| open.name != name);
    let talk = Arc::new(talk);

    talks.open.push_back(Open {
      name: name.clone(),
      talk: talk.clone(),
      renewed: now,
      said: now,
      sound,
    });

    let of_one = |open: &Open| !open.talk.supervisor.is_empty();
    let over = talks.open.iter().filter(|open| of_one(open)).count() > TALKS;
    let oldest = over.then(|| talks.open.iter().position(of_one)).flatten();
    let evicted = oldest.and_then(|at| talks.open.remove(at));
    let evicted = evicted.map(|open| {
      let emptied = !talks.open.iter().any(|held| held.talk.room == open.talk.room);

      (open.talk, emptied)
    });

    Opened {
      name,
      talk,
      evicted,
    }
  }

  pub async fn restoring(&self, sound: (i64, i64)) -> tokio::sync::OwnedMutexGuard<()> {
    let lock = {
      let mut locks = self.restoring.lock().unwrap_or_else(PoisonError::into_inner);

      locks.retain(|_, lock| lock.strong_count() > 0);
      locks.get(&sound).and_then(Weak::upgrade).unwrap_or_else(|| {
        let lock = Arc::default();

        locks.insert(sound, Arc::downgrade(&lock));
        lock
      })
    };

    lock.lock_owned().await
  }

  pub fn named(&self, name: &str) -> Option<Arc<Talk>> {
    self.held().open.iter().find(|open| open.name == name).map(|open| open.talk.clone())
  }

  /// Whether a talk is held in a room, whoever answers it.
  pub fn held_in(&self, room: i64) -> bool {
    self.held().open.iter().any(|open| open.talk.room == room)
  }

  /// The account of the newest talk held in a room that `supervisor` answers.
  pub fn account_in(&self, room: i64, supervisor: &str) -> Option<i64> {
    self.talk_in(room, supervisor).map(|talk| talk.account)
  }

  /// The newest talk held in a room that `supervisor` answers.
  pub fn talk_in(&self, room: i64, supervisor: &str) -> Option<Arc<Talk>> {
    let held = self.held();

    held
      .open
      .iter()
      .rev()
      .find(|open| open.talk.room == room && open.talk.supervisor == supervisor)
      .map(|open| open.talk.clone())
  }

  /// The account's talk heard to be sending sound at `now`; false where it holds no such talk.
  pub fn renew(&self, room: i64, since: i64, account: i64, now: i64) -> bool {
    let name = Self::name(room, since);
    let mut held = self.held();
    let theirs = held.open.iter_mut().find(|open| open.name == name && open.talk.account == account);

    theirs.map(|open| open.renewed = now).is_some()
  }

  /// The account's own talk, and the connection its listener made for the agent's voice.
  pub fn sound_of(
    &self,
    room: i64,
    since: i64,
    account: i64,
  ) -> Option<(Arc<Talk>, Option<Arc<Connection>>)> {
    let name = Self::name(room, since);
    let held = self.held();
    let theirs = held.open.iter().find(|open| open.name == name && open.talk.account == account)?;

    Some((theirs.talk.clone(), theirs.sound.clone()))
  }

  /// `road` held for the account's talk in place of any before it; false where it holds no such talk.
  pub fn hold_sound(&self, room: i64, since: i64, account: i64, road: Connection) -> bool {
    let name = Self::name(room, since);
    let mut held = self.held();
    let theirs = held.open.iter_mut().find(|open| open.name == name && open.talk.account == account);

    theirs.map(|open| open.sound = Some(Arc::new(road))).is_some()
  }

  /// A word said in the talk at `now`.
  pub fn said(&self, name: &str, now: i64) {
    if let Some(open) = self.held().open.iter_mut().find(|open| open.name == name) {
      open.said = now;
    }
  }

  /// The rooms where a talk stands at `now`: its sound still coming and a word said lately, or let go and its web
  /// still waited for. This ends no talk.
  pub fn standing_rooms(&self, now: i64, spans: Spans) -> HashSet<i64> {
    let mut held = self.held();

    held.released.retain(|_, until| now < *until);

    let live = held.open.iter().filter(|open| now < open.stands_until(spans));

    live.map(|open| open.talk.room).chain(held.released.keys().copied()).collect()
  }

  /// The newest talk of each room that `supervisor` answers.
  pub fn answered_by(&self, supervisor: &str) -> Vec<Arc<Talk>> {
    let held = self.held();
    let mut rooms = HashSet::new();

    held
      .open
      .iter()
      .rev()
      .filter(|open| open.talk.supervisor == supervisor && rooms.insert(open.talk.room))
      .map(|open| open.talk.clone())
      .collect()
  }

  /// The talk whose floor the supervisor's lines in the room stand on: the newest held, else the one let go and not
  /// yet ended.
  pub fn floor_in(&self, room: i64, supervisor: &str) -> Option<Arc<Talk>> {
    self.talk_in(room, supervisor).or_else(|| {
      let held = self.held();
      let parked = held.parked.iter().rev().map(|(_, _, talk)| talk);

      parked
        .into_iter()
        .find(|talk| talk.room == room && talk.supervisor == supervisor)
        .cloned()
    })
  }

  /// The talk let go, where it is the account's own, kept until its end is asked. One whose connection was `lost`
  /// is waited for longer than one its person ended.
  pub fn close(&self, room: i64, since: i64, account: i64, lost: bool, spans: Spans) -> Option<Closed> {
    let name = Self::name(room, since);
    let mut talks = self.held();
    let at = talks.open.iter().position(|open| open.name == name && open.talk.account == account)?;
    let talk = talks.open.remove(at)?.talk;
    let wait = if lost { spans.away } else { spans.grace };
    let until = now_ms().saturating_add(wait);

    talks.tickets += 1;
    talks.released.insert(room, until);
    // Ahead of now by what a lost talk is waited beyond the grace, so it is not taken as over meanwhile.
    self.let_go.fetch_max(until.saturating_sub(spans.grace), Ordering::Relaxed);

    let ticket = talks.tickets;

    talks.parked.push((ticket, name, talk));

    let emptied = !talks.open.iter().any(|open| open.talk.room == room);

    let wait = Duration::from_millis(wait.unsigned_abs());

    Some(Closed {
      ticket,
      emptied,
      wait,
    })
  }

  /// The talk let go under `ticket` given up for good, none where it was opened again.
  pub fn ended(&self, ticket: u64) -> Option<Arc<Talk>> {
    let mut talks = self.held();
    let at = talks.parked.iter().position(|(held, _, _)| *held == ticket)?;

    Some(talks.parked.remove(at).2)
  }
}

/// Who spoke a line, kept beside its sender: the name of a recognised voice, else the number of an unrecognised one.
pub async fn mark_speaker(
  db: &DatabaseConnection,
  chat_id: i64,
  message_id: i64,
  speaker: Option<&str>,
  unknown: Option<i64>,
) -> Result<(), Fault> {
  run(
    db,
    r#"UPDATE "messages" SET "heard_speaker" = $3, "heard_unknown" = $4
       WHERE "chat_id" = $1 AND "message_id" = $2"#,
    vec![chat_id.into(), message_id.into(), speaker.into(), unknown.into()],
  )
  .await
  .map(drop)
}

/// `speaker` put on those of `messages` that carry no name yet, answered with the ones it was put on.
pub async fn name_speaker(
  db: &DatabaseConnection,
  chat_id: i64,
  messages: &[i64],
  speaker: &str,
) -> Result<Vec<i64>, Fault> {
  if messages.is_empty() {
    return Ok(Vec::new());
  }

  let marks: Vec<String> = (0..messages.len()).map(|at| format!("${}", at + 3)).collect();
  let sql = format!(
    r#"UPDATE "messages" SET "heard_speaker" = $2, "heard_unknown" = NULL
       WHERE "chat_id" = $1 AND "heard_speaker" IS NULL AND "message_id" IN ({})
       RETURNING "message_id""#,
    marks.join(", ")
  );
  let mut values = vec![chat_id.into(), speaker.into()];

  values.extend(messages.iter().map(|&message| message.into()));

  let rows = all(db, &sql, values).await?;

  rows.iter().map(|row| Ok(row.try_get("", "message_id")?)).collect()
}

/// What a line says of the voice it was spoken in, as the policy words it: none for a line no voice was told of.
pub fn voice_phrase(speaker: Option<&str>, unknown: Option<i64>, settled: bool) -> Option<String> {
  let shape = &CHAT_ROUND.shape;

  match (speaker, unknown) {
    (Some(name), _) => Some(fill_marks(&shape.voice_heard_as, &[("name", name)])),
    (None, Some(number)) => {
      let words = if settled { &shape.voice_heard_unknown } else { &shape.voice_heard_telling };

      Some(fill_marks(words, &[("number", &number.to_string())]))
    }
    (None, None) => None,
  }
}

/// What stands for the words of a part not made out, another note where the speaker's part before it in the talk
/// was not made out either. A part heard as another recognised voice is none of the speaker's.
pub async fn unsure_note(
  db: &DatabaseConnection,
  chat_id: i64,
  message_id: i64,
) -> Result<&'static str, Fault> {
  let before = one(
    db,
    r#"SELECT "p"."voice_state" FROM "messages" "m"
       JOIN "messages" "p" ON "p"."chat_id" = "m"."chat_id" AND "p"."kind" = "m"."kind"
         AND "p"."sender_id" = "m"."sender_id"
         AND "p"."live"::jsonb ->> 'talk' = "m"."live"::jsonb ->> 'talk'
         AND ("p"."sent_at", "p"."rowid") < ("m"."sent_at", "m"."rowid")
         AND COALESCE("p"."heard_speaker" = "m"."heard_speaker", TRUE)
       WHERE "m"."chat_id" = $1 AND "m"."message_id" = $2 AND "m"."kind" = $3 AND "p"."deleted_at" IS NULL
       ORDER BY "p"."sent_at" DESC, "p"."rowid" DESC LIMIT 1"#,
    vec![chat_id.into(), message_id.into(), LIVE.into()],
  )
  .await?;
  let state: Option<String> = before.map(|row| row.try_get("", "voice_state")).transpose()?.flatten();
  let shape = &CHAT_ROUND.shape;

  Ok(match state.as_deref() {
    Some("unsure") => &shape.voice_unsure_again,
    _ => &shape.voice_unsure,
  })
}

/// The phrase of every line among `messages` of one room that carries a voice.
pub async fn voice_phrases(
  db: &DatabaseConnection,
  chat_id: i64,
  messages: &[Inbound],
) -> Result<HashMap<i64, String>, Fault> {
  let Some(first) = messages.iter().map(|message| message.sent_at).min() else {
    return Ok(HashMap::new());
  };
  let rows = all(
    db,
    r#"SELECT "message_id", "heard_speaker", "heard_unknown", "live" FROM "messages"
       WHERE "chat_id" = $1 AND "sent_at" >= $2 AND ("heard_speaker" IS NOT NULL OR "heard_unknown" IS NOT NULL)"#,
    vec![chat_id.into(), first.into()],
  )
  .await?;
  let mut phrases = HashMap::new();

  for row in &rows {
    let speaker: Option<String> = row.try_get("", "heard_speaker")?;
    let unknown: Option<i64> = row.try_get("", "heard_unknown")?;
    let live: Option<String> = row.try_get("", "live")?;
    let part = live
      .map(|live| serde_json::from_str::<Part>(&live))
      .transpose()
      .map_err(|why| Fault::new(why.to_string()))?;
    let settled = part.is_none_or(|part| part.settled);

    if let Some(phrase) = voice_phrase(speaker.as_deref(), unknown, settled) {
      phrases.insert(row.try_get("", "message_id")?, phrase);
    }
  }

  Ok(phrases)
}
