//! The wake of a talk gone quiet: the session answering it is asked once for the news it was handed.

use super::*;

const PAUSE: Duration = Duration::from_millis(300);
const PIECE: Duration = Duration::from_millis(100);
const LOOK: Duration = Duration::from_millis(10);
// Long enough for a wake that is coming to have come.
const PASSED: Duration = Duration::from_millis(900);

// The session answering the talk in each way of answering it.
const WAYS: [&str; 2] = [LIVE, MAIN];

async fn quiet_talk(session: StandInSession, way: &str) -> Talking {
  // A voice of its own, so `speak` goes out aloud.
  let settings = if way == LIVE { speaking() } else { json!({ "voice": "tester" }) };
  let paced = |receiver: Receiver| receiver.pausing_talks_after(PAUSE, PIECE, LOOK);
  let talk = talking_as(session, settings, HELD, HELD, paced).await;

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();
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

fn pieces(talk: &Talking) -> Vec<String> {
  talk.handed(&CHAT_ROUND.live_lane.piece)
}

// A send of the talk's session standing at work, whose text once let go is `ends`.
async fn working_to_end(talk: &Talking, ends: &str) {
  until("the send at work", || talk.session.working()).await;
  talk.session.end_as(Some(json!({ "outcome": "answered", "answer": ends })));
}

async fn finish(talk: &Talking) {
  talk.session.let_go();
  talk.rests().await;
  talk.session.end_as(None);
}

// Short enough to have sounded well within `PASSED`.
const SAID: &str = "One.";

// A talk asked at its first pause for the news handed to it, the round asking it still at work.
async fn asked_for_news(
  way: &str,
  ends: &str,
) -> (Talking, std::sync::Arc<bmo_receiver::chat::live::Talk>) {
  let talk = quiet_talk(answering(), way).await;
  let floor = talk.front.receiver().live_talks().talk_in(ROOM, AGENT).unwrap();

  floor.floor.hearing(now_ms());
  queued(&talk, way, "the bench is built", Queued::default()).await;
  talk.pass().await;
  talk.reaches("the bench is built").await;
  talk.rests().await;
  talk.session.hold_next();
  floor.floor.unheard();
  until("the wake", || !pauses(&talk).is_empty()).await;
  working_to_end(&talk, ends).await;

  (talk, floor)
}

fn part(floor: &bmo_receiver::chat::live::Talk, message: i64) {
  floor.floor.came(came(message));
}

#[tokio::test]
async fn news_left_is_asked_for_again_once_he_has_spoken() {
  for way in WAYS {
    let (talk, floor) = asked_for_news(way, "Told one.\nlanguage: de\nMore.").await;

    finish(&talk).await;
    tokio::time::sleep(PASSED).await;
    assert_eq!(pauses(&talk).len(), 1, "{way}: he has not spoken");

    part(&floor, 2);
    until("the second ask", || pauses(&talk).len() == 2).await;
    talk.rests().await;
    part(&floor, 3);
    tokio::time::sleep(PASSED).await;
    assert_eq!(pauses(&talk).len(), 2, "{way}: nothing was left");
  }
}

#[tokio::test]
async fn news_stays_left_where_he_spoke_into_its_ask() {
  for way in WAYS {
    let (talk, floor) = asked_for_news(way, "Told one.\nmore").await;

    part(&floor, 2);
    finish(&talk).await;
    until("the second ask", || pauses(&talk).len() == 2).await;
  }
}

#[tokio::test]
async fn news_an_answer_to_him_leaves_is_asked_for_at_the_next_pause() {
  for way in WAYS {
    let (talk, _floor) = asked_for_news(way, "more").await;

    talk.session.let_go();
    talk.rests().await;
    talk.part(2, "what was that").await;
    until("the second ask", || pauses(&talk).len() == 2).await;
  }
}

#[tokio::test]
async fn a_round_of_other_news_does_not_call_off_the_next_piece() {
  for way in WAYS {
    let (talk, _floor) = asked_for_news(way, "next").await;

    talk.sends(way, "speak", SAID).await;
    // Not taken into the send at work, so the row waits for a round of its own.
    *talk.front.standing.agency.saying.lock().unwrap() = Some(Said::Waiting);
    queued(&talk, way, "the chart is drawn", Queued::default()).await;
    talk.pass().await;

    let carried = talk.session.carried().len();

    talk.session.hold_next();
    talk.session.let_go();
    until("the send after it", || talk.session.carried().len() > carried && talk.session.working()).await;
    talk.session.end_as(None);
    talk.session.let_go();
    until("the next piece", || !pieces(&talk).is_empty()).await;
    talk.rests().await;
    tokio::time::sleep(PASSED).await;

    assert_eq!(pieces(&talk), [way]);
  }
}

#[tokio::test]
async fn a_telling_to_go_on_is_woken_for_one_next_piece() {
  for way in WAYS {
    let (talk, _floor) = asked_for_news(way, "language: de\nnext").await;

    talk.sends(way, "speak", SAID).await;
    // The piece's own send is held, so it does not end on the word the ask's did.
    talk.session.hold_next();
    talk.session.let_go();
    until("the next piece", || !pieces(&talk).is_empty()).await;
    until("its send at work", || talk.session.working()).await;
    talk.session.end_as(None);
    talk.session.let_go();
    talk.rests().await;
    tokio::time::sleep(PASSED).await;

    assert_eq!(pieces(&talk), [way]);
  }
}

#[tokio::test]
async fn a_round_that_said_nothing_sets_no_next_piece() {
  for way in WAYS {
    let (talk, _floor) = asked_for_news(way, "next").await;

    finish(&talk).await;
    tokio::time::sleep(PASSED).await;

    assert!(pieces(&talk).is_empty(), "{way}");
  }
}

#[tokio::test]
async fn words_of_his_call_off_the_next_piece() {
  for way in WAYS {
    let (talk, floor) = asked_for_news(way, "next").await;

    talk.sends(way, "speak", SAID).await;
    floor.floor.hearing(now_ms());
    finish(&talk).await;
    part(&floor, 2);
    floor.floor.unheard();
    tokio::time::sleep(PASSED).await;

    assert!(pieces(&talk).is_empty(), "{way}");
  }
}

#[tokio::test]
async fn a_sentence_that_ends_with_an_end_word_sets_nothing() {
  for way in WAYS {
    for ends in ["There is not much more.", "I will tell you next"] {
      let (talk, floor) = asked_for_news(way, ends).await;

      talk.sends(way, "speak", SAID).await;
      finish(&talk).await;
      part(&floor, 2);
      tokio::time::sleep(PASSED).await;

      assert_eq!(pauses(&talk).len(), 1, "{way}: {ends}");
      assert!(pieces(&talk).is_empty(), "{way}: {ends}");
    }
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
