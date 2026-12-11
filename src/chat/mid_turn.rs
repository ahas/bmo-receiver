//! Words that arrive while a round's turn is working, put into that turn at its next look rather than held for
//! the next round (the agency's `docs/agent-control.md`, 「Words that arrive while a turn is working」;
//! docs/bmo-window.md, 「The openings」, `push`): the one paragraph they go in as, the chat and system lines a round's
//! own turn carries, in the order they arrived, with no marker, count or scope line of their own.

use std::collections::HashSet;

use super::shape::{Reading, sends};
use crate::Fault;
use crate::receiver::Inbound;
use crate::receiver::Receiver;
use crate::roads::Roads;
use receiver_ports::gate::TurnEvent;

/// What a push carries into the working turn.
pub struct Push<'a> {
  pub receiver: &'a Receiver,
  /// The agent whose turn it goes into.
  pub agent: &'a str,
  pub owner: i64,
  pub chat_id: i64,
  pub round: &'a str,
  pub messages: &'a [Inbound],
  pub instructions: &'a [String],
  /// The rows the instructions came as, in the same order.
  pub instruction_ids: &'a [i64],
  pub events: &'a [TurnEvent],
  /// What the round already holds, by path.
  pub holds: &'a HashSet<String>,
  /// The message the round has read up to before the push.
  pub consumed: Option<i64>,
  pub tools_allowed: bool,
  pub reader: Option<&'a Roads>,
}

/// The paragraph a push goes in as, the instructions as the session reads them, and the paths of what the
/// window selected for it, which the round holds from the moment the push is taken.
pub struct Paragraph {
  pub text: String,
  pub instructions: String,
  pub reference: Vec<String>,
}

/// The paragraph the push's words go into the working turn as: the lines the round's own are, one to a message and one
/// to an instruction, in the order they arrived.
pub async fn paragraph(push: &Push<'_>) -> Result<Paragraph, Fault> {
  let receiver = push.receiver;
  let reading = Reading { receiver };
  let mut lines: Vec<(i64, String)> = vec![];

  for send in sends(push.messages) {
    lines.push((send.message.sent_at, reading.send_line(&send).await?));
  }

  let mut instructions = push.instructions.join("\n");

  if !push.instructions.is_empty() {
    let notices = super::instructions::notices(receiver, push.instruction_ids, push.instructions).await;

    instructions = super::instructions::shown(&notices).join("\n");
    lines.extend(notices.iter().map(|notice| (notice.at, super::instructions::line(notice))));
  }

  lines.sort_by_key(|(at, _)| *at);

  Ok(Paragraph {
    text: lines.into_iter().map(|(_, line)| line).collect::<Vec<_>>().join("\n"),
    instructions,
    reference: vec![],
  })
}
