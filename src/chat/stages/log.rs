//! The round log of the instruction pipeline (docs/instruction.md, 「The round log」): a row for every turn of a round
//! and one for its end, each told on the event stream as it is written, under the turn's speaker, and
//! read back by round.

use sea_orm::{ConnectionTrait, QueryResult};
use serde_json::{Value, json};

use crate::chat::conversation::Conversations;
use crate::receiver::Receiver;
use crate::store::{Fault, settings};
use crate::{all, now_ms, one, run};

/// What reaches the agent on a turn of the round (docs/bmo-window.md, 「A message and an instruction」): a message,
/// the room's words, or a system instruction the round itself opens. A screen tells a message received only on the
/// first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
  Message,
  System,
}

impl Input {
  pub fn word(self) -> &'static str {
    match self {
      Self::Message => "message",
      Self::System => "system",
    }
  }
}

/// A turn of the round as it is told starting: its place from 1 among the turns of its sort and how many there
/// are, the name its row of the log goes by and what reaches the agent on it.
#[derive(Clone, Copy, Debug)]
pub struct Started<'a> {
  pub number: usize,
  pub count: usize,
  pub question: &'a str,
  pub input: Input,
}

/// The name the message turn's row goes by.
pub const MESSAGE: &str = "message";

/// The name the row of the turn showing the words that arrived meanwhile goes by.
pub const ARRIVED: &str = "arrived";

impl Started<'static> {
  /// The round's message turn: the one turn of its sort, carrying the room's words.
  pub fn message() -> Self {
    Started {
      number: 1,
      count: 1,
      question: MESSAGE,
      input: Input::Message,
    }
  }
}

/// A turn of the round told as it starts, before its answer (docs/instruction.md, 「The round log」), as the agent's
/// own. It is no row of the log.
pub fn tell_start(
  conversations: &Conversations,
  round: &str,
  chat_id: i64,
  agent: &str,
  started: Started<'_>,
) {
  let member = json!({
    "round": round,
    "agentName": agent,
    "number": started.number,
    "count": started.count,
    "question": started.question,
    "input": started.input.word(),
    "kind": "start",
    "at": now_ms(),
  });

  conversations.publish(crate::events::draft(chat_id, &member));
}

/// What a row of the log is a row of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
  /// The agent's own judgement whether to answer, before a round its open window alone let in.
  Supervisor,
  /// The round's own turn, whose answer is the message.
  Turn,
  /// The system instruction that shows the room's words that arrived meanwhile.
  Arrived,
  /// The audit of the people the message answers, a fixed system instruction before the chain.
  Audit,
  /// An instruction stage of the chain the message passes before it goes out.
  Stage,
  /// The round's end.
  End,
}

impl Kind {
  pub fn word(self) -> &'static str {
    match self {
      Self::Supervisor => "supervisor",
      Self::Turn => "turn",
      Self::Arrived => "arrived",
      Self::Audit => "audit",
      Self::Stage => "stage",
      Self::End => "end",
    }
  }
}

/// What the round log and the journal record where an ending names no reason: of a round that skipped with none
/// named, and of a run that failed with nothing said of why.
pub const NO_REASON: &str = "none given";

/// How a turn of the round ended: answered, answered with the message now by the send marker, skipped, no verdict
/// because it skipped naming no reason and the same turn was asked once more, or failed; and a stage's two
/// verdicts, passed with the message unchanged or revised with the whole message it wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answered {
  Answered,
  Send,
  Skip,
  NoVerdict,
  Failed,
  Passed,
  Revised,
}

impl Answered {
  pub fn word(self) -> &'static str {
    match self {
      Self::Answered => "answered",
      Self::Send => "send",
      Self::Skip => "skip",
      Self::NoVerdict => "no-verdict",
      Self::Failed => "failed",
      Self::Passed => "pass",
      Self::Revised => "revised",
    }
  }
}

/// How the round ended: its message sent, or nothing sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
  Message,
  Skip,
}

impl Ended {
  pub fn word(self) -> &'static str {
    match self {
      Self::Message => "message",
      Self::Skip => "skip",
    }
  }
}

/// One thing a round read from the brain (docs/instruction.md, 「The round log」): its path, what it holds, the brain
/// memory it is where it is one, and how it was read — `attached`, `held` or `read`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Read {
  pub path: String,
  pub holds: Option<String>,
  /// The brain memory the piece is, where it is one.
  #[serde(rename = "memoryId", default, skip_serializing_if = "Option::is_none")]
  pub memory_id: Option<i64>,
  pub how: String,
}

impl Read {
  /// Whether the piece went in full, attached or read, rather than as a mark of what the session held.
  pub fn full(&self) -> bool {
    self.how == "attached" || self.how == "read"
  }
}

/// How long a turn of the round took, and the answers of the program's turns it spanned where it spanned more
/// than one: what a turn's row carries beside its answer.
#[derive(Clone, Copy, Debug)]
pub struct Timed<'a> {
  pub ms: i64,
  pub versions: &'a [super::Spanned],
}

impl<'a> Timed<'a> {
  /// A turn that took `ms` and spanned the program's turns given.
  pub fn of(ms: i64, versions: &'a [super::Spanned]) -> Self {
    Timed { ms, versions }
  }
}

/// The log of one round as it is written: the round, the room and the agent, whose conversations tell
/// each row, the number the next row takes, counted from 1, and the answer the last turn gave, which the next is
/// compared with.
pub struct Log {
  conversations: Conversations,
  receiver: Receiver,
  round: String,
  chat_id: i64,
  agent: String,
  number: i64,
  last: Option<String>,
}

impl Log {
  pub fn new(conversations: &Conversations, round: &str, chat_id: i64, agent: &str) -> Self {
    Log {
      conversations: conversations.clone(),
      receiver: conversations.receiver(),
      round: round.to_owned(),
      chat_id,
      agent: agent.to_owned(),
      number: 1,
      last: None,
    }
  }

  /// The same log numbering its rows from `number`: the judgement before a round is its row 0.
  pub fn numbered_from(mut self, number: i64) -> Self {
    self.number = number;
    self
  }

  /// A turn of the round written down: its kind, its question, its answer where it gave one, how it ended, what
  /// the row says beside that ending (the reason a skip named, or why a run failed) and how long it took.
  pub async fn turn(
    &mut self,
    kind: Kind,
    question: &str,
    answer: Option<&str>,
    ended: Answered,
    detail: Option<&str>,
    timed: Timed<'_>,
  ) {
    let Timed { ms, versions } = timed;
    let changed = match (answer, self.last.as_deref()) {
      (Some(answer), Some(last)) => answer.trim() != last.trim(),
      _ => false,
    };
    let row = Row {
      kind,
      question,
      answer,
      changed,
      outcome: ended.word(),
      detail,
      ms,
      reads: &[],
      session: None,
      versions,
    };

    self.write(&row).await;

    if let Some(answer) = answer {
      self.last = Some(answer.to_owned());
    }
  }

  /// The round's end written down, with the row of the table it read, why it ended so, what the round read
  /// from the brain and the session its turn ran on.
  pub async fn end(&mut self, ended: Ended, detail: &str, ms: i64, reads: &[Read], session: Option<&str>) {
    let row = Row {
      kind: Kind::End,
      question: "",
      answer: None,
      changed: false,
      outcome: ended.word(),
      detail: Some(detail),
      ms,
      reads,
      session,
      versions: &[],
    };

    self.write(&row).await;
  }

  async fn write(&mut self, row: &Row<'_>) {
    let at = now_ms();
    let number = self.number;
    let loaded = if row.kind == Kind::End {
      loaded(self.receiver.db(), self.chat_id, row.session)
        .await
        .inspect_err(|why| {
          eprintln!(
            "chat {}: what the session read before the round could not be counted: {}",
            self.chat_id, why.detail
          )
        })
        .ok()
    } else {
      None
    };
    let written = run(
      self.receiver.db(),
      r#"INSERT INTO "instruction_rounds" ("round", "chat_id", "agent", "number", "question", "kind", "answer_chars",
           "changed", "outcome", "detail", "answer", "ms", "at", "reads", "session", "loaded", "versions")
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)"#,
      vec![
        self.round.clone().into(),
        self.chat_id.into(),
        self.agent.clone().into(),
        number.into(),
        row.question.into(),
        row.kind.word().into(),
        row.chars().into(),
        row.changed.into(),
        row.outcome.into(),
        row.detail.map(str::to_owned).into(),
        row.answer.map(str::to_owned).into(),
        row.ms.into(),
        at.into(),
        (!row.reads.is_empty()).then(|| serde_json::to_string(row.reads).unwrap_or_default()).into(),
        row.session.map(str::to_owned).into(),
        loaded.into(),
        (!row.versions.is_empty()).then(|| versions_json(row.versions).to_string()).into(),
      ],
    )
    .await;

    self.number += 1;

    if let Err(why) = written {
      eprintln!("chat {}: a pipeline round could not be written down: {}", self.chat_id, why.detail);
    }

    let member = json!({
      "round": self.round,
      "agentName": self.agent,
      "number": number,
      "question": row.question,
      "kind": row.kind.word(),
      "answerChars": row.chars(),
      "changed": row.changed,
      "outcome": row.outcome,
      "detail": row.detail,
      "ms": row.ms,
      "at": at,
      "reads": row.reads,
      "session": row.session,
      "loaded": loaded,
      "versions": versions_json(row.versions),
    });

    self.conversations.publish(crate::events::draft(self.chat_id, &member));
  }
}

struct Row<'a> {
  kind: Kind,
  question: &'a str,
  answer: Option<&'a str>,
  changed: bool,
  outcome: &'a str,
  detail: Option<&'a str>,
  ms: i64,
  reads: &'a [Read],
  session: Option<&'a str>,
  versions: &'a [super::Spanned],
}

// The program's turns a row's turn spanned, as the log keeps and tells them: each answer and what opened it.
fn versions_json(versions: &[super::Spanned]) -> Value {
  Value::Array(
    versions
      .iter()
      .map(|version| {
        json!({ "text": version.text, "opened": if version.handed { "handed" } else { "program" } })
      })
      .collect(),
  )
}

impl Row<'_> {
  fn chars(&self) -> i64 {
    self.answer.map_or(0, |answer| answer.chars().count() as i64)
  }
}

/// Where the round log's last row as a session's ended generation was released is kept: the end rows after it
/// alone count what the session's present generation read (docs/instruction.md, 「The round log」).
pub fn cut_key(session: &str) -> String {
  format!("loaded_cut:{session}")
}

/// A session's ended generation cut off from the count: the round log's last row written down as its cut, so the
/// next round of the session in any room counts from 0.
pub async fn cut<C: ConnectionTrait>(db: &C, session: &str) -> Result<(), Fault> {
  let last = one(db, r#"SELECT COALESCE(MAX("id"), 0) AS "last" FROM "instruction_rounds""#, vec![])
    .await?
    .map(|row| row.try_get::<i64>("", "last"))
    .transpose()?
    .unwrap_or_default();

  settings::set(db, &cut_key(session), &last.to_string()).await
}

/// How many pieces the room's earlier rounds of the session's present generation read in full before a round
/// (docs/instruction.md, 「The round log」): the latest earlier end after the session's cut, its own count and its
/// reads that went in full, a held one counting nothing; 0 where no such end of the room and session stands or the
/// round ran on no session.
pub async fn loaded<C: ConnectionTrait>(db: &C, chat_id: i64, session: Option<&str>) -> Result<i64, Fault> {
  let Some(session) = session else {
    return Ok(0);
  };
  let after = settings::get(db, &cut_key(session))
    .await?
    .and_then(|held| held.parse::<i64>().ok())
    .unwrap_or_default();
  let latest = one(
    db,
    r#"SELECT "loaded", "reads" FROM "instruction_rounds"
         WHERE "chat_id" = $1 AND "session" = $2 AND "kind" = 'end' AND "id" > $3 ORDER BY "id" DESC LIMIT 1"#,
    vec![chat_id.into(), session.into(), after.into()],
  )
  .await?;
  let Some(latest) = latest else {
    return Ok(0);
  };
  let before = latest.try_get::<Option<i64>>("", "loaded")?.unwrap_or_default();
  let full = latest
    .try_get::<Option<String>>("", "reads")?
    .and_then(|reads| serde_json::from_str::<Vec<Read>>(&reads).ok())
    .unwrap_or_default()
    .iter()
    .filter(|read| read.full())
    .count() as i64;

  Ok(before + full)
}

/// A row of the log as the routes answer it.
pub fn member(row: &QueryResult) -> Result<Value, Fault> {
  Ok(json!({
    "id": row.try_get::<i64>("", "id")?,
    "agentName": row.try_get::<String>("", "agent")?,
    "number": row.try_get::<i64>("", "number")?,
    "question": row.try_get::<String>("", "question")?,
    "kind": row.try_get::<String>("", "kind")?,
    "answerChars": row.try_get::<i64>("", "answer_chars")?,
    "changed": row.try_get::<bool>("", "changed")?,
    "outcome": row.try_get::<String>("", "outcome")?,
    "detail": row.try_get::<Option<String>>("", "detail")?,
    "answer": row.try_get::<Option<String>>("", "answer")?,
    "ms": row.try_get::<i64>("", "ms")?,
    "at": row.try_get::<i64>("", "at")?,
    "reads": row
      .try_get::<Option<String>>("", "reads")?
      .and_then(|reads| serde_json::from_str::<Vec<Read>>(&reads).ok())
      .unwrap_or_default(),
    "session": row.try_get::<Option<String>>("", "session")?,
    "loaded": row.try_get::<Option<i64>>("", "loaded")?,
    "versions": row
      .try_get::<Option<String>>("", "versions")?
      .and_then(|versions| serde_json::from_str::<Value>(&versions).ok())
      .unwrap_or_else(|| json!([])),
  }))
}

/// A room's newest rounds, at most `limit` of them, oldest first, and whether older rounds stand.
pub async fn newest_rounds<C: ConnectionTrait>(
  db: &C,
  chat_id: i64,
  limit: u64,
) -> Result<(Vec<String>, bool), Fault> {
  let rows = all(
    db,
    r#"SELECT "round" FROM "instruction_rounds" WHERE "chat_id" = $1
         GROUP BY "round" ORDER BY max("id") DESC LIMIT $2"#,
    vec![chat_id.into(), (limit + 1).into()],
  )
  .await?;
  let mut rounds = rows
    .iter()
    .map(|row| row.try_get::<String>("", "round"))
    .collect::<Result<Vec<String>, _>>()?;
  let more = rounds.len() as u64 > limit;

  rounds.truncate(limit as usize);
  rounds.reverse();

  Ok((rounds, more))
}

/// The rows of the rounds named, each round's in the order they were written, a round with none not in it.
pub async fn read<C: ConnectionTrait>(
  db: &C,
  chat_id: i64,
  rounds: &[String],
) -> Result<Vec<Value>, Fault> {
  let mut read: Vec<(String, Vec<Value>)> = vec![];

  for round in rounds {
    let rows = all(
      db,
      r#"SELECT "id", "agent", "number", "question", "kind", "answer_chars", "changed", "outcome", "detail",
                "answer", "ms", "at", "reads", "session", "loaded", "versions"
           FROM "instruction_rounds" WHERE "chat_id" = $1 AND "round" = $2 ORDER BY "id""#,
      vec![chat_id.into(), round.clone().into()],
    )
    .await?;

    if !rows.is_empty() {
      read.push((round.clone(), rows.iter().map(member).collect::<Result<Vec<Value>, Fault>>()?));
    }
  }

  Ok(read.into_iter().map(|(round, rows)| json!({ "round": round, "rows": rows })).collect())
}
