//! The wake of a talk gone quiet (docs/messages.md, 「The live talk」): the session answering a talk that was handed
//! instructions may hold news it has not told, so it is told once when the talk next pauses.

use std::sync::Arc;

use receiver_policy::chat_round::CHAT_ROUND;

use super::instructions::lane_of;
use super::lane::Lane;
use super::live::Talk;
use crate::receiver::Receiver;

/// Rows handed to the lane `key` of `agent`'s: each talk that lane answers is watched for its next pause.
pub async fn handed(receiver: &Receiver, agent: &str, key: &str) {
  for talk in receiver.live_talks().answered_by(agent) {
    if answering(receiver, &talk).await == key && talk.floor.hold_news() {
      tokio::spawn(watch(receiver.clone(), talk));
    }
  }
}

// The lane whose session answers the talk now.
async fn answering(receiver: &Receiver, talk: &Talk) -> String {
  let agent = &talk.supervisor;

  match receiver.talk_lanes().beside(talk.room, agent) {
    Some(_) => Lane::live(agent, talk.room).key(),
    None => lane_of(receiver, agent, talk.room).await.key(),
  }
}

// Ends at the pause or with the talk over for good; a talk let go and opened again keeps its floor, so it is
// waited for. The lane is the one answering as the pause comes.
async fn watch(receiver: Receiver, talk: Arc<Talk>) {
  let (pause, look) = receiver.pause_pace();

  loop {
    tokio::time::sleep(look).await;

    let talks = receiver.live_talks();
    let held = talks.floor_in(talk.room, &talk.supervisor);

    if !held.is_some_and(|held| held.floor.same(&talk.floor)) {
      return;
    }

    if talks.talk_in(talk.room, &talk.supervisor).is_none() || !talk.floor.quiet_for(pause) {
      continue;
    }

    let key = answering(&receiver, &talk).await;
    let Some(conversations) = receiver.runner().and_then(|runner| runner.lane(&key)) else {
      return;
    };

    if conversations.idle() {
      talk.floor.news_asked();
      conversations.instruct_now(talk.room, CHAT_ROUND.live_lane.pause.clone()).await;

      return;
    }
  }
}
