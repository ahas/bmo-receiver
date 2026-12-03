//! A room: the rooms the actor reads listed, one shown with its archive and, for the administrator, its chat
//! services; its title, its lock and its place in the pinned order set; and its removal, previewed first.

use reqwest::Method;
use serde_json::{Value, json};

use super::{
  Actor, Call, Receiver, Refusal, Request, Step, administrator_only, answers, asked_of, fields_taken, flag,
  key_number, own_rooms, platform_shaped, readable, untaken,
};

const NOUN: &str = "room";
const KEY: &str = "the room's number";
const RECEIVER: &str = "the receiver";
const AGAIN: &str = "call again once the receiver answers";
const GOVERNS: &str = "the room's leader, a head of a unit that leads it, or the administrator in a room no account \
                       or unit leads";

pub(super) async fn run(receiver: &Receiver, actor: &Actor, asked: &Request) -> Result<Value, Refusal> {
  match asked.step {
    Step::List => list(receiver, actor).await,
    Step::Show => show(receiver, actor, key_number(NOUN, asked, KEY)?).await,
    Step::Set => set(receiver, actor, asked).await,
    Step::Remove => remove(receiver, actor, asked).await,
    Step::Add => Err(untaken(
      NOUN,
      asked.step,
      "list, show, set and remove",
      "open an agent room with bmo/room_open, or add a chat-service room with bmo/room_add on the owner's word",
    )),
  }
}

/// Every room the actor reads, as `GET /rooms` answers each, the pinned ones first.
async fn list(receiver: &Receiver, actor: &Actor) -> Result<Value, Refusal> {
  let page = asked_of(receiver, Call::get(&["rooms"]), RECEIVER, AGAIN).await?;
  let own = own_rooms(receiver, actor).await?;
  let mut items = vec![];

  for room in page["items"].as_array().cloned().unwrap_or_default() {
    let id = room["id"].as_i64().unwrap_or_default();

    if own.contains(&id) || (actor.administrator && platform_shaped(receiver, &room).await?) {
      items.push(room);
    }
  }

  Ok(json!({ "items": items, "more": false }))
}

/// One room the actor reads: the room, its archive, and its chat services where the actor is the administrator,
/// who alone reads them in the console.
async fn show(receiver: &Receiver, actor: &Actor, room: i64) -> Result<Value, Refusal> {
  readable(receiver, actor, room).await?;

  let id = room.to_string();
  let held = asked_of(receiver, Call::get(&["rooms", &id]), RECEIVER, AGAIN).await?;
  let archive = asked_of(receiver, Call::get(&["rooms", &id, "archive"]), RECEIVER, AGAIN).await?;
  let providers = if actor.administrator {
    asked_of(receiver, Call::get(&["rooms", &id, "providers"]), RECEIVER, AGAIN).await?
  } else {
    Value::Null
  };

  Ok(json!({ "room": held, "archive": archive, "providers": providers }))
}

/// The fields named changed, in the order title, archived, pinned, each a call of its own.
async fn set(receiver: &Receiver, actor: &Actor, asked: &Request) -> Result<Value, Refusal> {
  let room = key_number(NOUN, asked, KEY)?;

  fields_taken(NOUN, asked, &["title", "archived", "pinned"])?;
  if !asked.add.is_empty() || !asked.remove.is_empty() {
    return Err(Refusal::new(
      "a room holds no list field an agent changes",
      "the caller",
      "name its supervisors with bmo/room_supervisor_add and bmo/room_supervisor_remove, its members with \
       bmo/room_member",
    ));
  }

  readable(receiver, actor, room).await?;

  let id = room.to_string();
  let mut changed = vec![];

  if let Some(title) = asked.set.get("title") {
    let Some(title) = title.as_str() else {
      return Err(Refusal::new("room set title is no text", "the caller", "call again with title as text"));
    };
    let call = Call::new(Method::PUT, &["rooms", &id, "title"])
      .query("account", actor.account)
      .body(json!({ "title": title }));

    changed.push((
      "title".to_owned(),
      asked_of(
        receiver,
        call,
        "a member of the room, for a room on the record alone; a chat service names its own rooms",
        "rename a chat service's room on that service",
      )
      .await?,
    ));
  }

  if let Some(archived) = asked.set.get("archived") {
    let archived = flag(NOUN, "archived", archived)?;
    let call = Call::new(Method::PUT, &["rooms", &id, "archive"])
      .query("by", actor.account)
      .body(json!({ "archived": archived }));

    changed.push((
      "archived".to_owned(),
      asked_of(receiver, call, GOVERNS, "ask one of them to lock or open the room in the console").await?,
    ));
  }

  if let Some(pinned) = asked.set.get("pinned") {
    let pinned = flag(NOUN, "pinned", pinned)?;

    administrator_only(
      actor,
      "the console's pinned order",
      "ask the administrator to pin the room in the console",
    )?;

    let call = if pinned {
      Call::new(Method::POST, &["pinned-rooms"]).body(json!({ "room": room, "account": actor.account }))
    } else {
      Call::new(Method::DELETE, &["pinned-rooms", &id]).query("account", actor.account)
    };

    changed.push((
      "pinned".to_owned(),
      asked_of(receiver, call, "the platform administrator", "ask him in the console").await?,
    ));
  }

  Ok(answers(changed))
}

/// The room's removal: previewed unless `dryRun` is false, the administrator's alone in a room he governs.
async fn remove(receiver: &Receiver, actor: &Actor, asked: &Request) -> Result<Value, Refusal> {
  let room = key_number(NOUN, asked, KEY)?;

  administrator_only(
    actor,
    "a room's removal",
    "ask the administrator to remove it from the console's room screen",
  )?;
  readable(receiver, actor, room).await?;

  let dry_run = asked.dry_run != Some(false);
  let call = Call::new(Method::DELETE, &["rooms", &room.to_string()])
    .query("by", actor.account)
    .query("account", actor.account)
    .query("dryRun", dry_run);

  asked_of(
    receiver,
    call,
    "the platform administrator, in a room he governs",
    "read the preview's warnings, and ask him in the console where the receiver refuses",
  )
  .await
}
