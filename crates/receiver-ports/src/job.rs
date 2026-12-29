//! The bmo-job port: the questions of its jobs read and answered, and the queue's move told
//! (`docs/boundary-api.md`, 「bmo-job」; bmo-job's `docs/api.md`). Bodies are snake_case.

use std::collections::BTreeMap;

use futures_util::future::BoxFuture;
use reqwest::Method;
use serde::{Deserialize, Serialize};

use crate::http::{Answer, Caller, Peer};

/// A question of a job that waits for the owner's answer in a room, as the receiver reads the owner's
/// words against it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenQuestion {
  pub id: i64,
  /// The options, in the order they were asked.
  pub options: Vec<String>,
  /// Whether the owner may talk it over with the asker rather than only choose.
  pub talks: bool,
}

/// A question settled with one of its options, by number counted from zero.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chosen {
  pub id: i64,
  pub chosen: i64,
}

/// A line of talk over an open question.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Talked {
  pub id: i64,
  pub say: String,
}

/// The queue's standing told as moved, with who moved it where it is named.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Moved {
  #[serde(default)]
  pub detail: Option<String>,
}

/// An item of the queue, as far as where its work stands is read off it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
  pub id: i64,
  pub title: String,
  /// `draft`, `open`, `leased`, `held`, `done`, `dropped` or `merged`.
  pub state: String,
  #[serde(default)]
  pub scope: Option<String>,
  #[serde(default)]
  pub room_id: Option<i64>,
  /// The account whose person the work is for.
  #[serde(default)]
  pub account: Option<i64>,
  #[serde(default)]
  pub labels: BTreeMap<String, String>,
  /// The item this one was raised from.
  #[serde(default)]
  pub raised_by: Option<i64>,
  #[serde(default)]
  pub hold: Option<ItemHold>,
  /// One entry per repository merged, permitted or waiting to go live; empty once nothing is.
  #[serde(default)]
  pub close_record: Vec<Close>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Close {
  /// `open` (permitted to merge), `testing` or `waiting-batch` (on main, waiting to go live).
  pub phase: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemHold {
  pub reason: String,
}

#[derive(Deserialize)]
struct ItemPage {
  items: Vec<Item>,
  #[serde(default)]
  more: bool,
}

/// Which items are read: those carrying `label`, of the states named where any is, and of the numbers named where
/// any is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemsAsk {
  pub label: String,
  pub states: Vec<&'static str>,
  pub ids: Vec<i64>,
}

/// Every call the receiver makes on bmo-job.
pub trait Job: Send + Sync {
  /// The questions of jobs that wait for the owner's answer in a room, the one asked last first.
  fn open_questions(&self, chat_id: i64) -> BoxFuture<'_, Answer<Vec<OpenQuestion>>>;

  /// A question settled with one of its options; a question that is gone or settled already is refused.
  fn settle<'a>(&'a self, chosen: &'a Chosen) -> BoxFuture<'a, Answer<()>>;

  /// A line of talk over an open question, its clock stopped for it; refused where the question takes no
  /// talk or is settled already.
  fn talk<'a>(&'a self, talked: &'a Talked) -> BoxFuture<'a, Answer<()>>;

  /// Every item asked for, whatever pages they stand on.
  fn items<'a>(&'a self, ask: &'a ItemsAsk) -> BoxFuture<'a, Answer<Vec<Item>>>;

  /// The item of the number given; none where there is no such item.
  fn item(&self, id: i64) -> BoxFuture<'_, Answer<Option<Item>>>;

  /// The queue's standing put into the stream as moved.
  fn queue_moved<'a>(&'a self, moved: Option<&'a str>) -> BoxFuture<'a, Answer<()>>;
}

/// bmo-job over HTTP.
#[derive(Debug, Clone)]
pub struct HttpJob {
  caller: Caller,
}

impl HttpJob {
  pub fn new(peer: &Peer) -> Self {
    Self::with_caller(Caller::new(peer))
  }

  pub fn with_caller(caller: Caller) -> Self {
    Self { caller }
  }
}

impl Job for HttpJob {
  fn open_questions(&self, chat_id: i64) -> BoxFuture<'_, Answer<Vec<OpenQuestion>>> {
    Box::pin(async move {
      let query = vec![("chat", chat_id.to_string())];

      self.caller.get(&["questions", "open"], &query).await
    })
  }

  fn settle<'a>(&'a self, chosen: &'a Chosen) -> BoxFuture<'a, Answer<()>> {
    Box::pin(self.caller.done(Method::POST, &["question"], chosen))
  }

  fn talk<'a>(&'a self, talked: &'a Talked) -> BoxFuture<'a, Answer<()>> {
    Box::pin(self.caller.done(Method::POST, &["question-talk"], talked))
  }

  fn items<'a>(&'a self, ask: &'a ItemsAsk) -> BoxFuture<'a, Answer<Vec<Item>>> {
    Box::pin(async move {
      let mut query = vec![("label", ask.label.clone()), ("limit", "500".to_owned())];

      if !ask.states.is_empty() {
        query.push(("state", ask.states.join(",")));
      }

      if !ask.ids.is_empty() {
        query.push(("ids", ask.ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")));
      }

      let mut items: Vec<Item> = Vec::new();

      loop {
        let mut asked = query.clone();

        asked.extend(items.last().map(|item| ("after", item.id.to_string())));

        let page: ItemPage = self.caller.get(&["items"], &asked).await?;
        let more = page.more && !page.items.is_empty();

        items.extend(page.items);

        if !more {
          return Ok(items);
        }
      }
    })
  }

  fn item(&self, id: i64) -> BoxFuture<'_, Answer<Option<Item>>> {
    Box::pin(async move { self.caller.found(&["items", &id.to_string()], &[]).await })
  }

  fn queue_moved<'a>(&'a self, moved: Option<&'a str>) -> BoxFuture<'a, Answer<()>> {
    Box::pin(async move {
      let detail = Moved {
        detail: moved.map(str::to_owned),
      };

      self.caller.done(Method::POST, &["queue", "moved"], &detail).await
    })
  }
}
