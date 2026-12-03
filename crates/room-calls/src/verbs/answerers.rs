//! A room's answerers: every supervisor standing in the room listed with whether it answers there, and one turned
//! on or off in it, the administrator's alone as the console leaves it.

use reqwest::Method;
use serde_json::{Value, json};

use super::{
  Actor, Call, Receiver, Refusal, Request, Step, administrator_only, asked_of, fields_taken, flag,
  key_text, readable, room_of, untaken,
};

const NOUN: &str = "room_answerer";

pub(super) async fn run(receiver: &Receiver, actor: &Actor, asked: &Request) -> Result<Value, Refusal> {
  let room = room_of(NOUN, asked)?;

  match asked.step {
    Step::List => {
      readable(receiver, actor, room).await?;

      asked_of(
        receiver,
        Call::get(&["rooms", &room.to_string(), "answerers"]),
        "the receiver",
        "call again once the receiver answers",
      )
      .await
    }
    Step::Set => {
      let supervisor = key_text(NOUN, asked, "the supervisor's name")?;

      fields_taken(NOUN, asked, &["on"])?;

      let on = flag(NOUN, "on", asked.set.get("on").unwrap_or(&Value::Null))?;

      administrator_only(
        actor,
        "turning a supervisor on or off in a room",
        "ask the administrator to switch it in the console's room answerers screen",
      )?;
      readable(receiver, actor, room).await?;

      let call =
        Call::new(Method::PUT, &["rooms", &room.to_string(), "supervisors", &supervisor, "answering"])
          .query("account", actor.account)
          .body(json!({ "on": on }));

      asked_of(
        receiver,
        call,
        "the platform administrator",
        "correct the supervisor's name, or ask him in the console",
      )
      .await
    }
    step => Err(untaken(
      NOUN,
      step,
      "list and set",
      "name a supervisor to answer the room with bmo/room_supervisor_add, or take one off with \
       bmo/room_supervisor_remove",
    )),
  }
}
