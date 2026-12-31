//! The one more send a closing session is given (docs/unified-bmo.md, 「Replacing the session」), followed across the
//! agency's restart: a send the agency stops answering is made again under its key, which attaches to the send
//! standing and asks the session nothing new, within one span counted from the first time it went unanswered.

use std::path::Path;
use std::time::Duration;

use futures_util::StreamExt;
use receiver_ports::agency::{Events, SendAsk, SendRoom};
use receiver_ports::http::PortFailure;
use serde_json::Value;
use tokio::time::{Instant, MissedTickBehavior};

use super::attach::{answered_within, unreachable};
use super::doing::Doing;
use super::handoff::{ClosingSend, busy};
use super::loops::Looping;
use super::progress::RunProgress;
use crate::receiver::Receiver;
use crate::{now_ms, rounds};

// The codes of the agency's refusals that answer 503 and stand, however often the call is made again.
const LASTING: [&str; 2] = ["backend-unreachable", "line-not-carried"];

// Whether the call was not answered and may be answered once the agency stands again.
fn lost(why: &PortFailure) -> bool {
  unreachable(why) && !why.code().is_some_and(|code| LASTING.contains(&code))
}

pub(super) struct Closing<'a> {
  receiver: &'a Receiver,
  agent: &'a str,
  session: &'a str,
  // Set as the agency first goes unanswered; nothing is bounded before that.
  deadline: Option<Instant>,
}

impl<'a> Closing<'a> {
  pub(super) fn new(receiver: &'a Receiver, agent: &'a str, session: &'a str) -> Self {
    Self {
      receiver,
      agent,
      session,
      deadline: None,
    }
  }

  /// The send of `prompt`, answering `chat_id`, waited on until it ends: whether its run ended answered. A send
  /// the session is already in is waited out on the agency's stream and the asking made again. A send cut and not
  /// ended within the span is stopped by its key.
  pub(super) async fn send(&mut self, chat_id: i64, prompt: String) -> bool {
    let (receiver, agent, session) = (self.receiver, self.agent, self.session);
    let began = now_ms();
    let key = format!("closing:{chat_id}:{began}");
    let send = SendAsk {
      session: session.to_owned(),
      prompt,
      room: Some(SendRoom { chat_id }),
      via: None,
      answers: vec![],
      began: Some(began),
      round: Some(rounds::of_round(chat_id)),
      files: vec![],
      key: Some(key.clone()),
      handoff: true,
    };
    // Whoever holds the agent's round for this handoff waits on the agency from here on.
    let _at_agency = receiver.waits_on_agency(agent);
    // And the handoff's own send does, so an asking made from inside it is told apart from one in line.
    let mut handing = Some(receiver.handoff_waits_on_agency(agent));
    // It folds every room's work into its note, so no room is told it as its own.
    let looping = super::loops::begin(receiver, &super::lane::Lane::of_key(agent), chat_id, true);

    ClosingSend {
      room: chat_id,
      began,
    }
    .keep(receiver, session)
    .await;

    let ended = self.followed(&send, &looping, &mut handing).await;

    ended.unwrap_or(false)
  }

  // The send made until it ends; none where it was not ended within the span, and is then stopped.
  async fn followed(
    &mut self,
    send: &SendAsk,
    looping: &Looping,
    handing: &mut Option<crate::receiver::AtAgency>,
  ) -> Option<bool> {
    let ended = self.attempts(send, looping, handing).await;

    if ended.is_none() {
      let key = send.key.as_deref().unwrap_or_default();
      let call = self.receiver.units().agency.interrupt_keyed(self.session, key);

      eprintln!(
        "{}: session {}'s closing send did not end within {:?} of the agency going unanswered",
        self.agent,
        self.session,
        self.receiver.closing_wait()
      );

      if let Err(why) = answered_within(self.receiver.answer_within(), "the interrupt", call).await {
        eprintln!("{}: session {}'s closing send was not stopped: {why}", self.agent, self.session);
      }
    }

    ended
  }

  async fn attempts(
    &mut self,
    send: &SendAsk,
    looping: &Looping,
    handing: &mut Option<crate::receiver::AtAgency>,
  ) -> Option<bool> {
    let (receiver, agent, session) = (self.receiver, self.agent, self.session);
    let agency = receiver.units().agency.clone();
    let mut events: Option<Events> = None;
    // The run the session stands on before the send is another's, never one of this send made again.
    let mut earlier: Option<Option<String>> = None;

    loop {
      // The stream is opened before the send is tried: a send that refuses this one ends after the refusal, and
      // its end is what the asking waits on.
      if events.is_none() {
        match self.within(agency.events(&["session.changed"])).await? {
          Ok(opened) => events = Some(opened),
          Err(why) if lost(&why) => {
            self.cut(&why).await?;
            continue;
          }
          Err(why) => eprintln!("{agent}: the agency's events were not read for the closing send: {why}"),
        }
      }

      if earlier.is_none() {
        let read = answered_within(receiver.answer_within(), "the run's output", agency.output(session));

        earlier = Some(self.within(read).await?.ok().map(|output| output.run));
      }

      let before = earlier.clone().flatten();
      let watching = watched(receiver, session, before, looping, agency.send(send));

      match self.within(watching).await? {
        Ok(sent) => return Some(sent.answered),
        Err(why) if busy(&why) => {
          eprintln!("{agent}: session {session} is in a run; the closing send waits for it to end");

          let Some(stream) = events.as_mut() else {
            eprintln!(
              "{agent}: the closing send of session {session} was not waited on: no events are read"
            );

            return Some(false);
          };

          if !self.within(waited(stream, session)).await? {
            events = None;
            self.cut(&why).await?;
          }

          earlier = None;
        }
        Err(why) if lost(&why) => {
          eprintln!("{agent}: the closing send of session {session} was cut and is made again: {why}");
          events = None;
          // A send cut is no longer one the agency asks from inside.
          handing.take();
          self.cut(&why).await?;
        }
        Err(why) => {
          eprintln!("{agent}: the closing send of session {session} failed: {why}");

          return Some(false);
        }
      }
    }
  }

  /// What the session wrote at its node's place for `path` put at `path` whole; where it cannot be had, said.
  pub(super) async fn bring_back(&mut self, path: &Path) -> bool {
    let (receiver, agent, session) = (self.receiver, self.agent, self.session);
    let said = path.display().to_string();
    let not_brought = |why: &str| {
      eprintln!("{agent}: the handoff session {session} wrote for {said} was not brought back: {why}");

      false
    };

    loop {
      let call = receiver.units().agency.fetch_file(session, &said);
      let fetching = answered_within(receiver.answer_within(), "the handoff's file", call);
      let Some(fetched) = self.within(fetching).await else {
        return not_brought("the agency did not answer within the span");
      };

      match fetched {
        Ok(Ok(text)) => {
          let beside = path.with_extension("fetching");

          return match std::fs::write(&beside, text).and_then(|()| std::fs::rename(&beside, path)) {
            Ok(()) => true,
            Err(why) => not_brought(&why.to_string()),
          };
        }
        Ok(Err(why)) => return not_brought(&why),
        Err(why) if lost(&why) => {
          if self.cut(&why).await.is_none() {
            return not_brought(&why.to_string());
          }
        }
        Err(why) => return not_brought(&why.to_string()),
      }
    }
  }

  // The call waited on for what is left of the span; none where the span has passed.
  async fn within<T>(&self, call: impl Future<Output = T>) -> Option<T> {
    match self.deadline {
      None => Some(call.await),
      Some(deadline) if Instant::now() < deadline => tokio::time::timeout_at(deadline, call).await.ok(),
      Some(_) => None,
    }
  }

  // The agency went unanswered: the span begins where it has not, and the pace between two tries is waited out;
  // none where the span has passed.
  async fn cut(&mut self, why: &PortFailure) -> Option<()> {
    if self.deadline.is_none() {
      eprintln!("{}: the agency went unanswered during a closing send: {why}", self.agent);
      self.deadline = Some(Instant::now() + self.receiver.closing_wait());
    }

    self.within(tokio::time::sleep(self.receiver.re_attach_pace())).await
  }
}

/// The session's send ended, as the agency's stream says, whether or not it was this asking's own; false
/// where the stream ended first.
async fn waited(events: &mut Events, session: &str) -> bool {
  while let Some(read) = events.next().await {
    match read {
      Ok(event)
        if event.kind == "session.changed"
          && event.data.get("session").and_then(Value::as_str) == Some(session)
          && event.data.get("end").is_some() =>
      {
        return true;
      }
      Ok(_) => {}
      Err(why) => {
        eprintln!("the agency's events failed while a handoff waited for {session}'s send: {why}");

        return false;
      }
    }
  }

  false
}

// A send waited on while the loop is told what its run does, read every look off the session's run and open block;
// a read that fails, or goes unanswered past the bound, leaves the picture until the next.
async fn watched<T>(
  receiver: &Receiver,
  session: &str,
  earlier: Option<String>,
  looping: &Looping,
  sending: impl Future<Output = T>,
) -> T {
  let agency = receiver.units().agency.clone();
  let bound = receiver.answer_within();
  let mut sending = std::pin::pin!(sending);
  let mut look = tokio::time::interval(receiver.loop_pace().look.max(Duration::from_millis(1)));
  let mut picture = RunProgress::default();
  let mut after = 0;

  look.set_missed_tick_behavior(MissedTickBehavior::Delay);

  loop {
    tokio::select! {
      answer = &mut sending => return answer,
      _ = look.tick() => {}
    }

    let Ok(output) = answered_within(bound, "the run's output", agency.output(session)).await else {
      continue;
    };

    if !output.running || earlier.as_ref() == Some(&output.run) {
      continue;
    }

    let since = (after != 0).then_some(after);
    let call = agency.run_log(&output.run, since);
    let Ok(lines) = answered_within(bound, "the run's log", call).await else { continue };

    for line in lines {
      let id = line.get("id").and_then(serde_json::Value::as_i64);

      if after != 0 && id.is_some_and(|id| id <= after) {
        continue;
      }

      if let Some(read) = picture.logged(&line) {
        picture = read;
      }

      after = id.unwrap_or(after);
    }

    let open = answered_within(bound, "the open block", agency.open_block(session))
      .await
      .ok()
      .flatten();

    picture = picture.with_open(open.as_ref().map(|block| (block.kind.as_str(), block.bytes)));
    looping.saw(Doing::of(&picture, open.as_ref().map(|block| block.kind.as_str())));
  }
}
