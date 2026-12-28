//! What the agent's other sessions work on now, as `[work]` lines (docs/messages.md, 「Where the work stands」):
//! told to a room that may see all of it, and to a working session only where it changed.

use sea_orm::ConnectionTrait;
use serde::{Deserialize, Serialize};

use super::elsewhere::Reach;
use super::generation;
use super::lane::agent_of;
use super::output_language::generation_of;
use crate::Fault;
use crate::accounts;
use crate::receiver::{Receiver, rows};
use crate::store::settings;
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::fill_marks;

// What each session was last told is kept under.
const TOLD: &str = "work_told:";

#[derive(Debug, Serialize, Deserialize)]
struct Record {
  generation: Option<i64>,
  lines: String,
}

/// The lines a send carries, recorded once the send is taken.
#[derive(Clone, Debug)]
pub struct Told {
  session: String,
  generation: Option<i64>,
  lines: String,
}

/// One line for each lane of `agent` working now but `except`, empty where none does. A lane in a room the served
/// person may not hear is told only as busy elsewhere, once however many there are.
pub async fn lines(receiver: &Receiver, agent: &str, except: &str) -> Result<Vec<String>, Fault> {
  let working = receiver.loops().working(agent, except);
  let mut lines = Vec::new();
  let mut unseen = false;

  if working.is_empty() {
    return Ok(lines);
  }

  let reach = Reach::of(receiver, agent).await.map_err(Fault::new)?;

  for (room, doing) in working {
    let may = match &reach {
      Some(reach) => reach.room(receiver, room).await.unwrap_or_else(|why| {
        eprintln!("chat {room}: whether its work may be told was not read, so it is not: {why}");
        None
      }),
      None => None,
    };

    if may.is_none() {
      unseen = true;
      continue;
    }

    let title = rows::chat_title(receiver.db(), room).await?.unwrap_or_default();
    let tools: Vec<&str> = doing.tools.iter().map(|tool| tool.text.as_str()).collect();
    let marks = [
      ("state", doing.state),
      ("room", &room.to_string()),
      ("title", &title),
      ("tools", &tools.join("; ")),
    ];

    lines.push(fill_marks(&CHAT_ROUND.live_lane.work_now, &marks));
  }

  if unseen {
    lines.push(CHAT_ROUND.live_lane.work_elsewhere.clone());
  }

  Ok(lines)
}

/// The `[work]` lines owed to the working session `session` of the lane `lane` with a send into `room`: none
/// where the room may not see all the agent's work, or the session holds them already.
pub async fn owed(
  receiver: &Receiver,
  lane: &str,
  unified: bool,
  session: &str,
  room: i64,
) -> Option<(String, Told)> {
  read(receiver, lane, unified, session, room).await.unwrap_or_else(|why| {
    eprintln!("chat {room}: what the other sessions work on was not read: {}", why.detail);
    None
  })
}

async fn read(
  receiver: &Receiver,
  lane: &str,
  unified: bool,
  session: &str,
  room: i64,
) -> Result<Option<(String, Told)>, Fault> {
  let db = receiver.db();
  let agent = agent_of(lane);

  if !accounts::holds_the_served_alone(receiver, &agent, room).await {
    return Ok(None);
  }

  let current = lines(receiver, &agent, lane).await?.join("\n");
  let kept: Option<Record> = settings::get(db, &format!("{TOLD}{session}"))
    .await?
    .and_then(|kept| serde_json::from_str(&kept).ok());

  if current.is_empty() && kept.is_none() {
    return Ok(None);
  }

  let (generation, renewing) = generation::standing(receiver, lane, unified, session).await?;
  let held = kept
    .filter(|kept| !renewing && kept.generation == generation)
    .map(|kept| kept.lines)
    .unwrap_or_default();

  if held == current {
    return Ok(None);
  }

  let said = match current.is_empty() {
    true => CHAT_ROUND.live_lane.work_idle.clone(),
    false => current.clone(),
  };
  let told = Told {
    session: session.to_owned(),
    generation,
    lines: current,
  };

  Ok(Some((said, told)))
}

/// The lines recorded as told, their send taken by `session`, which names a session that had no generation yet
/// when they were made.
pub async fn told(receiver: &Receiver, told: Told, session: Option<&str>) {
  let Told {
    session: mut taken,
    mut generation,
    lines,
  } = told;

  if generation.is_none() {
    if let Some(session) = session {
      taken = session.to_owned();
    }

    generation = generation_of(receiver, &taken).await;
  }

  let Ok(value) = serde_json::to_string(&Record { generation, lines }) else {
    return;
  };
  let key = format!("{TOLD}{taken}");

  if let Err(why) = settings::set(receiver.db(), &key, &value).await {
    eprintln!("the work told under {key} was not recorded: {}", why.detail);
  }
}

/// What a session was told, let go: a folded or ended session holds none of it.
pub async fn forget(db: &impl ConnectionTrait, session: &str) -> Result<(), Fault> {
  settings::forget(db, &format!("{TOLD}{session}")).await
}
