//! A line of a live talk whose sound broke or ran out (docs/messages.md, 「What a talk is looked back over by」):
//! kept in the talk's traces with how long each stage was waited for, so which one was late can be read later.

use std::time::Duration;

use receiver_policy::chat_round::CHAT_ROUND;

use crate::Fault;
use crate::chat::spoken::SPEECH;
use crate::chat::talk_review::{self, Kind, Trace};
use crate::receiver::Receiver;

/// Where a line's sound ran out, and what is known of the wait: `bytes` of it had come to the listener, which then
/// waited `wait_ms` for the next.
#[derive(Clone, Copy, Debug)]
pub struct Gap {
  pub at_ms: u64,
  pub gap_ms: u64,
  pub bytes: Option<u64>,
  pub wait_ms: Option<u64>,
}

pub struct Faulted<'a> {
  pub room: i64,
  pub talk: &'a str,
  pub message: Option<i64>,
  /// The speech the line was said by, where the caller holds it.
  pub briefing: Option<i64>,
  pub code: &'a str,
  pub gap: Option<Gap>,
}

/// The fault kept: once for each code of the line, a gap once for each place of it. A stage the engine cannot tell
/// of leaves its number out.
pub async fn keep(receiver: &Receiver, fault: Faulted<'_>) -> Result<(), Fault> {
  let mut numbers = Vec::new();
  let message = match (fault.message, fault.briefing) {
    // A speech sent before its line was named may have been named since.
    (None, Some(briefing)) => named(receiver, briefing).await,
    (message, _) => message,
  };

  if let Some(gap) = fault.gap {
    numbers.push(("atMs", signed(gap.at_ms)));
    numbers.push(("gapMs", signed(gap.gap_ms)));
    numbers.extend(gap.wait_ms.map(|wait| ("listenerWaitMs", signed(wait))));

    if let Some(bytes) = gap.bytes {
      numbers.extend(engine_waits(receiver, &fault, bytes).await);
    }
  }

  let trace = Trace {
    room: fault.room,
    talk: fault.talk,
    line: message,
    kind: Kind::VoiceFault,
    code: fault.code,
    numbers: &numbers,
  };

  talk_review::trace_once(receiver.db(), trace).await
}

async fn named(receiver: &Receiver, briefing: i64) -> Option<i64> {
  let engine = receiver.units().speech_engine().await?;

  engine.briefing(briefing).await.ok()?.message_id
}

fn signed(number: u64) -> i64 {
  i64::try_from(number).unwrap_or(i64::MAX)
}

// How long the engine and its node waited for the piece after `bytes`, as far as the engine answers in time.
async fn engine_waits(receiver: &Receiver, fault: &Faulted<'_>, bytes: u64) -> Vec<(&'static str, i64)> {
  let asking = async {
    let engine = receiver.units().speech_engine().await?;
    let briefing = match fault.briefing {
      Some(briefing) => briefing,
      None => engine.of_line(fault.room, fault.message?, SPEECH).await.ok()?.first()?.id,
    };

    engine.piece_wait(briefing, bytes).await.ok()
  };
  let within = Duration::from_millis(CHAT_ROUND.live_lane.piece_ask_ms);
  let Ok(Some(waited)) = tokio::time::timeout(within, asking).await else {
    return Vec::new();
  };
  let mut numbers = vec![("engineWaitMs", signed(waited.engine_wait_ms))];

  numbers.extend(waited.node_wait_ms.map(|wait| ("nodeWaitMs", signed(wait))));
  numbers
}
