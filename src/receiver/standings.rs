//! The record of where a supervisor's account stood in a room and went from it (docs/wake.md, 「Who reaches the
//! session」): one row for each room, supervisor and chat service, with when it was last seen standing there, when
//! it left, and whether the room named it as it left. A leaving and a return are carried out here, told by a line
//! a chat service hands over or by what it lists of a room's members. Only a room's own road tells them, or, where
//! no list of providers was chosen, one that answers for a room left with none. Only a supervisor's own account is
//! recorded as standing; one speaking as its owner is recorded while it is gone alone.

use std::time::Duration;

use bmo_chat_client::{MessageLine, ProviderRoom};
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde::Deserialize;

use crate::chat::conversation::Quitting;
use crate::listings::Asked;
use crate::receiver::wake::agents;
use crate::receiver::{Receiver, rows};
use crate::roads::Road;
use crate::{Fault, all, now_ms, one, run};

/// The supervisors recorded as gone from a room on the chat service under `service`.
pub async fn gone<C: ConnectionTrait>(db: &C, chat_id: i64, service: &str) -> Result<Vec<String>, Fault> {
  let rows = all(
    db,
    r#"SELECT "supervisor" FROM "supervisor_standings"
       WHERE "chat_id" = $1 AND "service" = $2 AND "left_at" IS NOT NULL ORDER BY "supervisor""#,
    vec![chat_id.into(), service.into()],
  )
  .await?;

  Ok(rows.iter().map(|row| row.try_get("", "supervisor")).collect::<Result<_, _>>()?)
}

/// A supervisor's account written as standing in a room at `at`, in epoch milliseconds; one recorded as gone stays
/// so.
pub async fn record_stood<C: ConnectionTrait>(
  db: &C,
  chat_id: i64,
  supervisor: &str,
  service: &str,
  at: i64,
) -> Result<(), Fault> {
  run(
    db,
    r#"INSERT INTO "supervisor_standings" ("chat_id", "supervisor", "service", "stood_at") VALUES ($1, $2, $3, $4)
       ON CONFLICT ("chat_id", "supervisor", "service") DO UPDATE SET "stood_at" = $4
       WHERE "supervisor_standings"."left_at" IS NULL AND "supervisor_standings"."stood_at" < $4"#,
    vec![chat_id.into(), supervisor.into(), service.into(), at.into()],
  )
  .await?;

  Ok(())
}

/// A supervisor's account written as gone from a room at `at`, in epoch milliseconds, `named` saying whether the
/// room named it then. Whether it was written: one gone already, or seen standing after `at`, stays as it is.
pub async fn record_left<C: ConnectionTrait>(
  db: &C,
  chat_id: i64,
  supervisor: &str,
  service: &str,
  named: bool,
  at: i64,
) -> Result<bool, Fault> {
  let written = run(
    db,
    r#"INSERT INTO "supervisor_standings" ("chat_id", "supervisor", "service", "stood_at", "left_at", "named")
       VALUES ($1, $2, $3, $4, $4, $5)
       ON CONFLICT ("chat_id", "supervisor", "service") DO UPDATE SET "left_at" = $4, "named" = $5
       WHERE "supervisor_standings"."left_at" IS NULL AND "supervisor_standings"."stood_at" <= $4"#,
    vec![chat_id.into(), supervisor.into(), service.into(), at.into(), named.into()],
  )
  .await?;

  Ok(written > 0)
}

/// A supervisor's account gone from a room as seen at `at`: the room names it no more, its window there closes,
/// its round there stops and the room's relations are written again.
pub async fn left(
  receiver: &Receiver,
  chat_id: i64,
  supervisor: &str,
  service: &str,
  at: i64,
) -> Result<(), String> {
  let said = |why: Fault| why.detail;
  let change = receiver.db().begin().await.map_err(|why| why.to_string())?;
  let named = run(
    &change,
    r#"DELETE FROM "room_supervisors" WHERE "chat_id" = $1 AND "supervisor" = $2"#,
    vec![chat_id.into(), supervisor.into()],
  )
  .await
  .map_err(said)?
    > 0;

  if !record_left(&change, chat_id, supervisor, service, named, at).await.map_err(said)? {
    return change.rollback().await.map_err(|why| why.to_string());
  }

  change.commit().await.map_err(|why| why.to_string())?;
  println!("bmo-receiver: chat {chat_id}: {supervisor}'s account is gone from the room on {service}");
  agents::set_window(receiver.db(), chat_id, supervisor, 0)
    .await
    .map_err(|why| why.to_string())?;

  if let Some(runner) = receiver.runner() {
    runner.quit_room(supervisor, chat_id, Quitting::Left).await;
  }

  crate::group_talk::gone(receiver, chat_id, supervisor).await;

  crate::relations::room_changed(receiver, chat_id).await;

  Ok(())
}

/// A supervisor standing in a room as seen at `at`, by its own account where `own`: one recorded as gone before
/// then is back, named again where the room named it as it left. What the room turned off of it stays off.
pub async fn joined(
  receiver: &Receiver,
  chat_id: i64,
  supervisor: &str,
  service: &str,
  at: i64,
  own: bool,
) -> Result<(), String> {
  let said = |why: Fault| why.detail;
  let change = receiver.db().begin().await.map_err(|why| why.to_string())?;
  let back = one(
    &change,
    r#"UPDATE "supervisor_standings" SET "left_at" = NULL, "stood_at" = $4
       WHERE "chat_id" = $1 AND "supervisor" = $2 AND "service" = $3 AND "left_at" <= $4 RETURNING "named""#,
    vec![chat_id.into(), supervisor.into(), service.into(), at.into()],
  )
  .await
  .map_err(said)?;
  let Some(back) = back else {
    if own {
      record_stood(&change, chat_id, supervisor, service, at).await.map_err(said)?;
    }

    return change.commit().await.map_err(|why| why.to_string());
  };

  if back.try_get::<bool>("", "named").map_err(|why| why.to_string())? {
    rows::add_supervisor(&change, chat_id, supervisor).await.map_err(said)?;
  }

  if !own {
    run(
      &change,
      r#"DELETE FROM "supervisor_standings" WHERE "chat_id" = $1 AND "supervisor" = $2 AND "service" = $3"#,
      vec![chat_id.into(), supervisor.into(), service.into()],
    )
    .await
    .map_err(said)?;
  }

  change.commit().await.map_err(|why| why.to_string())?;
  reopen(receiver, chat_id, supervisor, service);
  println!("bmo-receiver: chat {chat_id}: {supervisor}'s account is back in the room on {service}");
  crate::relations::room_changed(receiver, chat_id).await;

  Ok(())
}

// A voice closed to a supervisor in a room for a refused account, open again.
fn reopen(receiver: &Receiver, chat_id: i64, supervisor: &str, service: &str) {
  receiver
    .refused_voices()
    .forget(|(name, room, key)| name == supervisor && *room == chat_id && key == service);
}

/// The service under `service` refused a supervisor's account in a room: its voice is closed there for a while, and
/// the room's members are asked again, beside the send, to tell whether the account left. One speaking as its owner
/// is gone where that list lacks its owner.
pub async fn refused(receiver: &Receiver, chat_id: i64, service: &str, supervisor: &str) {
  match judged(receiver, chat_id, service).await {
    Ok(true) => {}
    Ok(false) => return,
    Err(why) => {
      println!("chat {chat_id}: the refusal of {supervisor}'s account was not judged: {why}");

      return;
    }
  }

  receiver.refused_voices().keep((supervisor.to_owned(), chat_id, service.to_owned()), ());

  let (receiver, service, supervisor) = (receiver.clone(), service.to_owned(), supervisor.to_owned());

  tokio::spawn(async move {
    if let Err(why) = looked_again(&receiver, chat_id, &service, &supervisor).await {
      println!("chat {chat_id}: whether {supervisor}'s account left was not judged: {why}");
    }
  });
}

// An account of its own is judged by the listing itself; an owner's number is taken as gone here alone.
async fn looked_again(
  receiver: &Receiver,
  chat_id: i64,
  service: &str,
  supervisor: &str,
) -> Result<(), String> {
  let asked_at = now_ms();

  if agents::members_again(receiver, service, chat_id).await != Some(true) {
    return Ok(());
  }

  let kept = receiver.listings().standing("members", service, &format!("room {chat_id}")).await;
  let Some(members) = kept else { return Ok(()) };
  let members = agents::numbers_of(&members);
  let standing = standing_on(receiver, chat_id, service).await?;
  let lacks_owner = standing.iter().any(|standing| {
    standing.supervisor == supervisor
      && !standing.own
      && !standing.numbers.iter().any(|number| members.contains(number))
  });

  if lacks_owner {
    left(receiver, chat_id, supervisor, service, asked_at).await?;
  }

  Ok(())
}

// A supervisor and the numbers it stands in a room by on one chat service.
struct Standing {
  supervisor: String,
  numbers: Vec<i64>,
  // Whether the numbers are its registered accounts, not its owner's.
  own: bool,
}

// Who may stand in the room on the service under `service`: each supervisor by its registered accounts there, and
// one holding none, which the room names while its avatar switch is on, by its owner's numbers.
async fn standing_on(receiver: &Receiver, chat_id: i64, service: &str) -> Result<Vec<Standing>, String> {
  let listed = agents::listed_designated(receiver).await.map_err(|why| why.to_string())?;
  let by_name = receiver.roads().avatar_on(chat_id).await;
  let named: Vec<String> = all(
    receiver.db(),
    r#"SELECT "supervisor" FROM "room_supervisors" WHERE "chat_id" = $1
       UNION SELECT "supervisor" FROM "supervisor_standings"
         WHERE "chat_id" = $1 AND "service" = $2 AND "left_at" IS NOT NULL AND "named""#,
    vec![chat_id.into(), service.into()],
  )
  .await
  .map_err(|why| why.detail)?
  .iter()
  .map(|row| row.try_get("", "supervisor"))
  .collect::<Result<_, _>>()
  .map_err(|why| why.to_string())?;
  let mut standing = Vec::new();

  for agent in listed.into_iter().filter(|agent| agent.may_stand_in(chat_id)) {
    let own = agent.holds_on(service);
    let numbers = if own {
      agent
        .accounts
        .iter()
        .filter(|(key, _)| key == service)
        .filter_map(|(_, number)| number.parse().ok())
        .collect()
    } else if by_name && named.contains(&agent.name) {
      match agent.owner_account {
        Some(owner) => receiver
          .units()
          .web
          .senders_of_user(&owner.to_string())
          .await
          .map_err(|why| why.to_string())?,
        None => continue,
      }
    } else {
      continue;
    };

    standing.push(Standing {
      supervisor: agent.name,
      numbers,
      own,
    });
  }

  Ok(standing)
}

// Whether what the service under `service` tells of a room is judged: it is the room's own road, or the room's
// providers were never chosen, it has no road of a chat service and `service` answers what it says of the room.
async fn judged(receiver: &Receiver, chat_id: i64, service: &str) -> Result<bool, String> {
  let roads = receiver.roads();

  Ok(match roads.own(chat_id).await? {
    Some(Road::Service(key)) => key == service,
    Some(_) | None => {
      roads.chosen(chat_id).await?.is_none() && roads.room_now(service, chat_id).await.is_some()
    }
  })
}

/// The supervisors recorded as gone from a room as it stands: on its own chat service, or on any where its
/// providers were never chosen and no service's road is left to it.
pub async fn gone_here(receiver: &Receiver, chat_id: i64) -> Result<Vec<String>, String> {
  let rows = all(
    receiver.db(),
    r#"SELECT "supervisor", "service" FROM "supervisor_standings" WHERE "chat_id" = $1 AND "left_at" IS NOT NULL"#,
    vec![chat_id.into()],
  )
  .await
  .map_err(|why| why.detail)?;

  // The room's road is read only where someone left: reading it asks a chat service.
  if rows.is_empty() {
    return Ok(Vec::new());
  }

  let roads = receiver.roads();
  let own = match roads.own(chat_id).await? {
    Some(Road::Service(key)) => Some(key),
    _ if roads.chosen(chat_id).await?.is_some() => return Ok(Vec::new()),
    _ => None,
  };
  let mut gone = Vec::new();

  for row in &rows {
    let unread = |why: sea_orm::DbErr| why.to_string();
    let service: String = row.try_get("", "service").map_err(unread)?;
    let supervisor: String = row.try_get("", "supervisor").map_err(unread)?;

    if own.as_ref().is_none_or(|key| *key == service) && !gone.contains(&supervisor) {
      gone.push(supervisor);
    }
  }

  Ok(gone)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Person {
  sender_id: i64,
}

// The people a line says came into a room or went out of it, and which of the two.
fn moved(line: &MessageLine) -> Option<(Vec<Person>, bool)> {
  let (field, came) = match line.code.as_str() {
    "people-joined" => ("people", true),
    "person-left" => ("person", false),
    _ => return None,
  };
  let told = line.fields.get(field)?.clone();
  let people = if came {
    serde_json::from_value(told).ok()?
  } else {
    vec![serde_json::from_value(told).ok()?]
  };

  Some((people, came))
}

/// A line the service under `service` handed over, carried out where it says people came into a room or went out
/// of it. Whether it said so.
pub async fn heard(
  receiver: &Receiver,
  chat_id: i64,
  service: &str,
  line: &MessageLine,
) -> Result<bool, String> {
  let Some((people, came)) = moved(line) else { return Ok(false) };

  if !judged(receiver, chat_id, service).await? {
    return Ok(false);
  }

  let at = now_ms();

  for standing in standing_on(receiver, chat_id, service).await? {
    if !people.iter().any(|person| standing.numbers.contains(&person.sender_id)) {
      continue;
    }

    if came {
      reopen(receiver, chat_id, &standing.supervisor, service);
      joined(receiver, chat_id, &standing.supervisor, service, at, standing.own).await?;
    } else {
      left(receiver, chat_id, &standing.supervisor, service, at).await?;
    }
  }

  Ok(true)
}

// Whether a supervisor's account is recorded as standing in the room on the service.
async fn stands(
  receiver: &Receiver,
  chat_id: i64,
  supervisor: &str,
  service: &str,
) -> Result<bool, String> {
  let row = one(
    receiver.db(),
    r#"SELECT 1 AS "stands" FROM "supervisor_standings"
       WHERE "chat_id" = $1 AND "supervisor" = $2 AND "service" = $3 AND "left_at" IS NULL"#,
    vec![chat_id.into(), supervisor.into(), service.into()],
  )
  .await
  .map_err(|why| why.detail)?;

  Ok(row.is_some())
}

/// What the service under `service` listed of a room's members when asked at `asked_at`: a supervisor whose
/// account is among them, or is the room's identity, stands there; one recorded as standing whose own account is
/// neither is gone. An owner's number missing says nothing, since a service may hide members.
pub async fn members_listed(
  receiver: &Receiver,
  chat_id: i64,
  service: &str,
  members: &[i64],
  asked_at: i64,
) -> Result<(), String> {
  if !judged(receiver, chat_id, service).await? {
    return Ok(());
  }

  let kept = receiver
    .roads()
    .room_of(service, chat_id)
    .await?
    .flatten()
    .and_then(|room| room.identity);
  let mut now: Option<Option<Option<ProviderRoom>>> = None;

  for standing in standing_on(receiver, chat_id, service).await? {
    let mut present = standing.numbers.iter().any(|number| members.contains(number));
    let stood = standing.own && stands(receiver, chat_id, &standing.supervisor, service).await?;
    let kept_identity = kept.is_some_and(|kept| standing.numbers.contains(&kept));

    // The room is asked afresh: what stands kept may still name an account that went out, and a service that did
    // not answer says nothing of who the identity is.
    if !present && standing.own && (stood || kept_identity) {
      if now.is_none() {
        now = Some(receiver.roads().room_now(service, chat_id).await);
      }

      let Some(Some(room)) = &now else { continue };

      present = room
        .as_ref()
        .and_then(|room| room.identity)
        .is_some_and(|identity| standing.numbers.contains(&identity));
    }

    if present {
      joined(receiver, chat_id, &standing.supervisor, service, asked_at, standing.own).await?;
    } else if stood {
      left(receiver, chat_id, &standing.supervisor, service, asked_at).await?;
    }
  }

  Ok(())
}

/// The service under `service` answered `not-found` to the listing of a room's members asked at `asked_at`: the
/// room is asked of it afresh, and where it answers, a supervisor recorded as standing whose own account is not the
/// room's identity is gone.
pub async fn members_not_found(
  receiver: &Receiver,
  chat_id: i64,
  service: &str,
  asked_at: i64,
) -> Result<(), String> {
  let Some(room) = receiver.roads().room_now(service, chat_id).await else {
    return Ok(());
  };

  if !judged(receiver, chat_id, service).await? {
    return Ok(());
  }

  let identity = room.and_then(|room| room.identity);

  for standing in standing_on(receiver, chat_id, service).await? {
    let is_identity = identity.is_some_and(|identity| standing.numbers.contains(&identity));

    if standing.own && !is_identity && stands(receiver, chat_id, &standing.supervisor, service).await? {
      left(receiver, chat_id, &standing.supervisor, service, asked_at).await?;
    }
  }

  Ok(())
}

// The chat services a room's members are asked of: its own road, and each one a supervisor is recorded on, which
// a service that no longer knows the room is too.
async fn services_of(receiver: &Receiver, chat_id: i64) -> Result<Vec<String>, String> {
  let own = receiver.roads().own(chat_id).await?;

  if let Some(Road::Service(key)) = own {
    return Ok(vec![key]);
  }

  all(
    receiver.db(),
    r#"SELECT DISTINCT "service" FROM "supervisor_standings" WHERE "chat_id" = $1"#,
    vec![chat_id.into()],
  )
  .await
  .map_err(|why| why.detail)?
  .iter()
  .map(|row| row.try_get("", "service").map_err(|why| why.to_string()))
  .collect()
}

/// The room's members looked at while a round works there, waiting on no listing; how often a service is asked is
/// the listing's own span.
pub async fn look(receiver: &Receiver, chat_id: i64) -> Result<(), String> {
  for service in services_of(receiver, chat_id).await? {
    agents::members_on(receiver, &service, chat_id, Asked::By("a working round"), Duration::ZERO).await;
  }

  Ok(())
}

// Whether a room's members were answered for, or the room stands on no chat service to ask.
async fn asked_of(receiver: &Receiver, chat_id: i64) -> Result<bool, String> {
  let services = services_of(receiver, chat_id).await?;

  if services.is_empty() {
    return Ok(receiver.roads().own(chat_id).await?.is_some());
  }

  let mut answered = true;

  for service in services {
    answered &= agents::members_again(receiver, &service, chat_id).await.unwrap_or(true);
  }

  Ok(answered)
}

/// The members of every room that names a supervisor or records one, asked as the service starts so a leaving or a
/// return made while it was down is carried out: a room not answered for is asked again every `every`, at most
/// `tries` times.
pub async fn at_start(receiver: &Receiver, every: Duration, tries: u32) {
  let listed = all(
    receiver.db(),
    r#"SELECT "chat_id" FROM "room_supervisors" UNION SELECT "chat_id" FROM "supervisor_standings""#,
    vec![],
  )
  .await
  .and_then(|rows| Ok(rows.iter().map(|row| row.try_get("", "chat_id")).collect::<Result<Vec<i64>, _>>()?));
  let mut waiting = match listed {
    Ok(rooms) => rooms,
    Err(why) => {
      println!("bmo-receiver: the rooms whose supervisors may have left were not read: {}", why.detail);

      return;
    }
  };

  for _ in 0..tries {
    let mut unanswered = Vec::new();

    for chat_id in waiting {
      match asked_of(receiver, chat_id).await {
        Ok(true) => {}
        Ok(false) => unanswered.push(chat_id),
        Err(why) => {
          println!("bmo-receiver: chat {chat_id}: its members were not asked: {why}");
          unanswered.push(chat_id);
        }
      }
    }

    if unanswered.is_empty() {
      return;
    }

    waiting = unanswered;
    tokio::time::sleep(every).await;
  }
}
