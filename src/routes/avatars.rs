//! A profile picture set from the console (docs/pictures.md, 「Profile pictures」) by one who governs its subject:
//! put on a room, a person, or an agent, the agent's kept under its name and worn under every number it stands
//! under in the rooms, kept beside the picture a chat service hands over, the newer of the two standing; let go,
//! the chat service's stands again.

use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use receiver_codes::AvatarRefusal;
use serde_json::{Value, json};

use super::writable::Writer;
use super::{Answered, Owners, Refusal, Served, answered, code, refused, store, unit};
use crate::receiver::wake::agents;
use crate::receiver::{NotReceived, Receiver, agent_pictures, avatars};
use crate::store::Fault;
use crate::{now_ms, one, run};

// The one `picture` of the form, as its bytes, read whole since it is drawn anew; a picture of any size is taken.
async fn picture(mut form: Multipart) -> Result<Vec<u8>, Refusal> {
  while let Ok(Some(field)) = form.next_field().await {
    if field.name() == Some("picture") {
      return Ok(field.bytes().await.map_err(|_| code(&AvatarRefusal::NotAPicture))?.to_vec());
    }
  }

  Err(code(&AvatarRefusal::NoPictureGiven))
}

// The picture laid on white and drawn as a JPEG.
async fn drawn(bytes: Vec<u8>) -> Result<Vec<u8>, Refusal> {
  avatars::drawn(bytes).await.ok_or_else(|| code(&AvatarRefusal::NotAPicture))
}

// The room or person a subject names by its number; an agent is kept under its name instead.
fn subjects(kind: &str, subject: &str) -> Result<(&'static str, Vec<i64>), Refusal> {
  let unknown = || {
    code(&AvatarRefusal::UnknownKind {
      kind: kind.to_owned(),
    })
  };
  let number = || subject.trim().parse::<i64>().map_err(|_| unknown());

  match kind {
    "room" => Ok(("room", vec![number()?])),
    "person" => Ok(("person", vec![number()?])),
    _ => Err(unknown()),
  }
}

// The agent a subject names, by its registration name, refused as an unknown kind where it names none.
fn agent_named(subject: &str) -> Result<&str, Refusal> {
  let agent = subject.trim();

  if agent.is_empty() {
    return Err(code(&AvatarRefusal::UnknownKind {
      kind: "agent".to_owned(),
    }));
  }

  Ok(agent)
}

/// What a picture is set on, as the caller's standing over it is judged.
#[derive(Clone, Copy)]
enum Subject<'a> {
  Room(i64),
  Person(i64),
  Agent(&'a str),
}

// Whether the write's caller may set or let go the subject's picture (docs/pictures.md, 「Profile pictures」): the
// account the write names, as `account` or the relay's `Owner-Key`, where it governs the subject: a room's where it
// governs the room, an agent's where it governs the account or heads the unit the agent is filed under, a person's
// where it governs the account the person's sender is linked to, and what neither an account nor a unit owns where
// the web unit answers it as the administrator. A write naming no account is the deployment's own platform grant.
async fn allowed(
  receiver: &Receiver,
  writer: &Writer,
  kind: &str,
  subject: Subject<'_>,
) -> Result<(), Refusal> {
  let Some(account) = writer.account() else {
    return Ok(());
  };
  let by = account.to_string();
  let governs = match subject {
    Subject::Room(room) => super::governs_room(receiver, &by, room).await?,
    Subject::Person(person) => {
      let linked = receiver.units().web.user_of_sender(person).await.map_err(unit)?;

      super::governs_owned(receiver, &by, &Owners::accounts(linked)).await?
    }
    Subject::Agent(agent) => {
      let found = agents::registered(receiver, agent).await.map_err(reached)?;
      let owners = Owners {
        accounts: found
          .iter()
          .filter_map(|one| one.owner_account)
          .map(|account| account.to_string())
          .collect(),
        units: found.iter().filter_map(|one| one.owner_unit).collect(),
      };

      super::governs_owned(receiver, &by, &owners).await?
    }
  };

  if governs {
    return Ok(());
  }

  Err(code(&AvatarRefusal::PictureForbidden {
    kind: kind.to_owned(),
  }))
}

// An agency that did not answer which agent the name is.
fn reached(why: NotReceived) -> Refusal {
  refused(StatusCode::BAD_GATEWAY, "upstream-failed", &why.to_string())
}

// The picture's rooms or people each judged: a room's picture is a write in the room, refused in another account's
// private room first as every write is, then the caller's standing over each.
async fn judged(
  receiver: &Receiver,
  writer: &Writer,
  kept_as: &str,
  numbers: &[i64],
) -> Result<(), Refusal> {
  for number in numbers {
    let subject = if kept_as == "room" {
      writer.room(receiver, *number).await?;
      Subject::Room(*number)
    } else {
      Subject::Person(*number)
    };

    allowed(receiver, writer, kept_as, subject).await?;
  }

  Ok(())
}

// The picture set on one room or person, filed under the data root's avatars/set folder: when it was set.
async fn keep(receiver: &Receiver, kind: &str, subject: i64, jpeg: &[u8]) -> Result<i64, Fault> {
  let folder = receiver.data_root().avatars().join("set").join(kind);
  let path = folder.join(format!("{subject}.jpg"));
  let set = now_ms();

  tokio::fs::create_dir_all(&folder).await.map_err(|why| Fault::new(why.to_string()))?;
  tokio::fs::write(&path, jpeg).await.map_err(|why| Fault::new(why.to_string()))?;
  run(
    receiver.db(),
    r#"INSERT INTO "avatar_sets" ("kind", "subject_id", "path", "set_at") VALUES ($1, $2, $3, $4)
       ON CONFLICT ("kind", "subject_id") DO UPDATE SET "path" = excluded."path", "set_at" = excluded."set_at""#,
    vec![kind.into(), subject.into(), path.to_string_lossy().into_owned().into(), set.into()],
  )
  .await?;

  Ok(set)
}

/// A picture set on a room, a person or an agent.
pub async fn set(
  State(served): State<Served>,
  Path((kind, subject)): Path<(String, String)>,
  mut writer: Writer,
) -> Answered {
  let receiver: Receiver = (*served.receiver).clone();

  if kind == "agent" {
    let agent = agent_named(&subject)?;

    allowed(&receiver, &writer, &kind, Subject::Agent(agent)).await?;

    let jpeg = drawn(picture(writer.form().await?).await?).await?;
    let (set, numbers) = agent_pictures::set(&receiver, agent, &jpeg).await.map_err(store)?;
    let items: Vec<Value> = numbers
      .iter()
      .map(|number| json!({ "kind": "person", "id": number, "takenAt": set }))
      .collect();

    receiver.news().publish(&crate::events::avatars());
    return answered(json!({ "items": items }));
  }

  let (kept_as, numbers) = subjects(&kind, &subject)?;

  judged(&receiver, &writer, kept_as, &numbers).await?;
  let jpeg = drawn(picture(writer.form().await?).await?).await?;
  let mut items: Vec<Value> = vec![];

  for number in numbers {
    let set = keep(&receiver, kept_as, number, &jpeg).await.map_err(store)?;

    items.push(json!({ "kind": kept_as, "id": number, "takenAt": set }));
  }

  receiver.news().publish(&crate::events::avatars());
  answered(json!({ "items": items }))
}

/// The picture set on a room, a person or an agent let go, so the one its chat service handed over stands.
pub async fn unset(
  State(served): State<Served>,
  Path((kind, subject)): Path<(String, String)>,
  writer: Writer,
) -> Answered {
  let receiver: Receiver = (*served.receiver).clone();

  if kind == "agent" {
    let agent = agent_named(&subject)?;

    allowed(&receiver, &writer, &kind, Subject::Agent(agent)).await?;

    let gone = agent_pictures::unset(&receiver, agent).await.map_err(store)?;
    let items: Vec<Value> = gone.iter().map(|number| json!({ "kind": "person", "id": number })).collect();

    receiver.news().publish(&crate::events::avatars());
    return answered(json!({ "items": items }));
  }

  let (kept_as, numbers) = subjects(&kind, &subject)?;

  judged(&receiver, &writer, kept_as, &numbers).await?;
  let mut items: Vec<Value> = vec![];

  for number in numbers {
    let gone = one(
      receiver.db(),
      r#"DELETE FROM "avatar_sets" WHERE "kind" = $1 AND "subject_id" = $2 RETURNING "path""#,
      vec![kept_as.into(), number.into()],
    )
    .await
    .map_err(store)?;

    if let Some(path) = gone.and_then(|row| row.try_get::<String>("", "path").ok()) {
      // A file an agent's picture holds stays for the agent and the other numbers wearing it.
      if !agent_pictures::held_by_agent(receiver.db(), &path).await.map_err(store)? {
        let _ = tokio::fs::remove_file(&path).await;
      }

      items.push(json!({ "kind": kept_as, "id": number }));
    }
  }

  receiver.news().publish(&crate::events::avatars());
  answered(json!({ "items": items }))
}
