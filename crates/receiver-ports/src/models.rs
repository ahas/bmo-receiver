//! The model gateway, asked for one judgement through a feature's agent.

use std::time::Duration;

use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::http::{Answer, Caller, Patience, Peer, PortFailure};

/// What the judge answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
  Stop,
  GoOn,
}

/// One word a line was written down with wrongly, and what was said there.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Edit {
  /// The number the line stands under in what was shown.
  pub line: usize,
  pub heard: String,
  pub meant: String,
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

  /// The words `feature`'s agent finds written wrongly in the numbered lines of `said`, asked by `instruction`.
  fn mend<'a>(
    &'a self,
    feature: &'a str,
    instruction: &'a str,
    said: &'a str,
  ) -> BoxFuture<'a, Answer<Vec<Edit>>>;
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

#[derive(Deserialize)]
struct Mended {
  edits: Vec<Edit>,
}

impl HttpModels {
  // A completion's content, read as the JSON the schema asked for.
  async fn completed<T: DeserializeOwned>(&self, asked: &Value) -> Answer<T> {
    let segments = ["v1", "chat", "completions"];
    let completion: Completion = self.caller.post(&segments, asked).await?;
    let content = completion.choices.into_iter().next().and_then(|choice| choice.message.content);
    let content = content.unwrap_or_default();

    match serde_json::from_str(unfenced(&content)) {
      Ok(answer) => Ok(answer),
      Err(why) => Err(PortFailure::Undecodable {
        url: self.caller.url(&segments)?.to_string(),
        why: why.to_string(),
      }),
    }
  }
}

impl Models for HttpModels {
  fn verdict<'a>(
    &'a self,
    feature: &'a str,
    instruction: &'a str,
    said: &'a str,
  ) -> BoxFuture<'a, Answer<Verdict>> {
    Box::pin(async move {
      let asked = asked(feature, instruction, said);

      self.completed::<Judged>(&asked).await.map(|judged| judged.verdict)
    })
  }

  fn mend<'a>(
    &'a self,
    feature: &'a str,
    instruction: &'a str,
    said: &'a str,
  ) -> BoxFuture<'a, Answer<Vec<Edit>>> {
    Box::pin(async move {
      let asked = mending(feature, instruction, said);

      self.completed::<Mended>(&asked).await.map(|mended| mended.edits)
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

fn mending(feature: &str, instruction: &str, said: &str) -> Value {
  json!({
    "model": format!("agent:{feature}"),
    "temperature": 0,
    "max_tokens": 4000,
    "chat_template_kwargs": { "enable_thinking": false },
    "response_format": {
      "type": "json_schema",
      "json_schema": {
        "name": "edits",
        "strict": true,
        "schema": {
          "type": "object",
          "properties": {
            "edits": {
              "type": "array",
              "items": {
                "type": "object",
                "properties": {
                  "line": { "type": "integer" },
                  "heard": { "type": "string" },
                  "meant": { "type": "string" },
                },
                "required": ["line", "heard", "meant"],
                "additionalProperties": false,
              },
            },
          },
          "required": ["edits"],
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
