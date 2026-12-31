//! The rooms' situation notes written by the agent's session (docs/instruction.md, 「The situation note」): the ones it
//! owes, ahead of a handoff and on a keepalive touch, and the ones a live talk is told, renewed behind a working
//! round that changed something.

use std::collections::BTreeSet;
use std::sync::{MutexGuard, PoisonError};

use super::*;
use crate::chat::{generation, own_answer, situation, talk_handdown, talk_lane};

// The rooms whose note is to be renewed, and whether a renewal is on its way for them.
#[derive(Default)]
pub(super) struct Renewals {
  rooms: BTreeSet<i64>,
  scheduled: bool,
}

// What became of one room's note update.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Updated {
  // The record held nothing to ask about.
  Unasked,
  Saved,
  // A send went and no note came of it.
  Missed,
}

impl Conversations {
  /// The situation notes the agent owes written, each by one round of its one session in the room the note
  /// is of: every room it answered in since that room's note was last updated. A round whose run failed leaves its
  /// room owed and the rest go on; a stop ends them. How many rounds went in.
  pub async fn owed_notes(&self, session: Option<&str>) -> Result<usize, Failure> {
    let receiver = self.receiver();
    let agent = self.lane();
    let left: Vec<i64> = situation::owed(receiver.db(), agent).await;

    if left.is_empty() || !receiver.situation_updates() || !unified_session(&receiver, agent).await {
      return Ok(0);
    }

    let mut written = 0;

    for room in left {
      let held = Held {
        lane: agent.to_owned(),
        chat_id: room,
        session: session.map(str::to_owned),
        account: None,
        context_tokens: None,
        replaced: vec![],
        last_consumed_id: None,
      };

      // A session is named for the notes written ahead of its handover alone.
      match self.update_note(held, session.is_some(), false).await {
        Err(Failure::Stopped) => return Err(Failure::Stopped),
        Err(why) => eprintln!("chat {room}: the situation note was not updated: {why:?}"),
        Ok(updated) => written += usize::from(updated != Updated::Unasked),
      }
    }

    Ok(written)
  }

  /// A working round of the room ended: where it said a line or took rows, or a talk of the agent's stands, the
  /// room's note is renewed after the receiver's wait, off the round's own path.
  pub(super) fn renew_notes(&self, chat_id: i64, took_rows: bool) {
    let receiver = self.receiver();
    let said = self.state().active.get(&chat_id).is_some_and(|conv| conv.said);
    let talked = !receiver.talk_lanes().rooms_of(self.agent()).is_empty();

    if !receiver.situation_updates() || !(said || took_rows || talked) {
      return;
    }

    let idle = {
      let mut due = self.renewals();

      due.rooms.insert(chat_id);
      !std::mem::replace(&mut due.scheduled, true)
    };

    // A renewal already due takes this room with it.
    if idle {
      let this = self.clone();

      tokio::spawn(async move { this.write_renewals().await });
    }
  }

  fn renewals(&self) -> MutexGuard<'_, Renewals> {
    self.0.renewals.lock().unwrap_or_else(PoisonError::into_inner)
  }

  // A room that got no note is left for the next renewal, which the next working round sends.
  async fn write_renewals(&self) {
    let receiver = self.receiver();

    tokio::time::sleep(receiver.note_wait()).await;

    let told = talk_lane::told_of_work(&receiver, self.agent()).await;
    let _lock = self.0.round.take("a talk's situation note").await;
    let mut rooms = {
      let mut due = self.renewals();

      due.scheduled = false;
      std::mem::take(&mut due.rooms)
    };

    if !told {
      return;
    }

    // The one session knows of a talk's room whichever room it worked in.
    if self.0.lane.own_room().is_none() && unified_session(&receiver, self.agent()).await {
      rooms.extend(receiver.talk_lanes().rooms_of(self.agent()));
    }

    let mut rooms = rooms.into_iter();

    while let Some(room) = rooms.next() {
      match self.renew_note(room).await {
        Ok(true) => continue,
        Ok(false) => {}
        Err(Failure::Stopped) => {
          self.renewals().rooms.extend(std::iter::once(room).chain(rooms));

          return;
        }
        Err(why) => eprintln!("chat {room}: the situation note was not renewed: {why:?}"),
      }

      self.renewals().rooms.insert(room);
    }
  }

  // Whether the room is done with: false where a send went and got no note.
  async fn renew_note(&self, room: i64) -> Result<bool, Failure> {
    let receiver = self.receiver();

    // A note's round would open a session no send has opened, only to tell of nothing it did; the room stays owed.
    if generation::unopened(&receiver, self.lane(), room).await? {
      return Ok(true);
    }

    let held = self.held_session(room).await;

    Ok(self.update_note(held, false, true).await? != Updated::Missed)
  }

  // One room's note updated by one round of the session `held` names, in that room: the note as it stands and what
  // the room's record holds past it go in, the answer to the send's own line is the note, and the room is owed none
  // from then on. A room whose record holds nothing the note has not read is settled with no round, unless it is
  // asked `anyway` as the work may have moved. A round whose run failed, or that gave no note,
  // leaves the room owed. The round goes on the session as it stands: the session that answered in the room writes
  // its note, whatever is about to become of it. A talk standing in the room is told a note that changed.
  async fn update_note(&self, held: Held, handoff: bool, anyway: bool) -> Result<Updated, Failure> {
    let receiver = self.receiver();
    let db = receiver.db();
    let chat_id = held.chat_id;
    let update = match anyway {
      true => situation::renewal_of(&receiver, chat_id).await.map(Some),
      false => situation::update_of(&receiver, chat_id).await,
    }
    .map_err(|why| Failure::Failed(why.detail))?;
    let Some(update) = update else {
      situation::settle(db, self.lane(), chat_id).await;

      return Ok(Updated::Unasked);
    };

    let asking = Asking {
      chat_id,
      session: held.session.clone().unwrap_or_default(),
      prompt: update.prompt.clone(),
      via: None,
      answers: vec![],
      began: now_ms(),
      context: vec![],
      standing: true,
      once: false,
      handoff,
      going: None,
    };
    let reply = self.carry_quietly(&asking, &held).await?;

    let Some(answer) = own_answer::of(&receiver, chat_id, &reply).await else {
      eprintln!("chat {chat_id}: no situation note: the answer to its own line was not told apart");

      return Ok(Updated::Missed);
    };

    match situation::written(db, &update, &answer, &receiver.deployment().words).await {
      Ok(situation::Written::Changed(note)) => {
        let beside = receiver.talk_lanes().beside(chat_id, self.agent());

        if beside.is_some_and(|setup| setup.exchange)
          && let Err(why) = talk_handdown::renewed(&receiver, chat_id, self.agent(), &note).await
        {
          eprintln!("chat {chat_id}: the talk was not told the renewed note: {}", why.detail);
        }
      }
      Ok(situation::Written::Unchanged) => {}
      Ok(situation::Written::Refused) => {
        eprintln!("chat {chat_id}: no situation note: the answer to its own line was refused");

        return Ok(Updated::Missed);
      }
      Err(why) => {
        eprintln!("chat {chat_id}: the situation note was not kept: {}", why.detail);

        return Ok(Updated::Missed);
      }
    }

    situation::settle(db, self.lane(), chat_id).await;

    Ok(Updated::Saved)
  }
}
