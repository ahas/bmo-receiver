//! The one work a line's words are made by (docs/voiced-notices.md, 「The words a text is said in」): every road
//! asking for the same words joins it, and it goes on to its end and keeps them where an asker leaves.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use receiver_ports::speech::SpeechEngine;
use room_calls::output_language::Language;
use tokio::time::Instant;

use super::aloud::{Unsaid, worded};
use super::draft::Draft;
use crate::Fault;
use crate::receiver::{Receiver, line_words};

/// A text whose words are to be made, as `Unsaid` borrows it.
#[derive(Debug, Clone)]
pub struct ToSay {
  pub agent: String,
  pub text: String,
  pub language: Option<Language>,
  pub said: Option<String>,
  pub spoken: bool,
  pub voice: String,
}

type Key = (i64, i64, String);

/// A work under way, or just begun.
#[derive(Clone)]
pub struct Making {
  draft: Draft,
  made: Shared<BoxFuture<'static, Option<String>>>,
}

impl Making {
  /// The words once the work has ended; none where a reading stayed open.
  pub async fn made(&self) -> Option<String> {
    self.made.clone().await
  }

  /// The words the work came to within `bound`, else as far as it has got. Where a reading is open then, they are
  /// waited for until `settled_within` of this asking; none where it is open still.
  pub async fn within(&self, bound: Duration, settled_within: Duration) -> Option<String> {
    let asked = Instant::now();

    if let Ok(words) = tokio::time::timeout(bound, self.made()).await {
      return words;
    }

    eprintln!("words took too long: they are taken as far as they are worded, once no reading is open");

    let settled = async {
      tokio::select! {
        words = self.made() => words,
        words = self.draft.settled() => Some(words),
      }
    };

    tokio::time::timeout_at(asked + settled_within, settled).await.unwrap_or_default()
  }
}

/// The works under way, by room, message and what is said, and the one turn making ahead is taken by.
#[derive(Clone, Default)]
pub struct UnderWay {
  works: Arc<Mutex<HashMap<Key, Making>>>,
  pub(crate) ahead: Arc<tokio::sync::Mutex<()>>,
}

// Takes a work off the list as it ends, however it ends.
struct Listed {
  works: Arc<Mutex<HashMap<Key, Making>>>,
  key: Key,
}

impl Drop for Listed {
  fn drop(&mut self) {
    self.works.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.key);
  }
}

/// Marks the words a sound button asked for at this moment, once their work has ended.
pub fn mark_asked(receiver: &Receiver, making: &Making, line: (i64, i64), to_say: &ToSay) {
  let (receiver, making, to_say) = (receiver.clone(), making.clone(), to_say.clone());
  let at = crate::now_ms();

  tokio::spawn(async move {
    making.made().await;

    if let Err(why) = line_words::asked(receiver.db(), line, to_say.language, &to_say.text, at).await {
      eprintln!("chat {}: the asking for line {} is not kept: {why}", line.0, line.1);
    }
  });
}

/// The work making the words of a line's text, begun where none is under way.
pub fn making(
  receiver: &Receiver,
  engine: Arc<dyn SpeechEngine>,
  line: (i64, i64),
  to_say: ToSay,
) -> Making {
  let works = receiver.wordings().works.clone();
  let key = (line.0, line.1, line_words::said_hash(to_say.language, &to_say.text));
  let mut under_way = works.lock().unwrap_or_else(PoisonError::into_inner);

  under_way
    .entry(key.clone())
    .or_insert_with(|| {
      let works = works.clone();
      let receiver = receiver.clone();
      let draft = Draft::default();
      let so_far = draft.clone();
      let task = tokio::spawn(async move {
        // Built in the task, so one dropped unpolled never takes the lock this spawn is made under.
        let _listed = Listed { works, key };

        kept_or_made(&receiver, engine.as_ref(), line, &to_say, &so_far).await
      });
      let lost = draft.clone();

      Making {
        draft,
        made: task.map(move |joined| joined.unwrap_or_else(|_| lost.text())).boxed().shared(),
      }
    })
    .clone()
}

// Those kept for the text, else worded now and kept where all of it was.
async fn kept_or_made(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  line: (i64, i64),
  to_say: &ToSay,
  draft: &Draft,
) -> Option<String> {
  let kept = || line_words::kept(receiver.db(), line, to_say.language, &to_say.text);
  let unkept = |why: Fault| eprintln!("chat {}: the words of line {} are not kept: {why}", line.0, line.1);

  match kept().await {
    Ok(Some(words)) => return Some(words),
    Ok(None) => {}
    Err(why) => unkept(why),
  }

  let unsaid = Unsaid {
    agent: &to_say.agent,
    chat_id: Some(line.0),
    text: &to_say.text,
    language: to_say.language,
    said: to_say.said.as_deref(),
    spoken: to_say.spoken,
    voice: &to_say.voice,
  };

  let whole = worded(receiver, engine, unsaid, draft).await;
  let made = draft.text()?;

  if !whole {
    return Some(made);
  }

  if let Err(why) = line_words::keep(receiver.db(), line, to_say.language, &to_say.text, &made).await {
    unkept(why);
  }

  // Another road may have kept its own meanwhile, and that one stands.
  Some(kept().await.ok().flatten().unwrap_or(made))
}
