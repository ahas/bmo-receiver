//! The wake of a talk gone quiet: the session answering it is asked once for the news it was handed.

use super::*;

const PAUSE: Duration = Duration::from_millis(300);
const LOOK: Duration = Duration::from_millis(10);
// Long enough for a wake that is coming to have come.
const PASSED: Duration = Duration::from_millis(900);

// The session answering the talk in each way of answering it.
const WAYS: [&str; 2] = [LIVE, MAIN];

async fn quiet_talk(session: StandInSession, way: &str) -> Talking {
  let settings = if way == LIVE { apart() } else { json!({}) };
  let paced = |receiver: Receiver| receiver.pausing_talks_after(PAUSE, LOOK);
  let talk = talking_as(session, settings, HELD, HELD, paced).await;

  talk.open().await;

  if way == LIVE {
    talk.reaches(OPENS).await;
  }

  talk
}

async fn queued(talk: &Talking, way: &str, text: &str, row: Queued<'_>) {
  let lane = if way == LIVE { Addressed::Live } else { Addressed::Room };
  let row = Queued { lane, ..row };

  instructions::queue(talk.scratch.db(), AGENT, ROOM, text, &row).await.unwrap();
}

fn pauses(talk: &Talking) -> Vec<String> {
  talk.handed(&CHAT_ROUND.live_lane.pause)
}

#[tokio::test]
async fn a_pause_after_news_asks_the_answering_session_for_it_once() {
  for way in WAYS {
    let talk = quiet_talk(answering(), way).await;
    let floor = talk.front.receiver().live_talks().talk_in(ROOM, AGENT).unwrap();

    // Words being heard put the pause off until the news' rounds, however many, are over.
    floor.floor.hearing(now_ms());
    for news in ["the bench is built", "the chart is drawn"] {
      queued(&talk, way, news, Queued::default()).await;
    }
    talk.pass().await;
    talk.reaches("the chart is drawn").await;
    talk.rests().await;
    talk.session.hold_next();
    floor.floor.unheard();
    until("the wake", || !pauses(&talk).is_empty()).await;
    until("the round telling it", || talk.session.working()).await;
    // The round may speak: it is no quiet one.
    talk.sends(way, "say", "the bench is built and drawn").await;
    talk.session.let_go();
    tokio::time::sleep(PASSED).await;

    assert_eq!(talk.lines_saying("the bench is built and drawn").await, 1);
    assert_eq!(pauses(&talk), [way]);
  }
}

#[tokio::test]
async fn no_pause_is_told_over_words_being_heard_or_a_round_at_work() {
  for way in WAYS {
    // The round the news opens: the talk's session has had its opening one already.
    let held = if way == LIVE { 2 } else { 1 };
    let talk = quiet_talk(answering().holding_sends(&[held]), way).await;

    queued(&talk, way, "the bench is built", Queued::default()).await;
    talk.pass().await;
    talk.reaches("the bench is built").await;
    tokio::time::sleep(PASSED).await;
    assert!(pauses(&talk).is_empty(), "{way}: a round was at work");

    let floor = talk.front.receiver().live_talks().talk_in(ROOM, AGENT).unwrap();

    floor.floor.hearing(now_ms());
    talk.session.let_go();
    tokio::time::sleep(PASSED).await;
    assert!(pauses(&talk).is_empty(), "{way}: words were being heard");

    floor.floor.unheard();
    until("the wake", || !pauses(&talk).is_empty()).await;
  }
}

#[tokio::test]
async fn no_pause_is_told_while_a_held_line_waits_to_be_decided() {
  for way in WAYS {
    let talk = quiet_talk(answering(), way).await;
    let floor = talk.front.receiver().live_talks().talk_in(ROOM, AGENT).unwrap();

    // A listener that tells a sounding, so a line can be held.
    floor.floor.sounded(0);
    line(&floor.floor, 1);
    floor.floor.came(came(2));
    queued(&talk, way, "the bench is built", Queued::default()).await;
    talk.pass().await;
    talk.reaches("the bench is built").await;
    talk.rests().await;
    tokio::time::sleep(PASSED).await;
    assert!(pauses(&talk).is_empty(), "{way}");

    floor.floor.give_up(&floor.floor.held());
    until("the wake", || !pauses(&talk).is_empty()).await;
  }
}

#[tokio::test]
async fn a_pause_with_no_news_to_hold_tells_nothing() {
  for way in WAYS {
    let talk = quiet_talk(answering(), way).await;
    let kept_back = Queued {
      agent_only: true,
      ..Queued::default()
    };
    let urgent = Queued {
      sort: Some(instructions::TALK_URGENT),
      ..Queued::default()
    };

    queued(&talk, way, "files were swept", kept_back).await;
    queued(&talk, way, "the bench caught fire", urgent).await;
    talk.pass().await;
    talk.reaches("the bench caught fire").await;
    tokio::time::sleep(PASSED).await;

    assert!(pauses(&talk).is_empty(), "{way}");
  }
}
