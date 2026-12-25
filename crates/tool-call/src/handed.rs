//! The request a placed executable is handed, its session record completed as the receiver's tools read it, and
//! the answering of the calls it holds (docs/chat-mcp.md, 「How a call runs」).

use std::future::Future;
use std::process::ExitCode;

use bmo_app_call::{Answer, Asked};
use serde_json::{Value, json};

use crate::manifest::Entry;
use crate::session::{DATA_ROOT_VARIABLE, Session};

/// Everything the executable is handed, its session the receiver's reading of the record.
pub type Handed = bmo_app_call::Handed<Session>;

// The call's data root, this process's own environment, as the launcher hands it.
fn data_root() -> Option<String> {
  std::env::var(DATA_ROOT_VARIABLE).ok()
}

fn completed(mut handed: Handed, data_root: Option<String>) -> Handed {
  handed.session = handed.session.completed(data_root);
  handed
}

/// The request read off `input`, or why it does not read: an object that is no request, or one in a protocol
/// version the receiver's tools do not speak.
pub fn read_handed(input: impl std::io::Read) -> Result<Handed, String> {
  read_handed_with(input, data_root())
}

/// The request read off `input` with the call's data root handed in rather than read from this process's own
/// environment, so a test says what the call was handed instead of inheriting what its runner had.
pub fn read_handed_with(input: impl std::io::Read, data_root: Option<String>) -> Result<Handed, String> {
  bmo_app_call::read_handed(input)
    .map(|handed| completed(handed, data_root))
    .map_err(|why| why.to_string())
}

/// One request answered: a call of one of `entries` by its full name, handed to `call` under its name alone,
/// resource requests answered as a tool that serves none, and any other kind refused.
pub async fn answer_calls<F, Answered>(handed: Handed, entries: &[Entry], call: F) -> Result<Value, String>
where
  F: FnOnce(Session, String, Value) -> Answered,
  Answered: Future<Output = Answer>,
{
  let answered = match handed.asked {
    Asked::Call {
      entry: asked,
      arguments,
      ..
    } => match entries.iter().find(|entry| entry.full_name() == asked) {
      Some(entry) => call(handed.session, entry.name.to_owned(), arguments).await,
      None => Answer::failure(format!("this executable holds no entry {asked}")),
    },
    Asked::ResourcesList => return Ok(json!({ "resources": [] })),
    Asked::ResourcesRead { .. } => return Ok(json!({ "error": "this executable serves no resources" })),
    Asked::Other => return Err("this executable answers calls alone".to_owned()),
  };

  serde_json::to_value(answered).map_err(|why| format!("the answer could not be written: {why}"))
}

/// A placed executable's whole `main`: its request read off standard input, answered by `answer`, and the answer
/// written on standard output. A request that does not read, or one `answer` refuses, is said on standard error
/// and ends the executable unclean, which the host takes as a failed call.
pub async fn answer_standard_io<F, Answered>(answer: F) -> ExitCode
where
  F: FnOnce(Handed) -> Answered,
  Answered: Future<Output = Result<Value, String>>,
{
  bmo_app_call::answer_standard_io(|handed| answer(completed(handed, data_root()))).await
}
