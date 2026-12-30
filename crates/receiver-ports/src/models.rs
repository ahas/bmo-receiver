//! The model gateway, asked for one judgement through a feature's agent.

use std::time::Duration;

use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::http::{Answer, Caller, Patience, Peer, PortFailure};

/// What the judge answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
  Stop,
  GoOn,
}

/// The models a feature's agent answers on.
pub trait Models: Send + Sync {
  /// The verdict of `feature`'s agent on `said`, judged by `instruction`.
  fn verdict<'a>(
    &'a self,
    feature: &'a str,
    instruction: &'a str,
    said: &'a str,
  ) -> BoxFuture<'a, Answer<Verdict>>;
}

/// The model gateway over HTTP.
#[derive(Debug, Clone)]
pub struct HttpModels {
  caller: Caller,
}

impl HttpModels {
  pub fn new(peer: &Peer) -> Self {
    // The judgement is worth nothing late, so a refused call is not waited on.
    let once = Patience {
      every: Duration::ZERO,
      ..Patience::default()
    };

    Self {
      caller: Caller::new(peer).with_patience(once),
    }
  }
}

#[derive(Deserialize)]
struct Completion {
  choices: Vec<Choice>,
}

#[derive(Deserialize)]
struct Choice {
  message: Said,
}

#[derive(Deserialize)]
struct Said {
  content: Option<String>,
}

#[derive(Deserialize)]
struct Judged {
  verdict: Verdict,
}

impl Models for HttpModels {
  fn verdict<'a>(
    &'a self,
    feature: &'a str,
    instruction: &'a str,
    said: &'a str,
  ) -> BoxFuture<'a, Answer<Verdict>> {
    Box::pin(async move {
      let segments = ["v1", "chat", "completions"];
      let asked = asked(feature, instruction, said);
      let completion: Completion = self.caller.post(&segments, &asked).await?;
      let content = completion.choices.into_iter().next().and_then(|choice| choice.message.content);
      let content = content.unwrap_or_default();

      match serde_json::from_str::<Judged>(unfenced(&content)) {
        Ok(judged) => Ok(judged.verdict),
        Err(why) => Err(PortFailure::Undecodable {
          url: self.caller.url(&segments)?.to_string(),
          why: why.to_string(),
        }),
      }
    })
  }
}

fn asked(feature: &str, instruction: &str, said: &str) -> Value {
  json!({
    "model": format!("agent:{feature}"),
    "temperature": 0,
    "max_tokens": 40,
    "chat_template_kwargs": { "enable_thinking": false },
    "response_format": {
      "type": "json_schema",
      "json_schema": {
        "name": "verdict",
        "strict": true,
        "schema": {
          "type": "object",
          "properties": { "verdict": { "type": "string", "enum": ["stop", "go_on"] } },
          "required": ["verdict"],
          "additionalProperties": false,
        },
      },
    },
    "messages": [
      { "role": "system", "content": instruction },
      { "role": "user", "content": said },
    ],
  })
}

// An answer's JSON, out of a code fence where it stands in one.
fn unfenced(content: &str) -> &str {
  let content = content.trim();

  match (content.find('{'), content.rfind('}')) {
    (Some(start), Some(end)) if start < end => &content[start..=end],
    _ => content,
  }
}
