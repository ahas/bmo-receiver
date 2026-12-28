//! What was said in the rooms other sessions answer (docs/messages.md, 「What was said elsewhere」): the
//! `[elsewhere]` lines a session is told, and the search of the same rooms. Both hold to one rule of what the person
//! the agent serves may hear: their own words, and the agent's words to them.

use std::collections::BTreeMap;

use sea_orm::{ConnectionTrait, Value as Bound};
use serde::{Deserialize, Serialize};

use super::generation;
use super::instructions;
use super::lane::{Lane, agent_of};
use super::live;
use super::output_language::generation_of;
use super::shape::clock;
use crate::accounts::{self, Concerned};
use crate::receiver::wake::agents;
use crate::receiver::{Receiver, rows};
use crate::store::settings;
use crate::{Fault, all, now_ms};
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::fill_marks;

// What each session's mark is kept under.
const TOLD: &str = "elsewhere_told:";

/// The mark a session was last told up to, on the generation it stood on.
#[derive(Debug, Serialize, Deserialize)]
struct Record {
  generation: Option<i64>,
  rowid: i64,
}

/// How far a send's lines reach, recorded once the send is taken.
#[derive(Clone, Debug)]
pub struct Told {
  session: String,
  generation: Option<i64>,
  rowid: i64,
}

/// The session a send goes into.
pub struct Into<'a> {
  /// The key of the session's lane.
  pub lane: &'a str,
  pub unified: bool,
  pub session: &'a str,
  /// The rooms whose words the send carries, its own first.
  pub rooms: &'a [i64],
  /// What the send's round has already put into it.
  pub carried: Option<&'a Told>,
}

/// The `[elsewhere]` lines of a send, none where nothing new may be told. What cannot be read costs the send
/// nothing but these lines, and leaves the mark where it stood.
pub async fn lines(receiver: &Receiver, into: &Into<'_>) -> Option<(String, Told)> {
  match tokio::time::timeout(receiver.answer_within(), read(receiver, into)).await {
    Ok(Ok(read)) => read,
    Ok(Err(why)) => {
      eprintln!("chat {:?}: what was said elsewhere was not read: {why}", into.rooms);
      None
    }
    Err(_) => {
      eprintln!("chat {:?}: what was said elsewhere was not read in time", into.rooms);
      None
    }
  }
}

async fn read(receiver: &Receiver, into: &Into<'_>) -> Result<Option<(String, Told)>, String> {
  let policy = &CHAT_ROUND.elsewhere;
  let db = receiver.db();
  let failed = |why: Fault| why.detail;
  let within = now_ms() - policy.within_ms;
  let kept: Option<Record> = settings::get(db, &format!("{TOLD}{}", into.session))
    .await
    .map_err(failed)?
    .and_then(|kept| serde_json::from_str(&kept).ok());

  // The cheap read first: with no new row nothing of the agency or the units is asked. The kept mark is not the
  // floor, since a session opened anew under it is told the whole stretch again.
  let carried = into.carried.map(|told| told.rowid).unwrap_or_default();

  if newest_rooms(db, carried, within).await.map_err(failed)?.is_empty() {
    return Ok(None);
  }

  let (generation, renewing) = generation::standing(receiver, into.lane, into.unified, into.session)
    .await
    .map_err(failed)?;
  let held = kept.filter(|kept| !renewing && kept.generation == generation).map(|kept| kept.rowid);
  let since = held.unwrap_or_default().max(carried);
  let rooms = newest_rooms(db, since, within).await.map_err(failed)?;
  let Some(newest) = rooms.iter().map(|(_, rowid)| *rowid).max() else { return Ok(None) };
  let agent = agent_of(into.lane);

  for room in into.rooms {
    if !accounts::holds_the_served_alone(receiver, &agent, *room).await {
      return Ok(None);
    }
  }

  let Some(reach) = Reach::of(receiver, &agent).await? else { return Ok(None) };
  let lane = Lane::of_key(into.lane);
  let mut found = Vec::new();

  for (room, _) in rooms {
    if into.rooms.contains(&room) {
      continue;
    }

    // A room whose working session this one is holds its words already, those of its live talk among them, which
    // the talk hands over by its own road.
    let working = Lane::of_room(db, &agent, room).await.map_err(failed)?;
    let current = into.rooms.first().copied().unwrap_or(room);

    if working.scope(into.unified, room) == lane.scope(into.unified, current) {
      continue;
    }

    let Some(open) = reach.room(receiver, room).await? else { continue };
    let sought = Sought {
      after: since,
      within,
      text: None,
      count: None,
    };

    found.extend(reach.said(db, room, open, &sought).await.map_err(failed)?);
  }

  if found.is_empty() {
    return Ok(None);
  }

  let told = Told {
    session: into.session.to_owned(),
    generation,
    rowid: newest,
  };

  Ok(Some((written(receiver, found).await.map_err(failed)?, told)))
}

/// The lines recorded as told, their send taken by `session`, which names a session that had no generation yet when
/// they were made.
pub async fn told(receiver: &Receiver, told: Told, session: Option<&str>) {
  let Told {
    session: mut taken,
    mut generation,
    rowid,
  } = told;

  if generation.is_none() {
    if let Some(session) = session {
      taken = session.to_owned();
    }

    generation = generation_of(receiver, &taken).await;
  }

  let Ok(value) = serde_json::to_string(&Record { generation, rowid }) else {
    return;
  };
  let key = format!("{TOLD}{taken}");

  if let Err(why) = settings::set(receiver.db(), &key, &value).await {
    eprintln!("the mark told under {key} was not recorded: {}", why.detail);
  }
}

/// What a session was told, let go: a folded or ended session holds none of it.
pub async fn forget(db: &impl ConnectionTrait, session: &str) -> Result<(), Fault> {
  settings::forget(db, &format!("{TOLD}{session}")).await
}

/// One message a search found.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
  pub chat_id: i64,
  pub title: String,
  pub message_id: i64,
  pub sent_at: i64,
  pub who: String,
  pub text: String,
}

/// The newest `count` messages carrying `text` in their words that a round of `agent` in the room `asked` may find,
/// oldest first: in a room that holds the served person and the agent alone, those of every room that person may
/// hear; anywhere else, those of that room alone.
pub async fn search(
  receiver: &Receiver,
  agent: &str,
  asked: i64,
  text: &str,
  count: usize,
) -> Result<Vec<Hit>, String> {
  let db = receiver.db();
  let failed = |why: Fault| why.detail;
  let Some(reach) = Reach::of(receiver, agent).await? else { return Ok(Vec::new()) };
  let rooms = match accounts::holds_the_served_alone(receiver, agent, asked).await {
    true => newest_rooms(db, 0, 0)
      .await
      .map_err(failed)?
      .into_iter()
      .map(|(room, _)| room)
      .collect(),
    false => vec![asked],
  };
  let sought = Sought {
    after: 0,
    within: 0,
    text: Some(text),
    count: Some(count),
  };
  let mut found = Vec::new();

  for room in rooms {
    // The words are matched before the room is judged, so only a room with a match is asked about.
    if reach.said(db, room, Open::Whole, &sought).await.map_err(failed)?.is_empty() {
      continue;
    }

    if let Some(open) = reach.room(receiver, room).await? {
      found.extend(reach.said(db, room, open, &sought).await.map_err(failed)?);
    }
  }

  found.sort_by_key(|said| (said.sent_at, said.rowid));
  found.drain(..found.len().saturating_sub(count));

  let mut titles = BTreeMap::new();
  let mut hits = Vec::new();

  for said in found {
    hits.push(Hit {
      chat_id: said.chat_id,
      title: title(receiver, &mut titles, said.chat_id).await.map_err(failed)?,
      message_id: said.message_id,
      sent_at: said.sent_at,
      who: said.who,
      text: cut(&said.text, CHAT_ROUND.elsewhere.hit_chars),
    });
  }

  Ok(hits)
}

// The rooms holding a row after the mark `after` sent since `within`, each with its newest row.
async fn newest_rooms(
  db: &impl ConnectionTrait,
  after: i64,
  within: i64,
) -> Result<Vec<(i64, i64)>, Fault> {
  all(
    db,
    r#"SELECT "chat_id", MAX("rowid") AS "newest" FROM "messages" WHERE "rowid" > $1 AND "sent_at" >= $2
       GROUP BY "chat_id" ORDER BY "chat_id""#,
    vec![after.into(), within.into()],
  )
  .await?
  .iter()
  .map(|row| Ok((row.try_get("", "chat_id")?, row.try_get("", "newest")?)))
  .collect()
}

// How much of a room the person the agent serves may hear.
#[derive(Clone, Copy)]
pub(super) enum Open {
  // A room of theirs and the agent's alone.
  Whole,
  // A room with others in it, from the moment they joined: their words and the agent's to them.
  Shared { since: i64 },
}

// Which rows of a room are asked for.
struct Sought<'a> {
  after: i64,
  within: i64,
  text: Option<&'a str>,
  count: Option<usize>,
}

struct Said {
  rowid: i64,
  chat_id: i64,
  message_id: i64,
  sent_at: i64,
  own: bool,
  who: String,
  text: String,
}

// The person the agent serves, as their words are told apart in any room.
pub(super) struct Reach {
  agent: String,
  account: i64,
  numbers: Vec<i64>,
}

impl Reach {
  // None where the agent serves no one account.
  pub(super) async fn of(receiver: &Receiver, agent: &str) -> Result<Option<Self>, String> {
    let Concerned::Account(account) = accounts::concerned_with(receiver, agent).await else {
      return Ok(None);
    };
    let numbers = accounts::sender_numbers(receiver, account).await?;

    Ok(Some(Reach {
      agent: agent.to_owned(),
      account,
      numbers,
    }))
  }

  // None where the room is another agent's, one shared with other servers, or one the person is not in now or whose
  // time of joining is not kept.
  pub(super) async fn room(&self, receiver: &Receiver, chat_id: i64) -> Result<Option<Open>, String> {
    let why = crate::listings::Asked::By("what was said elsewhere");

    if !agents::answers(receiver, &self.agent, chat_id, why)
      .await
      .map_err(|why| why.to_string())?
    {
      return Ok(None);
    }

    if accounts::holds_the_served_alone(receiver, &self.agent, chat_id).await {
      return Ok(Some(Open::Whole));
    }

    if receiver.roads().federated(chat_id).await? {
      return Ok(None);
    }

    let member = accounts::member(receiver.db(), chat_id, self.account).await.map_err(|why| why.detail)?;

    Ok(member.and_then(|member| member.added_at).map(|since| Open::Shared { since }))
  }

  // The room's rows the person may hear, oldest first.
  async fn said(
    &self,
    db: &impl ConnectionTrait,
    chat_id: i64,
    open: Open,
    sought: &Sought<'_>,
  ) -> Result<Vec<Said>, Fault> {
    let mut values: Vec<Bound> = vec![
      chat_id.into(),
      sought.after.into(),
      sought.within.into(),
      self.agent.clone().into(),
      live::SOUND.into(),
    ];
    let mut bind = |value: Bound| {
      values.push(value);
      format!("${}", values.len())
    };
    let mut theirs = Vec::new();

    for number in &self.numbers {
      theirs.push(bind((*number).into()));
    }

    let theirs = theirs.join(", ");
    let mut conditions = String::new();
    // The agent's words to another of a shared room may repeat what that other said, so only those to the person
    // are theirs to hear: what a round of their words alone said, and a reply to them.
    let mut own = r#""m"."agent_name" = $4"#.to_owned();

    if let Open::Shared { since } = open {
      conditions = format!(r#" AND "m"."sent_at" >= {}"#, bind(since.into()));
      own = format!(
        r#"{own} AND ("m"."answered_sender" IN ({theirs}) OR EXISTS (SELECT 1 FROM "messages" "t"
             WHERE "t"."chat_id" = "m"."chat_id" AND "t"."agent_name" IS NULL AND "t"."sender_id" IN ({theirs})
               AND ("t"."message_id" = "m"."reply_to_message_id"
                 OR "t"."message_id"::text = "m"."live"::jsonb ->> 'answers')))"#
      );
    }

    if let Some(text) = sought.text {
      let text = bind(text.into());
      conditions.push_str(&format!(
        r#" AND (strpos(lower("m"."text"), lower({text})) > 0 OR strpos(lower("m"."transcript"), lower({text})) > 0)"#
      ));
    }

    let limit = match sought.count {
      Some(count) => format!(" LIMIT {}", bind((count as i64).into())),
      None => String::new(),
    };
    let sql = format!(
      r#"SELECT "m"."rowid", "m"."message_id", "m"."sent_at", "m"."agent_name", "m"."sender_name", "m"."text",
           "m"."transcript"
         FROM "messages" "m" WHERE "m"."chat_id" = $1 AND "m"."rowid" > $2 AND "m"."sent_at" >= $3
           AND "m"."deleted_at" IS NULL AND "m"."kind" IS DISTINCT FROM $5 AND "m"."kind" IS DISTINCT FROM 'thinking'
           AND (("m"."agent_name" IS NULL AND "m"."sender_id" IN ({theirs})) OR ({own})){conditions}
         ORDER BY "m"."sent_at" DESC, "m"."rowid" DESC{limit}"#
    );
    let mut said = Vec::new();

    for row in all(db, &sql, values).await?.iter().rev() {
      let agent: Option<String> = row.try_get("", "agent_name")?;
      let written: String = row.try_get("", "text")?;
      let heard: Option<String> = row.try_get("", "transcript")?;
      let text = match written.trim().is_empty() {
        true => heard.unwrap_or_default(),
        false => written,
      };

      if text.trim().is_empty() {
        continue;
      }

      said.push(Said {
        rowid: row.try_get("", "rowid")?,
        chat_id,
        message_id: row.try_get("", "message_id")?,
        sent_at: row.try_get("", "sent_at")?,
        own: agent.is_some(),
        who: match agent {
          Some(_) => CHAT_ROUND.elsewhere.you.clone(),
          None => row.try_get("", "sender_name")?,
        },
        text,
      });
    }

    Ok(said)
  }
}

// The words on one line, at most `most` characters of them.
pub(super) fn cut(words: &str, most: usize) -> String {
  let words = words.split_whitespace().collect::<Vec<_>>().join(" ");

  match words.char_indices().nth(most) {
    Some((at, _)) => format!("{}{}", &words[..at], CHAT_ROUND.elsewhere.cut),
    None => words,
  }
}

async fn title(
  receiver: &Receiver,
  titles: &mut BTreeMap<i64, String>,
  chat_id: i64,
) -> Result<String, Fault> {
  if let Some(title) = titles.get(&chat_id) {
    return Ok(title.clone());
  }

  let title = rows::chat_title(receiver.db(), chat_id).await?.unwrap_or_default();

  titles.insert(chat_id, title.clone());

  Ok(title)
}

// The person's words filled in first and then the agent's, newest first, as far as the policy's bounds hold, and
// read in the order they were sent; what did not fit counted by room.
async fn written(receiver: &Receiver, mut found: Vec<Said>) -> Result<String, Fault> {
  let policy = &CHAT_ROUND.elsewhere;
  let mut titles = BTreeMap::new();
  let mut shown = Vec::new();
  let mut left: BTreeMap<i64, usize> = BTreeMap::new();
  let mut chars = 0;

  found.sort_by_key(|said| (said.own, std::cmp::Reverse((said.sent_at, said.rowid))));

  for said in found {
    let line = fill_marks(
      &policy.line,
      &[
        ("at", &clock(said.sent_at)),
        ("chat", &said.chat_id.to_string()),
        ("title", &title(receiver, &mut titles, said.chat_id).await?),
        ("message", &said.message_id.to_string()),
        ("who", &said.who),
        ("text", &cut(&said.text, policy.line_chars)),
      ],
    );
    let taken = line.chars().count();

    if shown.len() < policy.lines && chars + taken <= policy.chars {
      chars += taken;
      shown.push((said.sent_at, said.rowid, line));
    } else {
      *left.entry(said.chat_id).or_default() += 1;
    }
  }

  shown.sort();

  let mut lines = vec![instructions::plain(&policy.tag, &policy.head, now_ms())];

  lines.extend(shown.into_iter().map(|(.., line)| line));

  if !left.is_empty() {
    let mut rooms = Vec::new();

    for (chat_id, count) in left {
      rooms.push(fill_marks(
        &policy.more_room,
        &[
          ("chat", &chat_id.to_string()),
          ("title", &title(receiver, &mut titles, chat_id).await?),
          ("count", &count.to_string()),
        ],
      ));
    }

    lines.push(fill_marks(&policy.more, &[("rooms", &rooms.join(", "))]));
  }

  Ok(lines.join("\n"))
}
