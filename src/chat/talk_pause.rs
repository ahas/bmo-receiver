//! The wake of a talk gone quiet (docs/messages.md, 「The live talk」): the session answering a talk may hold news it
//! has not told or a next piece of a telling, so it is asked for one of them when the talk pauses.

use std::sync::Arc;

use receiver_policy::chat_round::CHAT_ROUND;

use super::instructions::lane_of;
use super::lane::Lane;
use super::live::Talk;
use super::talk_floor::Due;
use crate::receiver::Receiver;

/// Rows handed to the lane `key` of `agent`'s: each talk that lane answers is watched for its next pause.
pub async fn handed(receiver: &Receiver, agent: &str, key: &str) {
  for talk in receiver.live_talks().answered_by(agent) {
    if answering(receiver, &talk).await == key {
      talk.floor.hold_news();
      noted(receiver, &talk);
    }
  }
}

/// What the talk's floor now holds of news and pieces, told to the talk's end and watched for.
pub fn noted(receiver: &Receiver, talk: &Arc<Talk>) {
  receiver.talk_lanes().unheard(talk.room, &talk.supervisor, talk.floor.news_unheard());

  if talk.floor.watch() {
    tokio::spawn(watch(receiver.clone(), talk.clone()));
  }
}

/// Whether `word` is the whole last line of a round's text, its case and a closing full stop aside.
pub fn ends_on(text: &str, word: &str) -> bool {
  let last = text.trim_end().lines().next_back().unwrap_or_default().trim();

  last.strip_suffix('.').unwrap_or(last).eq_ignore_ascii_case(word)
}

// The lane whose session answers the talk now.
async fn answering(receiver: &Receiver, talk: &Talk) -> String {
  let agent = &talk.supervisor;

  match receiver.talk_lanes().beside(talk.room, agent) {
    Some(_) => Lane::live(agent, talk.room).key(),
    None => lane_of(receiver, agent, talk.room).await.key(),
  }
}

// Ends with the talk over for good; a talk let go and opened again keeps its floor, so it is waited for. The lane
// is the one answering as the pause comes.
async fn watch(receiver: Receiver, talk: Arc<Talk>) {
  let (pause, piece, look) = receiver.pause_pace();

  loop {
    tokio::time::sleep(look).await;

    let talks = receiver.live_talks();
    let held = talks.floor_in(talk.room, &talk.supervisor);

    if !held.is_some_and(|held| held.floor.same(&talk.floor)) {
      return;
    }

    if talks.talk_in(talk.room, &talk.supervisor).is_none() || talk.floor.due(pause, piece).is_none() {
      continue;
    }

    let key = answering(&receiver, &talk).await;
    let Some(conversations) = receiver.runner().and_then(|runner| runner.lane(&key)) else {
      continue;
    };

    // Looked at again: words may have come while the lane was found.
    let Some(due) = talk.floor.due(pause, piece).filter(|_| conversations.idle()) else {
      continue;
    };
    let line = match due {
      Due::News => {
        talk.floor.news_asked();
        &CHAT_ROUND.live_lane.pause
      }
      Due::Piece => {
        talk.floor.piece_asked();
        &CHAT_ROUND.live_lane.piece
      }
    };

    conversations.instruct_now(talk.room, line.clone()).await;
  }
}
