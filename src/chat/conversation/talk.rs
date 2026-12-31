//! What a live talk asks of the conversations: whether the lane that answers it is thinking over its words, and
//! as it ends the words it did not read and its summary.

use std::collections::HashSet;

use super::*;
use crate::chat::{own_answer, talk_lane, talk_pause};

impl Conversations {
  // Whether this lane answers a live talk in the room: the room's own lane, or the one a talk not answered apart
  // is left to.
  pub(super) fn answers_talk(&self, chat_id: i64) -> bool {
    let receiver = &self.0.receiver;

    match self.live_room() {
      Some(room) => room == chat_id,
      None => {
        !receiver.talk_lanes().answers(chat_id, self.agent())
          && receiver.live_talks().talk_in(chat_id, self.agent()).is_some()
      }
    }
  }

  // Whether the talk this lane answers in the room waits for an answer to finished words.
  pub(super) fn thinks(&self, chat_id: i64) -> bool {
    let talk = self.0.receiver.live_talks().talk_in(chat_id, self.agent());

    talk.is_some_and(|talk| talk.floor.thinks())
  }

  // A round's thinking over. The talk's words are answered unless some still wait, or `given_back` says the round
  // failed and leaves words for another.
  pub(super) fn thought(&self, chat_id: i64, given_back: bool) {
    let instructed = self.state().active.get(&chat_id).is_some_and(|conv| !conv.instructions.is_empty());

    if !instructed
      && !self.words_wait(chat_id)
      && !given_back
      && let Some(talk) = self.0.receiver.live_talks().talk_in(chat_id, self.agent())
    {
      talk.floor.answered();
    }

    self.0.receiver.news().think_rounds(chat_id, false);
  }

  // Whether words of the room's wait for a round of this lane.
  fn words_wait(&self, chat_id: i64) -> bool {
    let state = self.state();
    let unread = state.active.get(&chat_id).is_some_and(|conv| !conv.buffer.is_empty());

    unread
      || state.queue.contains_key(&chat_id)
      || state.delivering.values().any(|delivery| delivery.chat_id == chat_id)
  }

  // How many times words have gone out aloud in the talk this lane answers in the room.
  pub(super) fn voiced_in_talk(&self, chat_id: i64) -> u64 {
    let talk = self.0.receiver.live_talks().floor_in(chat_id, self.agent());

    talk.map_or(0, |talk| talk.floor.voiced())
  }

  // What a round answering the talk leaves of its news and its telling: `text` its own where it succeeded,
  // `asked` whether it carried the pause's line, `heard` whether it took words of the room and `voiced` what
  // `voiced_in_talk` answered as it began.
  pub(super) fn told_in_talk(
    &self,
    chat_id: i64,
    text: Option<&str>,
    asked: bool,
    heard: bool,
    voiced: u64,
  ) {
    let receiver = &self.0.receiver;
    let Some(talk) = receiver.live_talks().floor_in(chat_id, self.agent()) else {
      return;
    };
    let ends_on = |word| text.is_some_and(|text| talk_pause::ends_on(text, word));
    let policy = &CHAT_ROUND.live_lane;

    if ends_on(&policy.more_word) {
      talk.floor.news_left();
    } else if asked && text.is_some() && !heard {
      talk.floor.news_told();
    }

    // A round that said nothing aloud left the talk as quiet as it found it, so it would be woken without end.
    // Words of his still waiting get a round of their own, which says what comes next.
    let spoke = talk.floor.voiced() > voiced;

    if ends_on(&policy.next_word) && spoke && !self.words_wait(chat_id) && !talk.floor.handing() {
      talk.floor.piece_due();
    }
    talk_pause::noted(receiver, &talk);
  }

  /// Every word of a room's waiting in this lane taken out of it, oldest first, each with what its road said of
  /// the room, and the room's conversation closed.
  pub async fn drain(&self, chat_id: i64) -> Vec<(Inbound, Room)> {
    // What a word no conversation holds is handed on with; a room that cannot be read is taken as sealed.
    let facts = self.0.receiver.roads().room_facts(chat_id).await.unwrap_or_else(|why| {
      eprintln!("chat {chat_id}: the room's facts were not read: {why}");

      Room {
        sealed: true,
        ..Room::default()
      }
    });
    let words = {
      let mut state = self.state();
      let mut words: Vec<(Inbound, Room)> = Vec::new();

      if let Some(back) = state.given_back.remove(&chat_id) {
        words.extend(back.words.into_iter().map(|word| (word, back.room)));
      }

      if let Some(conv) = state.active.get_mut(&chat_id) {
        let room = conv.room;
        let taken = conv.carried.as_mut().and_then(|carried| carried.taken.take());

        words.extend(
          taken
            .map(|taken| taken.messages)
            .unwrap_or_default()
            .into_iter()
            .map(|word| (word, room)),
        );
        words.extend(conv.buffer.drain(..).map(|word| (word, room)));
      }

      for delivery in state.drop_deliveries(|room| room == chat_id) {
        words.extend(delivery.words.into_iter().map(|word| (word, delivery.room)));
      }

      let gathered = state.queue.remove(&chat_id).unwrap_or_default();

      let room = state.active.get(&chat_id).map_or(facts, |conv| conv.room);

      words.extend(gathered.into_iter().map(|word| (word, room)));
      words
    };

    self.close(chat_id).await;

    let mut seen = HashSet::new();
    let mut words: Vec<(Inbound, Room)> = words
      .into_iter()
      .filter(|(word, _)| word.chat_id == chat_id && seen.insert(word.message_id))
      .collect();

    words.sort_by_key(|(word, _)| word.message_id);
    words
  }

  /// The name of the round working in the room.
  pub fn round_name(&self, room: i64) -> Option<String> {
    self
      .state()
      .active
      .get(&room)
      .and_then(|conv| conv.working.as_ref())
      .map(|working| working.round.clone())
  }

  // The words a round that ended had read, as the talk's floor in their room counts them.
  pub(super) fn read_in_talk(&self, room: i64, words: &[Inbound]) {
    if let Some(talk) = self.0.receiver.live_talks().floor_in(room, self.agent()) {
      let read: Vec<i64> = words.iter().map(|word| word.message_id).collect();

      talk.floor.read(&read);
    }
  }

  /// The lines held in the room's talk let go, where a round has read the latest words and no word or instruction
  /// of the room's waits for one.
  pub(crate) fn release_held(&self, room: i64) {
    let Some(talk) = self.0.receiver.live_talks().floor_in(room, self.agent()) else {
      return;
    };
    let (waits, round) = {
      let state = self.state();
      let conv = state.active.get(&room);
      let waits = conv.is_some_and(|conv| !conv.buffer.is_empty() || !conv.instructions.is_empty())
        || state.queue.contains_key(&room)
        || state
          .delivering
          .values()
          .any(|delivery| delivery.words.iter().any(|word| word.chat_id == room));

      (waits, conv.and_then(|conv| conv.working.as_ref()).map(|working| working.round.clone()))
    };

    if !waits {
      talk_lane::let_go(&self.0.receiver, &talk, talk.floor.release(crate::now_ms(), round));
    }
  }

  // The lines held in the room's talk let go, where no decision on them will come.
  pub(super) fn keep_held(&self, room: i64) {
    if let Some(talk) = self.0.receiver.live_talks().floor_in(room, self.agent()) {
      talk_lane::keep_lines(&self.0.receiver, &talk);
    }
  }

  /// The talk's session asked for its summary, as a quiet round of the room behind whatever round is running;
  /// none where it wrote none.
  pub async fn talk_summary(&self, chat_id: i64, prompt: &str) -> Option<String> {
    let _lock = self.0.round.take("a talk's summary").await;
    let asking = Asking {
      chat_id,
      session: String::new(),
      prompt: prompt.to_owned(),
      via: None,
      answers: vec![],
      began: now_ms(),
      context: Default::default(),
      standing: true,
      once: true,
      handoff: false,
      going: None,
    };
    let held = self.held_session(chat_id).await;
    let asked = self.carry_quietly(&asking, &held).await;

    // Cleared under the round's lock, so no send before the summary is told the talk is on again.
    self.0.receiver.talk_lanes().untold(chat_id, self.agent());

    self.close_idle(chat_id).await;

    match asked {
      Ok(reply) => {
        // A talk opened again meanwhile has its words pushed into this send, whose answer is then no summary.
        let own = own_answer::of(&self.0.receiver, chat_id, &reply).await;

        if own.is_none() {
          eprintln!("chat {chat_id}: no talk summary: the answer to its own line was not told apart");
        }

        own
          .map(|text| crate::form::strip_prompt_scaffolding(&text))
          .filter(|text| !text.is_empty())
      }
      Err(failure) => {
        eprintln!("chat {chat_id}: the talk's session wrote no summary: {}", failure.said());

        None
      }
    }
  }

  // A conversation a quiet round opened and left with nothing to do is closed.
  async fn close_idle(&self, chat_id: i64) {
    let idle = self
      .state()
      .active
      .get(&chat_id)
      .is_some_and(|conv| !conv.has_round() && conv.buffer.is_empty() && conv.instructions.is_empty());

    if idle {
      self.close(chat_id).await;
    }
  }
}
