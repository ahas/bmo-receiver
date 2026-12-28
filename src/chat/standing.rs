//! Where the work the agent ordered stands, read off the job service's items and the agency's jobs
//! (docs/messages.md, 「Where the work stands」).

use std::collections::{BTreeMap, BTreeSet};

use receiver_policy::chat_round::CHAT_ROUND;
use receiver_ports::agency::ListedJob;
use receiver_ports::job::{Item, ItemsAsk};
use serde::Serialize;

use crate::accounts::{self, Concerned};
use crate::now_ms;
use crate::receiver::Receiver;

// The labels the pipeline writes: who ordered an item, and the room it was asked in where its queue is another's.
const ORDERED_BY: &str = "ordered-by";
const ASKED_IN: &str = "asked-in";

// The states of the items not over, and of the jobs under way.
const UNFINISHED: [&str; 4] = ["draft", "open", "leased", "held"];
// The phase of a close whose commit stands on main and is not live.
const ON_MAIN: &str = "waiting-batch";
const UNDER_WAY: [&str; 3] = ["starting", "running", "reviewing"];

/// The agent's items by where they stand.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Standing {
  pub in_progress: Vec<Entry>,
  pub stopped: Vec<Entry>,
  pub not_started: Vec<Entry>,
  pub finished: Vec<Entry>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
  pub item: i64,
  pub title: String,
  /// The role its job runs as and when that job began, for one in progress.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub role: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub since: Option<i64>,
  /// Why it stands where it does, for one stopped or not yet approved.
  #[serde(skip_serializing_if = "Option::is_none")]
  pub why: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub ended_at: Option<i64>,
}

/// The work of `agent` that the room `room` may hear: all the served person's where that person and the agent have
/// the room to themselves, else only what was asked in it. Nothing is answered where either list was not read.
pub async fn read(receiver: &Receiver, agent: &str, room: i64) -> Result<Standing, String> {
  let account = match accounts::holds_the_served_alone(receiver, agent, room).await {
    true => match accounts::concerned_with(receiver, agent).await {
      Concerned::Account(account) => Some(account),
      _ => None,
    },
    false => None,
  };
  let label = format!("{ORDERED_BY}={agent}");
  let agency = &receiver.units().agency;
  let job = &receiver.units().job;
  let failed = |why: receiver_ports::http::PortFailure| why.to_string();
  let running = agency.running_jobs().await.map_err(failed)?;
  let recent = agency.recent_jobs().await.map_err(failed)?;
  let since = now_ms() - CHAT_ROUND.standing.within_ms;
  let mut ended: BTreeMap<i64, i64> = BTreeMap::new();

  for one in &recent {
    if let (Some(item), Some(at)) = (one.item_id, one.ended_at.filter(|at| *at >= since)) {
      let latest = ended.entry(item).or_default();

      *latest = at.max(*latest);
    }
  }

  let unfinished = ItemsAsk {
    label: label.clone(),
    states: UNFINISHED.to_vec(),
    ids: Vec::new(),
  };
  let mut items = job.items(&unfinished).await.map_err(failed)?;
  let listed: BTreeSet<i64> = items.iter().map(|item| item.id).collect();
  let over: Vec<i64> = ended.keys().copied().filter(|item| !listed.contains(item)).collect();

  if !over.is_empty() {
    let ask = ItemsAsk {
      label,
      states: Vec::new(),
      ids: over,
    };

    items.extend(job.items(&ask).await.map_err(failed)?);
  }

  items.retain(|item| match account {
    Some(account) => item.account == Some(account),
    None => asked_in(item, room),
  });

  Ok(sorted(items, &running, &ended))
}

fn asked_in(item: &Item, room: i64) -> bool {
  let number = room.to_string();

  item.room_id == Some(room)
    || item.scope.as_deref() == Some(number.as_str())
    || item.labels.get(ASKED_IN) == Some(&number)
}

fn sorted(items: Vec<Item>, running: &[ListedJob], ended: &BTreeMap<i64, i64>) -> Standing {
  let said = &CHAT_ROUND.standing;
  let mut standing = Standing::default();

  for item in items {
    let job = running
      .iter()
      .filter(|job| job.item_id == Some(item.id) && UNDER_WAY.contains(&job.state.as_str()))
      .max_by_key(|job| job.id);
    let mut entry = Entry {
      item: item.id,
      title: item.title,
      role: None,
      since: None,
      why: None,
      ended_at: None,
    };

    match (item.state.as_str(), job) {
      // Folded into another or dropped: neither under way nor finished.
      ("merged" | "dropped", _) => {}
      ("held", _) => {
        entry.why = item.hold.map(|hold| hold.reason);
        standing.stopped.push(entry);
      }
      (_, Some(job)) => {
        entry.role = job.role_name.clone();
        entry.since = job.started_at;
        standing.in_progress.push(entry);
      }
      _ if item.close_record.iter().any(|close| close.phase == ON_MAIN) => {
        entry.why = Some(said.not_live.clone());
        standing.stopped.push(entry);
      }
      ("leased", None) => {
        entry.why = Some(said.no_job.clone());
        standing.stopped.push(entry);
      }
      ("draft", None) => {
        entry.why = Some(said.unapproved.clone());
        standing.not_started.push(entry);
      }
      ("open", None) => standing.not_started.push(entry),
      ("done", None) if !item.close_record.is_empty() => {
        entry.why = Some(said.not_merged.clone());
        standing.stopped.push(entry);
      }
      ("done", None) => {
        if let Some(at) = ended.get(&entry.item) {
          entry.ended_at = Some(*at);
          standing.finished.push(entry);
        }
      }
      _ => {}
    }
  }

  standing
}
