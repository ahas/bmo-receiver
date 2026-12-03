//! The receiver's own settings: the owner's private chat's notice switches, the platform administrator's alone in
//! the console, and the default answerer, read by anyone and set by the administrator.

use reqwest::Method;
use serde_json::{Value, json};

use super::{
  Actor, Call, Receiver, Refusal, Request, Step, administrator_only, asked_of, fields_taken, flag,
  key_text, untaken,
};

const RECEIVER: &str = "the receiver";
const AGAIN: &str = "call again once the receiver answers";
const SWITCHES: &str = "the owner's private chat's notice switches";
const IN_CONSOLE: &str = "ask the administrator to switch them in the console's notice settings";

/// `notice_switch`: `list` the switches, `set <kind>` `on` true or false.
pub(super) async fn notice_switch(
  receiver: &Receiver,
  actor: &Actor,
  asked: &Request,
) -> Result<Value, Refusal> {
  const NOUN: &str = "notice_switch";

  match asked.step {
    Step::List => {
      administrator_only(actor, SWITCHES, IN_CONSOLE)?;

      asked_of(receiver, Call::get(&["notice-switches"]), RECEIVER, AGAIN).await
    }
    Step::Set => {
      let kind = key_text(NOUN, asked, "the switch's kind, restart or rest")?;

      fields_taken(NOUN, asked, &["on"])?;

      let on = flag(NOUN, "on", asked.set.get("on").unwrap_or(&Value::Null))?;

      administrator_only(actor, SWITCHES, IN_CONSOLE)?;

      let call = Call::new(Method::PUT, &["notice-switches", &kind]).body(json!({ "on": on }));

      asked_of(receiver, call, "the platform administrator", "name the kind restart or rest").await
    }
    step => Err(untaken(
      NOUN,
      step,
      "list and set",
      "set a switch on or off; the two kinds always stand",
    )),
  }
}

/// `default_answerer`: `show` the platform's own BMO, the agent the receiver's configuration names.
pub(super) async fn default_answerer(
  receiver: &Receiver,
  _actor: &Actor,
  asked: &Request,
) -> Result<Value, Refusal> {
  const NOUN: &str = "default_answerer";

  match asked.step {
    Step::Show | Step::List => asked_of(receiver, Call::get(&["default-answerer"]), RECEIVER, AGAIN).await,
    step => Err(untaken(
      NOUN,
      step,
      "show",
      "the platform's own BMO is the receiver's configured agent, which no call changes",
    )),
  }
}
