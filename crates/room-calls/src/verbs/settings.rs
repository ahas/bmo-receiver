//! The receiver's own settings: the notice switches of the acting account's own private room, and the default
//! answerer, read by anyone.

use reqwest::Method;
use serde_json::{Value, json};

use super::{
  Actor, Call, Receiver, Refusal, Request, Step, asked_of, fields_taken, flag, key_text, untaken,
};

const RECEIVER: &str = "the receiver";
const AGAIN: &str = "call again once the receiver answers";

/// `notice_switch`: `list` the switches of the acting account's private room, `set <kind>` `on` true or false.
pub(super) async fn notice_switch(
  receiver: &Receiver,
  actor: &Actor,
  asked: &Request,
) -> Result<Value, Refusal> {
  const NOUN: &str = "notice_switch";

  match asked.step {
    Step::List => {
      asked_of(receiver, Call::get(&["notice-switches"]).owner_key(actor.account), RECEIVER, AGAIN).await
    }
    Step::Set => {
      let kind = key_text(NOUN, asked, "the switch's kind, restart or rest")?;

      fields_taken(NOUN, asked, &["on"])?;

      let on = flag(NOUN, "on", asked.set.get("on").unwrap_or(&Value::Null))?;

      let call = Call::new(Method::PUT, &["notice-switches", &kind])
        .body(json!({ "on": on }))
        .owner_key(actor.account);

      asked_of(receiver, call, "the account whose private room it is", "name the kind restart or rest")
        .await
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
