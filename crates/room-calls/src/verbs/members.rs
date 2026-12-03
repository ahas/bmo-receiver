//! A room's members by account: listed, one shown with its rights over the room's people, let in and taken out as
//! the web unit's entry check allows, as the console asks it first, and a member's rights granted or taken back one
//! at a time.

use reqwest::Method;
use serde_json::{Value, json};

use super::{
  Actor, Call, Receiver, Refusal, Request, Step, answers, asked_of, key_number, members_of, readable,
  room_of,
};

const NOUN: &str = "room_member";
const KEY: &str = "the member's account key";
const RECEIVER: &str = "the receiver";
const AGAIN: &str = "call again once the receiver answers";
const RIGHTS: [&str; 2] = ["let-in", "take-out"];
const ENTRY: &str = "a member of the room for letting in, the room's opener, a head of the opener's unit or of the \
                     unit that leads the room, the administrator in a room no account or unit leads, or a member \
                     granted the right";
const GOVERNS: &str = "the room's leader, a head of a unit that leads it, or the administrator in a room no account \
                       or unit leads";

pub(super) async fn run(receiver: &Receiver, actor: &Actor, asked: &Request) -> Result<Value, Refusal> {
  let room = room_of(NOUN, asked)?;

  readable(receiver, actor, room).await?;

  match asked.step {
    Step::List => {
      asked_of(receiver, Call::get(&["rooms", &room.to_string(), "accounts"]), RECEIVER, AGAIN).await
    }
    Step::Show => show(receiver, actor, room, key_number(NOUN, asked, KEY)?).await,
    Step::Add => add(receiver, actor, room, asked).await,
    Step::Remove => remove(receiver, actor, room, key_number(NOUN, asked, KEY)?).await,
    Step::Set => set(receiver, actor, room, asked).await,
  }
}

/// One member's rights over the room's people, and whether the actor writes them.
async fn show(receiver: &Receiver, actor: &Actor, room: i64, account: i64) -> Result<Value, Refusal> {
  let call = Call::get(&["rooms", &room.to_string(), "accounts", &account.to_string(), "grants"])
    .query("by", actor.account);

  asked_of(receiver, call, RECEIVER, AGAIN).await
}

/// Whether the room is on the record alone, so the console lets people into it: the receiver answers a room no
/// chat service carries `record-only-room` when asked for its members.
async fn on_the_record_alone(receiver: &Receiver, room: i64) -> Result<bool, Refusal> {
  match receiver.ask(Call::get(&["rooms", &room.to_string(), "members"])).await {
    Ok(_) => Ok(false),
    Err(why) if why.is("record-only-room") => Ok(true),
    Err(why) if why.status.is_some_and(|status| (400..500).contains(&status)) => Ok(false),
    Err(why) => Err(why.refusal(RECEIVER, AGAIN)),
  }
}

/// Whether the web unit's entry check lets the actor do the act to the account, refused where it does not.
async fn entered(
  receiver: &Receiver,
  actor: &Actor,
  room: i64,
  account: i64,
  act: &str,
) -> Result<(), Refusal> {
  let call = Call::get(&["rooms", &room.to_string(), "accounts", &account.to_string(), "entry"])
    .query("by", actor.account)
    .query("act", act);
  let checked = asked_of(receiver, call, RECEIVER, AGAIN).await?;

  if checked["allowed"].as_bool() == Some(true) {
    return Ok(());
  }

  let entry = if act == "let-in" {
    format!("let account {account} into room {room}")
  } else {
    format!("take account {account} out of room {room}")
  };

  Err(Refusal::new(
    format!("the web unit's entry check does not let account {} {entry}", actor.account),
    ENTRY,
    "ask one of them in the console's room members screen",
  ))
}

/// The accounts the key names, one or several, each let in once the entry check lets it.
async fn add(receiver: &Receiver, actor: &Actor, room: i64, asked: &Request) -> Result<Value, Refusal> {
  if asked.set.contains_key("unit") {
    return Err(Refusal::new(
      "an organisation unit's members are let in by the console, which judges which units a person may reach",
      "a person in the console's room members screen",
      "let the unit in there, or name its people one by one as key",
    ));
  }

  let accounts: Vec<i64> = asked
    .key
    .as_ref()
    .map(members_of)
    .unwrap_or_default()
    .iter()
    .filter_map(account_of)
    .collect();

  if accounts.is_empty() {
    return Err(Refusal::new(
      "room_member add names no account",
      "the caller",
      "call again with key, an account's key or a list of them",
    ));
  }

  if !on_the_record_alone(receiver, room).await? {
    return Err(Refusal::new(
      format!("room {room} is carried by a chat service, whose own members stand in it"),
      "the chat service's own members, on that service",
      "invite the person on the chat service itself",
    ));
  }

  for account in &accounts {
    entered(receiver, actor, room, *account, "let-in").await?;
  }

  let id = room.to_string();
  let call = match accounts.as_slice() {
    [one] => Call::new(Method::PUT, &["rooms", &id, "accounts", &one.to_string()])
      .body(json!({ "by": actor.account })),
    several => Call::new(Method::POST, &["rooms", &id, "accounts"])
      .body(json!({ "accounts": several, "by": actor.account })),
  };

  asked_of(receiver, call, ENTRY, "ask one of them in the console's room members screen").await
}

/// A member taken out, or the actor's own account leaving the room.
async fn remove(receiver: &Receiver, actor: &Actor, room: i64, account: i64) -> Result<Value, Refusal> {
  if account != actor.account {
    entered(receiver, actor, room, account, "take-out").await?;
  }

  let call = Call::new(Method::DELETE, &["rooms", &room.to_string(), "accounts", &account.to_string()])
    .query("by", actor.account);

  asked_of(receiver, call, ENTRY, "ask one of them in the console's room members screen")
    .await
    .map(|_| json!({ "room": room, "account": account, "by": actor.account, "removed": true }))
}

/// A member's rights changed one at a time: `add` and `remove` name the list field `rights`, each member `let-in`
/// or `take-out`.
async fn set(receiver: &Receiver, actor: &Actor, room: i64, asked: &Request) -> Result<Value, Refusal> {
  let account = key_number(NOUN, asked, KEY)?;

  if !asked.set.is_empty() || asked.add.keys().chain(asked.remove.keys()).any(|field| field != "rights") {
    return Err(Refusal::new(
      "a room member's one changeable field is the list rights",
      "the caller",
      "call again with add or remove naming rights, let-in or take-out",
    ));
  }

  let path_room = room.to_string();
  let path_account = account.to_string();
  let path = ["rooms", path_room.as_str(), "accounts", path_account.as_str(), "grants"];
  let mut changed = vec![];

  for (granted, field) in [(true, &asked.add), (false, &asked.remove)] {
    for right in field.get("rights").map(members_of).unwrap_or_default() {
      let Some(right) = right.as_str().filter(|right| RIGHTS.contains(right)) else {
        return Err(Refusal::new(
          format!("{right} is no right a member holds"),
          "the caller",
          "name let-in or take-out",
        ));
      };
      let call = if granted {
        Call::new(Method::PUT, &path).body(json!({ "by": actor.account, "right": right }))
      } else {
        Call::new(Method::DELETE, &path).query("by", actor.account).query("right", right)
      };
      let answer =
        asked_of(receiver, call, GOVERNS, "ask one of them in the console's room members screen").await?;

      changed.push((format!("{}:{right}", if granted { "added" } else { "removed" }), answer));
    }
  }

  if changed.is_empty() {
    return Err(Refusal::new(
      "room_member set names nothing to change",
      "the caller",
      "call again with add or remove naming rights",
    ));
  }

  Ok(answers(changed))
}

fn account_of(value: &Value) -> Option<i64> {
  value.as_i64().or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
}
