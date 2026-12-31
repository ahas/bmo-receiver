//! The answer a send gave its own line, told apart by its run's log from what it said to words pushed into it
//! (docs/instruction.md, 「The situation note」).

use receiver_ports::agency::RunLine;
use serde_json::Value;

use super::conversation::Reply;
use super::talk_times::run_log_whole;
use crate::receiver::Receiver;

fn field<'a>(line: &'a RunLine, name: &str) -> &'a str {
  line.get(name).and_then(Value::as_str).unwrap_or_default()
}

fn number(line: &RunLine) -> i64 {
  line.get("id").and_then(Value::as_i64).unwrap_or_default()
}

fn request(line: &RunLine) -> Option<&str> {
  line.get("metadata")?.get("request")?.get("id")?.as_str()
}

// The program's own line, not one of a branch it opened.
fn own(line: &RunLine) -> bool {
  line.get("parent").is_none_or(Value::is_null)
}

fn flat(text: &str) -> String {
  text.split_whitespace().collect()
}

/// The text of the first model request of the run that called no tool, which answers the send's own line. None
/// where the log does not hold it whole, or words pushed into the run may have been read before it was written. A
/// log naming no request tells nothing apart, so the send's last text stands where nothing was pushed.
pub fn picked(lines: &[RunLine], reply: &Reply) -> Option<String> {
  let said: Vec<(&str, &RunLine)> = lines
    .iter()
    .filter(|line| own(line) && matches!(field(line, "kind"), "text" | "tool"))
    .filter_map(|line| Some((request(line)?, line)))
    .collect();

  if said.is_empty() {
    return reply.pushed.is_empty().then(|| reply.text.clone());
  }

  let (id, _) = said
    .iter()
    .find(|(id, _)| said.iter().all(|(other, line)| other != id || field(line, "kind") == "text"))?;
  let answer: Vec<&RunLine> = said.iter().filter(|(other, _)| other == id).map(|(_, line)| *line).collect();

  if answer.iter().any(|line| field(line, "state") == "failed") {
    return None;
  }

  let (first, last) = (number(answer.first()?), number(answer.last()?));
  let text = answer.iter().map(|line| field(line, "text")).collect::<Vec<_>>().join("\n");
  let followed = lines.iter().any(|line| {
    number(line) > last && (field(line, "kind") == "end" || request(line).is_some_and(|other| other != *id))
  });
  // The program reads pushed words with a tool's result or ahead of its first output.
  let result = lines
    .iter()
    .filter(|line| own(line) && field(line, "kind") == "tool-result" && number(line) < first)
    .map(number)
    .max();
  let clean = reply.pushed.iter().all(|entered| {
    entered.after >= last || (!entered.now && result.is_some_and(|result| entered.after >= result))
  });

  (clean && (followed || flat(&text) == flat(&reply.text))).then_some(text)
}

/// [`picked`] from the log of the reply's run, none where that log cannot be read.
pub(super) async fn of(receiver: &Receiver, chat_id: i64, reply: &Reply) -> Option<String> {
  let lines = match reply.run.as_deref() {
    Some(run) => match run_log_whole(receiver, run).await {
      Ok(lines) => lines,
      Err(why) => {
        eprintln!("chat {chat_id}: the log of run {run} was not read for its answer: {why}");

        return None;
      }
    },
    None => Vec::new(),
  };

  picked(&lines, reply)
}
