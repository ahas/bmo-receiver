//! Which files are the results of work a room asked for, read off records no send writes: the room the item was
//! raised from and the files its jobs left (docs/room-files.md, 「The result of work a room asked for」).

use std::collections::BTreeSet;

use receiver_ports::job::Item;

use crate::receiver::Receiver;

/// Why an item lifts the room rule for no file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoResult {
  NoItem,
  NotAskedHere,
  NoneLeft,
  Unread,
}

/// The SHA-256 of every file the jobs of item `item` left, where its work was asked for in the room `room`.
pub async fn left_for(receiver: &Receiver, item: i64, room: i64) -> Result<BTreeSet<String>, NoResult> {
  let first = read(receiver, item).await?.ok_or(NoResult::NoItem)?;

  if asked_room(receiver, &first).await? != Some(room) {
    return Err(NoResult::NotAskedHere);
  }

  let jobs = receiver.units().agency.jobs_of(item).await.map_err(|why| unread(item, &why))?;
  let left: BTreeSet<String> =
    jobs.into_iter().flat_map(|job| job.results).map(|result| result.sha256).collect();

  if left.is_empty() { Err(NoResult::NoneLeft) } else { Ok(left) }
}

async fn read(receiver: &Receiver, item: i64) -> Result<Option<Item>, NoResult> {
  receiver.units().job.item(item).await.map_err(|why| unread(item, &why))
}

fn unread(item: i64, why: &dyn std::fmt::Display) -> NoResult {
  eprintln!("item {item}: its record was not read for a send of its result: {why}");

  NoResult::Unread
}

// The room the work was asked in: the one the item's labels name, else those of the items it was raised from, else
// the room the item itself stands in.
async fn asked_room(receiver: &Receiver, first: &Item) -> Result<Option<i64>, NoResult> {
  let mut seen = BTreeSet::from([first.id]);
  let mut item = first.clone();

  loop {
    if let Some(room) = labelled_room(&item) {
      return Ok(Some(room));
    }

    let Some(parent) = item.raised_by.filter(|parent| seen.insert(*parent)) else { break };
    let Some(above) = read(receiver, parent).await? else { break };

    item = above;
  }

  Ok(first.room_id.or_else(|| first.scope.as_deref()?.trim().parse().ok()))
}

// `asked-in` is a room's number, `asked-messages` `<room>:<number,…>`.
fn labelled_room(item: &Item) -> Option<i64> {
  let room = |value: &String| value.split(':').next()?.trim().parse().ok();

  item
    .labels
    .get("asked-in")
    .and_then(room)
    .or_else(|| item.labels.get("asked-messages").and_then(room))
}
