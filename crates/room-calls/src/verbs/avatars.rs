//! The picture the console sets on a room, a person or an agent: set from a picture file this machine keeps, or
//! let go, each judged by the receiver as it judges the console's (docs/pictures.md, 「Profile pictures」).

use reqwest::Method;
use serde_json::Value;

use super::{
  Actor, Call, Form, Receiver, Refusal, Request, Step, asked_of, fields_taken, key_text, readable, untaken,
};
use crate::reach::OUTSIDE;

const NOUN: &str = "avatar";
const KINDS: [&str; 3] = ["room", "person", "agent"];
const WHO: &str = "for a room, an account that governs it; for a person or an agent, the account it is or is owned \
                   by, or a head of that account's unit";

pub(super) async fn run(receiver: &Receiver, actor: &Actor, asked: &Request) -> Result<Value, Refusal> {
  if !matches!(asked.step, Step::Set | Step::Remove) {
    return Err(untaken(NOUN, asked.step, "set and remove", "read a picture in the console"));
  }

  let key = key_text(NOUN, asked, "the picture's <kind>/<subject>, the kind room, person or agent")?;
  let Some((kind, subject)) = key.split_once('/').filter(|(kind, _)| KINDS.contains(kind)) else {
    return Err(Refusal::new(
      format!("avatar names {key}, not <kind>/<subject> of the kind room, person or agent"),
      "the caller",
      "call again with key as room/<room>, person/<number> or agent/<name>",
    ));
  };

  if kind == "room" {
    let room = subject.parse::<i64>().map_err(|_| {
      Refusal::new(format!("{subject} is no room's number"), "the caller", "name the room by its number")
    })?;

    readable(receiver, actor, room).await?;
  }

  let mut call = Call::new(
    if asked.step == Step::Set { Method::PUT } else { Method::DELETE },
    &["avatars", kind, subject],
  )
  .query("account", actor.account)
  .owner_key(actor.account);

  if asked.step == Step::Set {
    fields_taken(NOUN, asked, &["path"])?;

    let Some(path) = asked.set.get("path").and_then(Value::as_str) else {
      return Err(Refusal::new(
        "avatar set path is no file",
        "the caller",
        "name a picture file this machine keeps",
      ));
    };
    let bytes = actor.reach().read(path).map_err(|why| {
      if why.kind() == std::io::ErrorKind::PermissionDenied {
        return Refusal::new(
          format!("path-outside: {OUTSIDE}"),
          "the caller",
          "name a picture inside your own folders, in the room you stand in or your own work folder",
        );
      }

      Refusal::new(
        format!("the picture {path} could not be read: {why}"),
        "the caller",
        "name a file that stands",
      )
    })?;
    let name = std::path::Path::new(path)
      .file_name()
      .and_then(|name| name.to_str())
      .unwrap_or("picture");

    call = call.form(Form::file("picture", name, bytes));
  }

  asked_of(receiver, call, WHO, "ask one of them in the console").await
}
