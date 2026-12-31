//! What was said in voice messages, read in writing (docs/messages.md, 「Words written down wrongly」): a line's
//! transcript with the words the machine wrote wrongly put right by a model that is shown the messages of the same
//! room around it, kept with a hash of the transcript it was made from. The transcript is never changed.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::future::join_all;
use receiver_client::{SpokenAt, SpokenLine};
use receiver_policy::roads::ROADS;
use receiver_policy::spoken_words::SPOKEN_WORDS;
use receiver_ports::models::Edit;
use sea_orm::DatabaseConnection;
use sha2::{Digest, Sha256};

use super::{Receiver, hearing, reads};
use crate::chat::live;
use crate::data_root::{inside, room_path};
use crate::{Fault, all, now_ms, one, run};

// The feature whose agent mends the words.
const FEATURE: &str = "speech-mender";

/// The rooms whose lines are being heard and mended, so no room is asked about twice at once.
#[derive(Clone, Default)]
pub struct UnderWay(Arc<Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>>);

// One voice message as it stands.
struct Line {
  by_agent: bool,
  // The words typed beside the voice, where there were any.
  caption: Option<String>,
  transcript: Option<String>,
  mended: Option<String>,
  state: Option<String>,
  seconds: Option<f64>,
  // The place of its recording among the message's files, with the file, where the file still stands.
  recording: Option<(usize, PathBuf)>,
}

impl Line {
  fn needs_hearing(&self) -> bool {
    !self.by_agent
      && self.transcript.is_none()
      && !matches!(self.state.as_deref(), Some("heard" | "unsure"))
      && self.recording.is_some()
  }

  fn needs_mending(&self) -> bool {
    !self.by_agent && self.transcript.is_some() && self.mended.is_none()
  }

  fn told(&self, asked: &SpokenAt, room: i64) -> SpokenLine {
    // An agent's words are its own text; a person's are what was heard, beside whatever was typed.
    let heard = match self.by_agent {
      true => self.caption.clone(),
      false => self.transcript.as_deref().map(|heard| heard.trim().to_owned()).or(self.caption.clone()),
    };
    let words = match (&self.transcript, &self.caption) {
      (Some(transcript), caption) if !self.by_agent => {
        let said = self.mended.as_deref().unwrap_or(transcript.trim()).to_owned();

        match caption.as_deref().filter(|caption| *caption != transcript.trim()) {
          Some(caption) => Some(format!("{caption}\n{said}")),
          None => Some(said),
        }
      }
      _ => heard.clone(),
    };

    SpokenLine {
      message_id: asked.message_id,
      sent_at: asked.sent_at,
      room_id: room,
      words,
      heard,
      settled: !self.needs_hearing() && !self.needs_mending(),
      seconds: self.seconds,
      recording: self.recording.as_ref().map(|(place, _)| *place),
    }
  }
}

/// The voice messages among `asked`, each looked for in `room` first and then in whichever room alone holds it. With
/// `wait`, a recording never heard is heard again and every transcript mended, waited for that long at most while the
/// work goes on; without it, each is answered as it stands.
pub async fn lines(
  receiver: &Receiver,
  room: Option<i64>,
  asked: &[SpokenAt],
  wait: Option<Duration>,
) -> Result<Vec<SpokenLine>, Fault> {
  let mut found = Vec::new();

  for one in asked {
    if let Some(holder) = holder(receiver.db(), room, one).await? {
      found.push((holder, one));
    }
  }

  if let Some(wait) = wait {
    let mut rooms: BTreeMap<i64, Vec<i64>> = BTreeMap::new();

    for (holder, one) in &found {
      rooms.entry(*holder).or_default().push(one.message_id);
    }

    let working = rooms.into_iter().map(|(room, messages)| {
      let receiver = receiver.clone();

      tokio::spawn(async move {
        if let Err(why) = settle(&receiver, room, &messages).await {
          eprintln!("chat {room}: the spoken lines were not all settled: {}", why.detail);
        }
      })
    });

    // Past the wait the tasks go on by themselves, and the lines are told as they stand.
    let _ = tokio::time::timeout(wait, join_all(working.collect::<Vec<_>>())).await;
  }

  let mut told = Vec::new();

  for (room, one) in found {
    if let Some(line) = line(receiver, room, one.message_id).await? {
      told.push(line.told(one, room));
    }
  }

  Ok(told)
}

/// Forgets the mended words of a message, as its words change or it is deleted.
pub async fn forget(db: &DatabaseConnection, room: i64, message: i64) -> Result<(), Fault> {
  run(
    db,
    r#"DELETE FROM "spoken_mended_words" WHERE "chat_id" = $1 AND "message_id" = $2"#,
    vec![room.into(), message.into()],
  )
  .await
  .map(drop)
}

// The room holding the message of that number and moment: `room` where it does, else the one other room that does.
async fn holder(
  db: &DatabaseConnection,
  room: Option<i64>,
  asked: &SpokenAt,
) -> Result<Option<i64>, Fault> {
  if let Some(room) = room {
    let held = one(
      db,
      r#"SELECT 1 AS "one" FROM "messages" WHERE "chat_id" = $1 AND "message_id" = $2 AND "sent_at" = $3"#,
      vec![room.into(), asked.message_id.into(), asked.sent_at.into()],
    )
    .await?;

    if held.is_some() {
      return Ok(Some(room));
    }
  }

  let rows = all(
    db,
    r#"SELECT "chat_id" FROM "messages" WHERE "message_id" = $1 AND "sent_at" = $2 LIMIT 2"#,
    vec![asked.message_id.into(), asked.sent_at.into()],
  )
  .await?;

  match rows.as_slice() {
    [row] => Ok(Some(row.try_get("", "chat_id")?)),
    _ => Ok(None),
  }
}

// The message where it is a voice message that stands: one heard or to be heard, or one under the voice mark that
// carries a sound.
async fn line(receiver: &Receiver, room: i64, message: i64) -> Result<Option<Line>, Fault> {
  let db = receiver.db();
  let Some(kept) = reads::message_of(db, room, message).await? else {
    return Ok(None);
  };

  if kept.deleted_at.is_some() || kept.kind.as_deref() == Some(live::SOUND) {
    return Ok(None);
  }

  let files = reads::files(db, room, message).await?;
  let marked = kept.text.trim_start().starts_with(&ROADS.marks.voice);

  if kept.voice_state.is_none() && !(marked && files.iter().any(|file| file.kind == "audio")) {
    return Ok(None);
  }

  let folder = room_path(&receiver.data_root().collected(), room);
  let recording = files.iter().enumerate().find_map(|(place, file)| {
    let stored = file.stored_path.as_deref().filter(|_| file.kind == "audio")?;

    Some((place, inside(&folder, stored)?))
  });
  let caption = kept.text.trim();
  let caption = caption.strip_prefix(&ROADS.marks.voice).unwrap_or(caption).trim();
  let transcript = kept.transcript.filter(|heard| !heard.trim().is_empty());
  let mended = match transcript.as_deref() {
    Some(transcript) => mended_of(db, room, message, transcript).await?,
    None => None,
  };

  Ok(Some(Line {
    by_agent: kept.agent_name.is_some(),
    caption: Some(caption.to_owned()).filter(|caption| !caption.is_empty()),
    transcript,
    mended,
    state: kept.voice_state,
    seconds: kept.voice_seconds,
    recording,
  }))
}

fn hash_of(transcript: &str) -> String {
  format!("{:x}", Sha256::digest(transcript.as_bytes()))
}

async fn mended_of(
  db: &DatabaseConnection,
  room: i64,
  message: i64,
  transcript: &str,
) -> Result<Option<String>, Fault> {
  let held = one(
    db,
    r#"SELECT "words" FROM "spoken_mended_words"
       WHERE "chat_id" = $1 AND "message_id" = $2 AND "text_hash" = $3"#,
    vec![room.into(), message.into(), hash_of(transcript).into()],
  )
  .await?;

  Ok(held.map(|row| row.try_get("", "words")).transpose()?)
}

// The lines of one room heard where they never were, then mended, one asker's work at a time.
async fn settle(receiver: &Receiver, room: i64, messages: &[i64]) -> Result<(), Fault> {
  let lock = receiver
    .mendings()
    .0
    .lock()
    .unwrap_or_else(PoisonError::into_inner)
    .entry(room)
    .or_default()
    .clone();
  let _held = lock.lock().await;
  let mut unmended = Vec::new();

  for &message in messages {
    let Some(mut stands) = line(receiver, room, message).await? else {
      continue;
    };

    if stands.needs_hearing()
      && let Some((_, path)) = &stands.recording
    {
      hearing::heard(receiver, room, message, path).await?;

      let Some(heard) = line(receiver, room, message).await? else {
        continue;
      };

      stands = heard;
    }

    if stands.needs_mending()
      && let Some(transcript) = stands.transcript
    {
      unmended.push((message, transcript));
    }
  }

  for asked in unmended.chunks(SPOKEN_WORDS.lines_per_ask) {
    mend(receiver, room, asked).await?;
  }

  Ok(())
}

// One question to the model about several lines of a room, and what it answered kept. A model that does not answer
// leaves nothing, so the lines are read as heard and may be asked about again.
async fn mend(receiver: &Receiver, room: i64, asked: &[(i64, String)]) -> Result<(), Fault> {
  let Some(models) = receiver.units().models.clone() else {
    return Ok(());
  };
  let said = shown(receiver.db(), room, asked).await?;
  let edits = match models.mend(FEATURE, &SPOKEN_WORDS.instruction, &said).await {
    Ok(edits) => edits,
    Err(why) => {
      eprintln!("chat {room}: the spoken lines were not mended: {why}");
      return Ok(());
    }
  };

  for (number, (message, transcript)) in (1..).zip(asked) {
    let words = applied(transcript.trim(), edits.iter().filter(|edit| edit.line == number));

    keep(receiver.db(), room, *message, transcript, &words).await?;
  }

  Ok(())
}

// The lines asked about, numbered, among the messages of their room around them, oldest first.
async fn shown(db: &DatabaseConnection, room: i64, asked: &[(i64, String)]) -> Result<String, Fault> {
  let mut around: BTreeMap<(i64, i64), String> = BTreeMap::new();

  for (message, _) in asked {
    let rows = all(
      db,
      r#"WITH "line" AS (SELECT "sent_at" FROM "messages" WHERE "chat_id" = $1 AND "message_id" = $2),
         "near" AS (
           (SELECT m.* FROM "messages" m, "line" WHERE m."chat_id" = $1 AND m."sent_at" <= "line"."sent_at"
              AND m."deleted_at" IS NULL AND m."kind" IS DISTINCT FROM 'thinking' AND m."kind" IS DISTINCT FROM $5
            ORDER BY m."sent_at" DESC, m."rowid" DESC LIMIT $3)
           UNION
           (SELECT m.* FROM "messages" m, "line" WHERE m."chat_id" = $1 AND m."sent_at" > "line"."sent_at"
              AND m."deleted_at" IS NULL AND m."kind" IS DISTINCT FROM 'thinking' AND m."kind" IS DISTINCT FROM $5
            ORDER BY m."sent_at", m."rowid" LIMIT $4)
         )
         SELECT "message_id", "sent_at", "text", "transcript", "agent_name", "sender_name" FROM "near""#,
      vec![
        room.into(),
        (*message).into(),
        (SPOKEN_WORDS.context_before + 1).into(),
        SPOKEN_WORDS.context_after.into(),
        live::SOUND.into(),
      ],
    )
    .await?;

    for row in rows {
      let id: i64 = row.try_get("", "message_id")?;
      let speaker: Option<String> = row.try_get("", "agent_name")?;
      let speaker = match speaker {
        Some(agent) => agent,
        None => row.try_get("", "sender_name")?,
      };
      let text: String = row.try_get("", "text")?;
      let transcript: Option<String> = row.try_get("", "transcript")?;
      let words = transcript.filter(|heard| !heard.trim().is_empty()).unwrap_or(text);
      let words: String = one_line(&words).chars().take(SPOKEN_WORDS.context_clip).collect();

      if !words.is_empty() && words != ROADS.marks.voice {
        around.insert((row.try_get("", "sent_at")?, id), format!("{speaker}: {words}"));
      }
    }
  }

  let mut numbers: HashMap<i64, (usize, &str)> = (1..)
    .zip(asked)
    .map(|(number, (message, heard))| (*message, (number, heard.as_str())))
    .collect();
  let lines: Vec<String> = around
    .into_iter()
    .map(|((_, message), line)| match numbers.remove(&message) {
      Some((number, heard)) => {
        let speaker = line.split_once(": ").map_or("", |(speaker, _)| speaker);

        format!("[{number}] {speaker}: {}", one_line(heard))
      }
      None => line,
    })
    .collect();

  Ok(lines.join("\n"))
}

fn one_line(words: &str) -> String {
  words.split_whitespace().collect::<Vec<_>>().join(" ")
}

// `heard` with the edits that hold put in: each replaces words standing exactly once in it, none over another, and
// together they change no more of the line than the policy's share, else none does.
fn applied<'a>(heard: &str, edits: impl Iterator<Item = &'a Edit>) -> String {
  let mut placed: Vec<(usize, &Edit)> = edits
    .filter(|edit| !edit.heard.is_empty() && !edit.meant.trim().is_empty() && edit.heard != edit.meant)
    .filter_map(|edit| {
      let mut found = heard.match_indices(&edit.heard);
      let (at, _) = found.next()?;

      found.next().is_none().then_some((at, edit))
    })
    .collect();

  placed.sort_by_key(|(at, _)| *at);

  let mut end = 0;

  placed.retain(|(at, edit)| {
    let apart = *at >= end;

    if apart {
      end = at + edit.heard.len();
    }

    apart
  });

  let changed: usize = placed.iter().map(|(_, edit)| changed(&edit.heard, &edit.meant)).sum();

  if changed as f64 > SPOKEN_WORDS.changed_share * heard.chars().count() as f64 {
    return heard.to_owned();
  }

  let mut words = heard.to_owned();

  for (at, edit) in placed.into_iter().rev() {
    words.replace_range(at..at + edit.heard.len(), &edit.meant);
  }

  words
}

// How many characters an edit changes: what is left of the longer side once what both begin and end with is off.
fn changed(heard: &str, meant: &str) -> usize {
  let (heard, meant): (Vec<char>, Vec<char>) = (heard.chars().collect(), meant.chars().collect());
  let head = heard.iter().zip(&meant).take_while(|(one, other)| one == other).count();
  let tail = heard[head..]
    .iter()
    .rev()
    .zip(meant[head..].iter().rev())
    .take_while(|(one, other)| one == other)
    .count();

  heard.len().max(meant.len()) - head - tail
}

// The words kept where the message still stands with the transcript they were made from: one deleted or heard anew
// while the model answered keeps none.
async fn keep(
  db: &DatabaseConnection,
  room: i64,
  message: i64,
  transcript: &str,
  words: &str,
) -> Result<(), Fault> {
  run(
    db,
    r#"INSERT INTO "spoken_mended_words" ("chat_id", "message_id", "text_hash", "words", "at")
       SELECT "chat_id", "message_id", $3, $4, $5 FROM "messages"
       WHERE "chat_id" = $1 AND "message_id" = $2 AND "deleted_at" IS NULL AND "transcript" = $6
       FOR SHARE
       ON CONFLICT ("chat_id", "message_id") DO UPDATE SET "text_hash" = excluded."text_hash",
         "words" = excluded."words", "at" = excluded."at""#,
    vec![
      room.into(),
      message.into(),
      hash_of(transcript).into(),
      words.into(),
      now_ms().into(),
      transcript.into(),
    ],
  )
  .await
  .map(drop)
}
