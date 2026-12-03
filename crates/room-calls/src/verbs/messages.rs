//! A room's messages: listed, searched by words, narrowed to the pinned ones, one shown, and one removed as the
//! receiver judges a delete. Words reach a room only as a round's message, and an edit, a forward and a read mark
//! are a person's own in the console, so those steps are refused with where they are done.

use reqwest::Method;
use serde_json::Value;

use super::{Actor, Call, Receiver, Refusal, Request, Step, asked_of, key_number, readable, room_of};

const NOUN: &str = "message";
const KEY: &str = "the message's number in the room";
const RECEIVER: &str = "the receiver";
const AGAIN: &str = "call again once the receiver answers";
const FILTERS: [&str; 5] = ["before", "after", "limit", "q", "pinned"];

pub(super) async fn run(receiver: &Receiver, actor: &Actor, asked: &Request) -> Result<Value, Refusal> {
  let room = room_of(NOUN, asked)?;

  match asked.step {
    Step::List => list(receiver, actor, room, asked).await,
    Step::Show => {
      let message = key_number(NOUN, asked, KEY)?;

      readable(receiver, actor, room).await?;
      asked_of(
        receiver,
        Call::get(&["rooms", &room.to_string(), "messages", &message.to_string()]),
        RECEIVER,
        AGAIN,
      )
      .await
    }
    Step::Remove => {
      let message = key_number(NOUN, asked, KEY)?;

      readable(receiver, actor, room).await?;

      let call = Call::new(Method::DELETE, &["rooms", &room.to_string(), "messages", &message.to_string()])
        .query("account", actor.account)
        .owner_key(actor.account);

      asked_of(
        receiver,
        call,
        "the account that said it, or an account that governs the room",
        "ask one of them to delete it in the console",
      )
      .await
    }
    Step::Set => Err(set_refused(asked)),
    Step::Add => Err(Refusal::new(
      "a message is no row an agent adds or forwards: words reach a room only as a round's message, and a forward \
       files a person's words",
      "the room's supervisor, by its round's message; a person, by forwarding from the console",
      "hand the words to the room with bmo/say, or ask the person to forward it in the console",
    )),
  }
}

/// The room's messages as `GET /rooms/{roomId}/messages` pages them, narrowed by `before`, `after`, `limit` and
/// the words `q`; or its pinned ones alone, newest pin first, where `pinned` is true.
async fn list(receiver: &Receiver, actor: &Actor, room: i64, asked: &Request) -> Result<Value, Refusal> {
  if let Some(field) = asked.filter.keys().find(|field| !FILTERS.contains(&field.as_str())) {
    return Err(Refusal::new(
      format!("message list is narrowed by no {field}"),
      "the caller",
      format!("narrow it by {}", FILTERS.join(", ")),
    ));
  }

  readable(receiver, actor, room).await?;

  let id = room.to_string();

  if asked.filter.get("pinned").and_then(Value::as_bool) == Some(true) {
    return asked_of(receiver, Call::get(&["rooms", &id, "pins"]), RECEIVER, AGAIN).await;
  }

  let mut call = Call::get(&["rooms", &id, "messages"]);

  for (field, value) in asked.filter.iter().filter(|(field, _)| field.as_str() != "pinned") {
    let value = match value {
      Value::String(text) => text.clone(),
      other => other.to_string(),
    };

    call = call.query(field, value);
  }

  asked_of(receiver, call, RECEIVER, AGAIN).await
}

/// What a `set` on a message would change, refused with where it is done: its words are edited by the person who
/// said them, and its reading is the person's own.
fn set_refused(asked: &Request) -> Refusal {
  if asked.set.contains_key("read") {
    return Refusal::new(
      "a message's reading is a person's own, kept by the console for each person",
      "the person reading the room, in the console",
      "ask the person to open the room in the console, which marks what they read",
    );
  }

  Refusal::new(
    "a message's words are changed only by the person who said them, from the console, so no shell speaks as a \
     person",
    "the person who said it, signed in to the console",
    "ask the person to edit it there; an agent's own words are its round's message",
  )
}
