//! The record of a working round, kept while it works, so it outlives the process carrying it (docs/store.md,
//! `working_round:<round>`).

use sea_orm::ConnectionTrait;
use serde::{Deserialize, Serialize};

use super::*;
use crate::store::settings;

const KEPT: &str = "working_round:";

/// A working round as it is kept: where it stands, the run carrying it and everything its end settles.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Kept {
  pub round: String,
  pub lane: String,
  pub chat_id: i64,
  pub room: Room,
  /// When the round began, as its sends read it.
  pub began: i64,
  /// When its send was asked, which the send's key is made of.
  pub asked: i64,
  pub via: String,
  pub notice: bool,
  pub quiet: bool,
  /// Whether the round is a send of the session's own work, opened by `carry_quietly`.
  pub carry_quietly: bool,
  pub session: Option<String>,
  pub run: Option<String>,
  /// The number of the agency's event that named the run.
  pub mark: Option<i64>,
  pub own_rows: Vec<i64>,
  pub pushed_rows: Vec<i64>,
  pub roads: Vec<String>,
  pub own_messages: Vec<i64>,
  /// The words pushed into the round, each by its room and its number there.
  pub pushed_messages: Vec<(i64, i64)>,
  pub read_before: Option<i64>,
  pub given_back: i64,
  /// The last line a `brief` summary covered: the round's end speaks none up to it.
  pub briefed: Option<i64>,
  /// The lines a `brief` read whole, which the round's end does not read again.
  #[serde(default)]
  pub read: Vec<i64>,
}

fn key(round: &str) -> String {
  format!("{KEPT}{round}")
}

/// The record written, whatever stood under its round before.
pub async fn write(db: &impl ConnectionTrait, kept: &Kept) -> Result<(), Fault> {
  let value = serde_json::to_string(kept).map_err(|why| Fault::new(why.to_string()))?;

  settings::set(db, &key(&kept.round), &value).await
}

/// Every record standing; one that no longer reads is journalled and passed over.
pub async fn read_all(db: &impl ConnectionTrait) -> Result<Vec<Kept>, Fault> {
  let records = settings::named(db, KEPT).await?;

  Ok(
    records
      .into_iter()
      .filter_map(|(round, value)| {
        serde_json::from_str(&value)
          .inspect_err(|why| eprintln!("the record of round {round} does not read: {why}"))
          .ok()
      })
      .collect(),
  )
}

/// The round's record gone, where it kept one.
pub async fn forget(db: &impl ConnectionTrait, round: &str) -> Result<(), Fault> {
  settings::forget(db, &key(round)).await
}

impl Carried {
  // The round's record as it stands now, where it keeps one.
  fn record(&self) -> Option<Kept> {
    let kept = self.kept.clone()?;

    Some(Kept {
      quiet: self.quiet,
      own_rows: self.own.clone(),
      pushed_rows: self.settling.clone(),
      roads: self.roads.clone(),
      pushed_messages: self.shown.iter().map(|word| (word.chat_id, word.message_id)).collect(),
      ..kept
    })
  }
}

impl Conversations {
  // The round just opened in the room recorded from here on; a live talk's round never is.
  pub(super) async fn record_round(
    &self,
    chat_id: i64,
    asking: &Asking,
    carry_quietly: bool,
    read_before: Option<i64>,
  ) {
    if self.live_room().is_some() {
      return;
    }

    if let Some(conv) = self.state().active.get_mut(&chat_id)
      && let Some(working) = &conv.working
      && let Some(carried) = conv.carried.as_mut()
    {
      carried.kept = Some(Kept {
        round: working.round.clone(),
        lane: self.lane().to_owned(),
        chat_id,
        room: conv.room,
        began: working.began,
        asked: asking.began,
        via: working.via.clone(),
        notice: working.notice,
        quiet: false,
        carry_quietly,
        session: None,
        run: None,
        mark: None,
        own_rows: vec![],
        pushed_rows: vec![],
        roads: vec![],
        own_messages: asking.answers.clone(),
        pushed_messages: vec![],
        read_before,
        given_back: conv.given_back,
        briefed: None,
        read: vec![],
      });
    }

    self.keep_round(chat_id).await;
  }

  // The record of the round standing in the room written as it stands now. It is written on a task of its own, in
  // the order asked, so a caller suspended beside its round never holds the order.
  pub(super) async fn keep_round(&self, chat_id: i64) {
    let this = self.clone();
    let writing = tokio::spawn(async move {
      let _order = this.0.keeping.lock().await;
      let record = this
        .state()
        .active
        .get(&chat_id)
        .and_then(|conv| conv.carried.as_ref())
        .and_then(Carried::record);
      let Some(record) = record else { return };

      if let Err(why) = write(this.0.receiver.db(), &record).await {
        eprintln!("chat {chat_id}: round {} was not recorded: {}", record.round, why.detail);
      }
    });

    if let Err(why) = writing.await {
      eprintln!("chat {chat_id}: the round's record was not written: {why}");
    }
  }

  // The record of a round that is over let go, after whatever write of it was asked before. A round still standing
  // under the name keeps it: a send made inside a round carries that round's name.
  pub(super) async fn forget_round(&self, round: &str) {
    let _order = self.0.keeping.lock().await;
    let stands = self.state().active.values().any(|conv| {
      conv
        .carried
        .as_ref()
        .and_then(|carried| carried.kept.as_ref())
        .is_some_and(|kept| kept.round == round)
    });

    if stands {
      return;
    }

    if let Err(why) = forget(self.0.receiver.db(), round).await {
      eprintln!("the record of round {round} was not forgotten: {}", why.detail);
    }
  }
}
