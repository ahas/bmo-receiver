//! When each word of a spoken message is said in its recording (docs/messages.md, 「When each word is said」): asked
//! of the voice engine once for the words the message stands with, and kept with a hash of them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use receiver_policy::roads::ROADS;
use receiver_ports::PortFailure;
use receiver_ports::speech::WordMark;
use sea_orm::DatabaseConnection;
use sha2::{Digest, Sha256};

use super::{Receiver, files, hearing, reads};
use crate::chat::live;
use crate::{Fault, now_ms, one, run};

/// Why a message's times could not be had this time; nothing is kept, so they may be asked again.
#[derive(Clone, Debug)]
pub enum Missed {
  /// The voice engine did not answer.
  Away(String),
  /// The voice engine refused these words and their recording.
  Refused(String),
  /// The receiver could not read or keep them.
  Failed(String),
}

impl From<Fault> for Missed {
  fn from(why: Fault) -> Self {
    Self::Failed(why.detail)
  }
}

type Times = Result<Option<Vec<WordMark>>, Missed>;

type Timing = Shared<BoxFuture<'static, Times>>;

/// The timings under way, by room and message, so each is asked of the engine once.
#[derive(Clone, Default)]
pub struct UnderWay(Arc<Mutex<HashMap<(i64, i64), Timing>>>);

// The message's words as they were said, with the row they were read from.
struct Said {
  words: String,
  text: String,
  transcript: Option<String>,
}

/// The message's word times; none where it has no words or no recording, or its sound can give none. The work
/// goes on where its asker leaves, and everyone asking meanwhile is answered by it.
pub async fn of(receiver: &Receiver, room: i64, message: i64) -> Times {
  let timing = {
    let mut under_way = receiver.word_times().0.lock().unwrap_or_else(PoisonError::into_inner);

    under_way
      .entry((room, message))
      .or_insert_with(|| {
        let receiver = receiver.clone();
        let task = tokio::spawn(async move {
          let timed = timed(&receiver, room, message).await;
          let mut under_way = receiver.word_times().0.lock().unwrap_or_else(PoisonError::into_inner);

          under_way.remove(&(room, message));

          timed
        });

        task
          .map(|joined| joined.unwrap_or_else(|why| Err(Missed::Failed(why.to_string()))))
          .boxed()
          .shared()
      })
      .clone()
  };

  timing.await
}

/// The times kept for a message let go, as its words change or it is deleted.
pub async fn forget(db: &DatabaseConnection, room: i64, message: i64) -> Result<(), Fault> {
  run(
    db,
    r#"DELETE FROM "spoken_word_times" WHERE "chat_id" = $1 AND "message_id" = $2"#,
    vec![room.into(), message.into()],
  )
  .await
  .map(drop)
}

async fn said(receiver: &Receiver, room: i64, message: i64) -> Result<Option<Said>, Fault> {
  let db = receiver.db();
  let Some(kept) = reads::message_of(db, room, message).await? else {
    return Ok(None);
  };

  if kept.deleted_at.is_some() {
    return Ok(None);
  }

  let words = match kept.transcript.as_deref().filter(|heard| !heard.trim().is_empty()) {
    Some(heard) => heard.to_owned(),
    None => hearing::unmarked(db, room, message, kept.text.clone()).await?,
  };
  let spoken = Some(words.trim()).is_some_and(|words| !words.is_empty() && words != ROADS.marks.voice);

  Ok(spoken.then_some(Said {
    words,
    text: kept.text,
    transcript: kept.transcript,
  }))
}

async fn timed(receiver: &Receiver, room: i64, message: i64) -> Times {
  let db = receiver.db();
  let Some(said) = said(receiver, room, message).await? else {
    return Ok(None);
  };
  if let Some(marks) = kept_marks(db, (room, message), &said.words).await? {
    return Ok(marks);
  }

  let Some(path) = files::voice_path(db, room, message).await? else {
    return Ok(None);
  };
  let Ok(sound) = tokio::fs::read(&path).await else {
    return Ok(None);
  };
  let Some(engine) = receiver.units().speech_engine().await else {
    return Err(Missed::Away("no voice engine is attached".to_owned()));
  };
  let marks = engine.align(&sound, &said.words).await.map_err(|why| match &why {
    PortFailure::Answered { status, .. } if (400..500).contains(status) => Missed::Refused(why.to_string()),
    _ => Missed::Away(why.to_string()),
  })?;

  if !keep(db, (room, message), &said, marks.as_deref()).await? {
    return Ok(None);
  }

  place_sounds_of(receiver, room, message).await;

  Ok(marks)
}

// Where the message is a part of a live talk, the sounds of that talk placed again by the words' times.
async fn place_sounds_of(receiver: &Receiver, room: i64, message: i64) {
  match live::line_of(receiver.db(), room, message).await {
    Ok(Some(live::Line::Part(part))) => live::place(receiver, Some((room, &part.talk))).await,
    Ok(_) => {}
    Err(why) => {
      eprintln!("chat {room}: the sounds beside message {message} were not placed: {}", why.detail)
    }
  }
}

fn hash_of(words: &str) -> String {
  format!("{:x}", Sha256::digest(words.as_bytes()))
}

/// The times kept for a message as said in those words: none where none were asked, `Some(None)` where its sound
/// gave none. Times kept that cannot be read are logged and count as none asked.
pub async fn kept_marks(
  db: &DatabaseConnection,
  (room, message): (i64, i64),
  words: &str,
) -> Result<Option<Option<Vec<WordMark>>>, Fault> {
  let held = one(
    db,
    r#"SELECT "marks" FROM "spoken_word_times"
       WHERE "chat_id" = $1 AND "message_id" = $2 AND "text_hash" = $3"#,
    vec![room.into(), message.into(), hash_of(words).into()],
  )
  .await?;
  let Some(row) = held else {
    return Ok(None);
  };
  let marks: Option<String> = row.try_get("", "marks")?;

  match marks.map(|marks| serde_json::from_str(&marks)).transpose() {
    Ok(marks) => Ok(Some(marks)),
    Err(why) => {
      eprintln!("chat {room}: the word times of message {message} could not be read: {why}");
      Ok(None)
    }
  }
}

// The times kept where the message still stands with the words they were asked for; whether it does. The engine
// may take minutes, so the row is held shared while this writes.
async fn keep(
  db: &DatabaseConnection,
  (room, message): (i64, i64),
  said: &Said,
  marks: Option<&[WordMark]>,
) -> Result<bool, Missed> {
  let marks = marks
    .map(serde_json::to_string)
    .transpose()
    .map_err(|why| Missed::Failed(why.to_string()))?;
  let kept = run(
    db,
    r#"INSERT INTO "spoken_word_times" ("chat_id", "message_id", "text_hash", "marks", "at")
       SELECT "chat_id", "message_id", $3, $4, $5 FROM "messages"
       WHERE "chat_id" = $1 AND "message_id" = $2 AND "deleted_at" IS NULL AND "text" = $6
         AND "transcript" IS NOT DISTINCT FROM $7
       FOR SHARE
       ON CONFLICT ("chat_id", "message_id") DO UPDATE SET "text_hash" = excluded."text_hash",
         "marks" = excluded."marks", "at" = excluded."at""#,
    vec![
      room.into(),
      message.into(),
      hash_of(&said.words).into(),
      marks.into(),
      now_ms().into(),
      said.text.clone().into(),
      said.transcript.clone().into(),
    ],
  )
  .await?;

  Ok(kept > 0)
}
