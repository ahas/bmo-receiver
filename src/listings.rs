//! What a chat service lists — a room's members, an account's rooms and contacts — kept in the store and read
//! beside the call that needs it (`docs/receiver.md`, 「A listing is read beside the call」). A reading answers
//! from what stands kept, with the moment it was listed, and the ask goes in a task of its own: one at a time per
//! listing, bounded, kept a while when it fails, and never widened into what a room lets anyone do. Nothing here
//! knows which reading asked, beyond what the journal line says, nor which chat service it is.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bmo_chat_client::{ClientFailure, ErrorCode};
use futures_util::future::BoxFuture;
use receiver_ports::chat::Chat;
use sea_orm::{DatabaseConnection, QueryResult};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use receiver_policy::kept::KEPT;

use crate::{now_ms, one, run};

/// How long each listing answers, and the bounds around the asking of one (`kept.toml`).
#[derive(Clone, Debug)]
pub struct Spans {
  /// How long a room's members answer before they are listed again.
  pub members: Duration,
  /// How long a page of an account's rooms or contacts answers before it is read again.
  pub pages: Duration,
  /// How long one ask may run before the chat service is read as not answering.
  pub ask: Duration,
  /// How long a screen's listing is waited for where nothing is kept to answer with.
  pub wait: Duration,
  /// How long the first listing of a room is waited for by a reading of the room itself, and nothing after it.
  pub first: Duration,
  /// How long a listing that failed is kept as failed before it is asked again.
  pub failed: Duration,
  /// How old a kept listing may be before it answers nothing at all.
  pub stale: Duration,
}

impl Spans {
  /// The spans the policy sets.
  pub fn of_policy() -> Self {
    Self {
      members: Duration::from_secs(KEPT.members_seconds),
      pages: Duration::from_secs(KEPT.pages_seconds),
      ask: Duration::from_secs(KEPT.listing_ask_seconds),
      wait: Duration::from_secs(KEPT.listing_wait_seconds),
      first: Duration::from_secs(KEPT.road_answer_seconds),
      failed: Duration::from_secs(KEPT.failed_ask_seconds),
      stale: Duration::from_secs(KEPT.listing_stale_seconds),
    }
  }
}

/// What asked for a listing, said in the journal line beside the list and what it was read of, so a log of one
/// listing a span for each room also says where the ask came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
  /// Anything else of the receiver's own work, said as its caller words it: a route by its path, a check by
  /// what it decides.
  By(&'static str),
  /// The wake judging whom a message in the room reaches.
  Wake,
  /// A round reading the room for the turn it answers.
  Turn,
  /// A room's audience, read for a turn's window.
  Audience,
  /// A send going out into the room.
  Send,
  /// A conversation started for a person.
  Start,
  /// A line the receiver says in a room.
  Notice,
  /// A quiet instruction looking for the agent that takes it.
  Instruction,
  /// The pass matching a room's senders to the members its road lists.
  Matching,
}

impl fmt::Display for Asked {
  fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::By(whose) => out.write_str(whose),
      Self::Wake => out.write_str("a wake"),
      Self::Turn => out.write_str("a turn"),
      Self::Audience => out.write_str("the audience"),
      Self::Send => out.write_str("a send"),
      Self::Start => out.write_str("a start"),
      Self::Notice => out.write_str("a notice"),
      Self::Instruction => out.write_str("an instruction"),
      Self::Matching => out.write_str("the sender match"),
    }
  }
}

/// The listing a reading needs: which list, read from which road, of what, how long it answers, and how long this
/// reading may wait for it where nothing is kept.
pub struct Asking<'a> {
  /// What the list is, as the store keys it: `members`, `rooms`, `contacts`.
  pub key: &'static str,
  /// How it is said in the journal line.
  pub said: &'static str,
  /// The chat service it is read from.
  pub road: &'a str,
  /// What it is read of, said in the journal line and stood in the key: a room, or an account and the page of it.
  pub subject: &'a str,
  /// The room whose listing this is, whose number the kept row carries so the room's removal takes the row with
  /// it; none for a listing of an account's page.
  pub room: Option<i64>,
  /// Where the reading stands.
  pub asked: Asked,
  /// How long a listing of it answers before it is read again.
  pub span: Duration,
  /// How long this reading waits for it where nothing usable is kept; zero waits on nothing.
  pub wait: Duration,
}

/// What a chat service brought back for a listing that was no list: its own refusal, or why nothing came back.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Denial {
  /// The status it answered with, where it answered at all.
  pub status: Option<u16>,
  /// The code of its refusal, as the protocol names it, where it gave one.
  pub code: Option<String>,
  /// Its own sentence, or why no answer came.
  pub said: String,
}

impl Denial {
  /// What a client's failure to list is as it is kept: what the service answered, or that nothing answered.
  fn of(why: &ClientFailure) -> Self {
    match why {
      ClientFailure::Answered { status, answer, .. } => Self {
        status: Some(*status),
        code: answer.as_ref().and_then(|said| coded(said.code)),
        said: answer
          .as_ref()
          .map_or_else(|| format!("it answered {status}"), |said| said.error.clone()),
      },
      other => Self {
        status: None,
        code: None,
        said: other.to_string(),
      },
    }
  }

  /// Whether the service answered and refused, rather than answering nothing.
  pub fn refused(&self) -> bool {
    self.status.is_some()
  }

  /// The code of the service's refusal, as the protocol's own, where it gave one.
  pub fn coded(&self) -> Option<ErrorCode> {
    self
      .code
      .as_deref()
      .and_then(|code| serde_json::from_value(Value::String(code.to_owned())).ok())
  }

  /// What an ask left behind where it ran out its bound before the service answered.
  fn outlasted(span: Duration) -> Self {
    Self {
      status: None,
      code: None,
      said: format!("it did not answer within {} s", span.as_secs()),
    }
  }
}

/// The code of a refusal as it is kept, in the words the wire carries it in.
fn coded(code: ErrorCode) -> Option<String> {
  serde_json::to_value(code).ok().and_then(|said| said.as_str().map(str::to_owned))
}

/// What a reading of a listing came to.
#[derive(Debug)]
pub enum Read<T> {
  /// What the chat service listed, and the moment it listed it, in epoch milliseconds.
  Listed(T, i64),
  /// No list, because the last ask brought none: the service's own refusal, or why nothing answered.
  Failed(Denial),
  /// No list yet, and nothing failed either: the listing is being read now, by this reading or the one before it.
  Pending,
  /// A list stands kept and is too old to answer with, and the ask of a new one has brought nothing: what stands
  /// kept lets no one read a room, lead one, answer one or sit in one's audience, and no screen shows it
  /// (`docs/receiver.md`, 「A listing is read beside the call」).
  Aged,
}

impl<T> Read<T> {
  /// The list, where there is one, and the moment it was listed.
  pub fn listed(self) -> Option<(T, i64)> {
    match self {
      Self::Listed(value, at) => Some((value, at)),
      Self::Failed(_) | Self::Pending | Self::Aged => None,
    }
  }

  /// Whether this reading has no list and none failed: the list is being read.
  pub fn pending(&self) -> bool {
    matches!(self, Self::Pending)
  }
}

/// A store row: what was listed, when, and the last ask that brought nothing.
struct Row {
  answer: Option<String>,
  listed_at: i64,
  failed_at: i64,
  status: Option<i64>,
  code: Option<String>,
  said: Option<String>,
}

impl Row {
  /// What the last ask left behind, where it answered or did not.
  fn denial(&self) -> Option<Denial> {
    self.said.as_ref().map(|said| Denial {
      status: self.status.map(|status| status as u16),
      code: self.code.clone(),
      said: said.clone(),
    })
  }
}

/// One listing's ask, its answer brought back as the JSON it is kept as.
type Ask = Box<dyn FnOnce(Arc<dyn Chat>) -> BoxFuture<'static, Result<Value, Denial>> + Send + 'static>;

/// Who leads an ask of a listing: whoever claims it first runs it and may wait for it, and every reading behind it
/// takes what stands kept, or answers without a list, rather than waiting twice for one ask.
enum Claim {
  Leader(Arc<tokio::sync::watch::Sender<bool>>),
  Behind,
}

/// The listings of every chat service, kept in the store, each asked at most once at a time.
#[derive(Clone)]
pub struct Listings {
  db: DatabaseConnection,
  spans: Arc<Spans>,
  // The ask running for each listing, which every later reading of that listing waits on rather than starting.
  running: Arc<Mutex<HashMap<String, Arc<tokio::sync::watch::Sender<bool>>>>>,
}

impl Listings {
  /// The listings of the receiver's own store, each kept for the spans the policy sets.
  pub fn new(db: DatabaseConnection) -> Self {
    Self::keeping_for(db, Spans::of_policy())
  }

  /// The listings of the receiver's own store, each kept for `spans`.
  pub fn keeping_for(db: DatabaseConnection, spans: Spans) -> Self {
    Self {
      db,
      spans: Arc::new(spans),
      running: Arc::default(),
    }
  }

  /// The spans these listings answer for.
  pub fn spans(&self) -> &Spans {
    &self.spans
  }

  /// The listing, answered off what stands kept and asked again beside the reading. `ask` lists it afresh from
  /// `service`, and its answer is kept as the JSON of it, so every reading of one listing shares the one ask.
  pub async fn read<T>(
    &self,
    asking: Asking<'_>,
    service: Arc<dyn Chat>,
    ask: impl FnOnce(Arc<dyn Chat>) -> BoxFuture<'static, Result<T, ClientFailure>> + Send + 'static,
  ) -> Read<T>
  where
    T: Serialize + DeserializeOwned + Send + 'static,
  {
    let key = format!("{} {} {}", asking.key, asking.road, asking.subject);
    let ask: Ask = Box::new(move |service| {
      Box::pin(async move {
        ask(service)
          .await
          .map(|listed| serde_json::to_value(&listed).unwrap_or(Value::Null))
          .map_err(|why| Denial::of(&why))
      })
    });
    // What stands kept, and the moment it was listed: a listing within its span is the answer and is asked again
    // beside this reading, and one past the bound no longer answers anything at all, though it is asked again as
    // eagerly as a room never listed.
    let stale = match self.listing(&key).await {
      Some((_, listed_at)) => now_ms() - listed_at >= whole(self.spans.stale),
      None => false,
    };

    if !stale && let Some((answer, listed_at, fresh)) = self.kept(&key, asking.span).await {
      if !fresh {
        self.beside(&asking, Duration::ZERO, key, service, ask).await;
      }

      return read_of(answer, listed_at);
    }

    // Nothing usable stands kept. A failure kept a while is answered the same way with no second ask; where none
    // stands the listing is asked now, waited on no longer than this reading's own bound.
    if let Some(denial) = self.denial(&key).await {
      return Read::Failed(denial);
    }

    self.beside(&asking, asking.wait, key.clone(), service, ask).await;

    match self.kept(&key, asking.span).await {
      Some((answer, listed_at, _)) => read_of(answer, listed_at),
      None => match self.denial(&key).await {
        Some(denial) => Read::Failed(denial),
        // A listing stands kept and is too old to answer with, or none ever stood: the ask of this one is still
        // running, and no failure has come from it yet.
        None => {
          if stale {
            Read::Aged
          } else {
            Read::Pending
          }
        }
      },
    }
  }

  /// The ask's answer written for a listing, with the room it was read of where it was read of one.
  async fn wrote(&self, key: &str, road: &str, room: Option<i64>, answer: Value) {
    if let Err(why) = run(
      &self.db,
      r#"INSERT INTO "chat_listings"
           ("listing", "road", "chat_id", "answer", "listed_at", "failed_at", "ask_status", "ask_code", "ask_said")
         VALUES ($1, $2, $3, $4, $5, 0, NULL, NULL, NULL)
         ON CONFLICT ("listing") DO UPDATE SET
           "road" = $2, "chat_id" = $3, "answer" = $4, "listed_at" = $5,
           "failed_at" = 0, "ask_status" = NULL, "ask_code" = NULL, "ask_said" = NULL"#,
      vec![key.into(), road.into(), room.into(), answer.to_string().into(), now_ms().into()],
    )
    .await
    {
      eprintln!("bmo-receiver: the {key} listing was not kept: {}", why.detail);
    }
  }

  /// An ask that brought no list, kept a while before the listing is asked again. What stands kept of the list
  /// itself is left where it stands, so a room that answered once is read off that answer while its service is
  /// out of reach.
  async fn failed(&self, key: &str, road: &str, room: Option<i64>, denial: &Denial) {
    eprintln!("bmo-receiver: the {key} listing brought no list: {}", denial.said);

    if let Err(why) = run(
      &self.db,
      r#"INSERT INTO "chat_listings"
           ("listing", "road", "chat_id", "answer", "listed_at", "failed_at", "ask_status", "ask_code", "ask_said")
         VALUES ($1, $2, $3, NULL, 0, $4, $5, $6, $7)
         ON CONFLICT ("listing") DO UPDATE SET
           "road" = $2, "failed_at" = $4, "ask_status" = $5, "ask_code" = $6, "ask_said" = $7"#,
      vec![
        key.into(),
        road.into(),
        room.into(),
        now_ms().into(),
        denial.status.map(i64::from).into(),
        denial.code.clone().into(),
        denial.said.clone().into(),
      ],
    )
    .await
    {
      eprintln!("bmo-receiver: the failure of the {key} listing was not kept: {}", why.detail);
    }
  }

  /// Starts the ask where none runs and waits for it where `asking` says this reading has nothing to answer with;
  /// a reading that finds one already running waits on nothing. The ask never runs in the reading's own task: a
  /// reading that stops waiting, or whose call ends, leaves it running to its end, and what it brings back stands
  /// for whoever reads next.
  async fn beside(
    &self,
    asking: &Asking<'_>,
    wait: Duration,
    key: String,
    service: Arc<dyn Chat>,
    ask: Ask,
  ) {
    let road = asking.road.to_owned();

    match self.claim(&key) {
      Claim::Leader(done) => {
        let (said, subject, asked) = (asking.said, asking.subject, asking.asked);
        let mut notice = done.subscribe();

        println!("bmo-receiver: asking the {road} road to list {said} of {subject} ({asked})");

        let room = asking.room;
        let listings = self.clone();

        tokio::spawn(async move {
          let outcome = tokio::time::timeout(listings.spans.ask, ask(service)).await;

          match outcome {
            Ok(Ok(answer)) => listings.wrote(&key, &road, room, answer).await,
            Ok(Err(denial)) => listings.failed(&key, &road, room, &denial).await,
            Err(_) => {
              listings.failed(&key, &road, room, &Denial::outlasted(listings.spans.ask)).await;
            }
          }

          // The claim is let go only once the row stands written, so no reading claims an ask of what is already
          // kept, and no second ask runs behind the one that just answered.
          listings.let_go(&key);

          let _ = done.send(true);
        });

        // The reading that asked for the listing is the one that waits for it, and no longer than it said it
        // would; the ask goes on without it.
        if !wait.is_zero() {
          let _ = tokio::time::timeout(wait, notice.wait_for(|listed| *listed)).await;
        }
      }
      Claim::Behind => {}
    }
  }

  fn claim(&self, key: &str) -> Claim {
    let mut running = self.running.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

    if running.contains_key(key) {
      return Claim::Behind;
    }

    let (done, _) = tokio::sync::watch::channel(false);
    let done = Arc::new(done);

    running.insert(key.to_owned(), done.clone());

    Claim::Leader(done)
  }

  /// The listing's ask let go, so the next reading may claim another.
  fn let_go(&self, key: &str) {
    self
      .running
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner())
      .retain(|claimed, _| claimed != key);
  }

  /// What is kept of a listing, and the moment it was listed, whatever its age.
  async fn listing(&self, key: &str) -> Option<(String, i64)> {
    let row = self.row(key).await?;

    row.answer.map(|answer| (answer, row.listed_at))
  }

  /// What is kept of a listing within `span`, where an answer stands at all and is no older than the bound past
  /// which no listing answers anything.
  async fn kept(&self, key: &str, span: Duration) -> Option<(String, i64, bool)> {
    let (answer, listed_at) = self.listing(key).await?;
    let now = now_ms();

    (now - listed_at < whole(self.spans.stale)).then(|| (answer, listed_at, now - listed_at < whole(span)))
  }

  /// What the last ask left behind where it brought no list, while it is kept as failed.
  async fn denial(&self, key: &str) -> Option<Denial> {
    let row = self.row(key).await?;

    (row.failed_at > row.listed_at && now_ms() - row.failed_at < whole(self.spans.failed))
      .then(|| row.denial())
      .flatten()
  }

  async fn row(&self, key: &str) -> Option<Row> {
    one(
      &self.db,
      r#"SELECT "answer", "listed_at", "failed_at", "ask_status", "ask_code", "ask_said"
         FROM "chat_listings" WHERE "listing" = $1"#,
      vec![key.into()],
    )
    .await
    .ok()
    .flatten()
    .map(|row| Row {
      answer: text(&row, "answer"),
      listed_at: number(&row, "listed_at"),
      failed_at: number(&row, "failed_at"),
      status: row.try_get::<Option<i64>>("", "ask_status").ok().flatten(),
      code: text(&row, "ask_code"),
      said: text(&row, "ask_said"),
    })
  }
}

/// What a reading answers with, of a kept answer that is no list at all read as no answer.
fn read_of<T: DeserializeOwned>(answer: String, listed_at: i64) -> Read<T> {
  match serde_json::from_str::<T>(&answer) {
    Ok(value) => Read::Listed(value, listed_at),
    Err(why) => Read::Failed(Denial {
      status: None,
      code: None,
      said: format!("what stands kept is no list: {why}"),
    }),
  }
}

fn whole(span: Duration) -> i64 {
  i64::try_from(span.as_millis()).unwrap_or(i64::MAX)
}

fn text(row: &QueryResult, column: &str) -> Option<String> {
  row.try_get::<Option<String>>("", column).ok().flatten()
}

fn number(row: &QueryResult, column: &str) -> i64 {
  row.try_get::<i64>("", column).unwrap_or(0)
}
