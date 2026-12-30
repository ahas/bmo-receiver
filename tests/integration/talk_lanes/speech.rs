//! What the voice engine is told of a live talk's lines: the talk each is made in and the held lines it goes ahead
//! of, and which lines are made no more.

use std::sync::atomic::Ordering;

use super::*;

const FIRST: &str = "the bench is free";
const SECOND: &str = "until noon";

impl Talking {
  // The talk as the listener knows it.
  fn key(&self) -> String {
    format!("{ROOM}-0")
  }

  // The talk and the lines gone ahead of, of each speech asked.
  fn ordered(&self) -> Vec<(Option<String>, Vec<i64>)> {
    let speeches = self.front.standing.voice.briefed().into_iter().filter(|one| one.kind == "speech");

    speeches.map(|one| (one.talk, one.ahead_of)).collect()
  }

  async fn stops_reach(&self, briefings: &[i64]) {
    until("the stops", || self.front.standing.voice.stopped().len() >= briefings.len()).await;
    assert_eq!(self.front.standing.voice.stopped(), briefings);
  }
}

// A talk on the record whose lines are still being made.
async fn talking_of_unmade_lines() -> Talking {
  let talk = talking_and_telling().await;

  *talk.front.standing.voice.state.lock().unwrap() = "waiting".to_owned();
  talk
}

#[tokio::test]
async fn a_line_names_its_talk_and_the_held_lines_it_goes_ahead_of() {
  let talk = talking_and_telling().await;

  talk.sends(LIVE, "speak", FIRST).await;
  talk.sends(LIVE, "speak", SECOND).await;
  talk.part(1, "and tomorrow").await;
  until("the line in the round", || !talk.front.standing.heard.events("round-moved").is_empty()).await;
  *talk.front.standing.agency.unread_words.lock().unwrap() = Some(vec![]);
  talk.sends(LIVE, "speak", "tomorrow it is taken").await;

  let in_talk = Some(talk.key());

  assert_eq!(
    talk.ordered(),
    [(in_talk.clone(), vec![]), (in_talk.clone(), vec![]), (in_talk, vec![1, 2])]
  );

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_line_goes_ahead_of_no_held_line_it_does_not_replace() {
  let talk = talking_and_telling().await;

  talk.sends(LIVE, "speak", FIRST).await;
  talk.part(1, "and tomorrow").await;
  until("the line held", || !talk.held_told().is_empty()).await;
  // The words are still unread as the second line is called, so both may yet be played, the first one first.
  talk.sends(LIVE, "speak", SECOND).await;

  assert_eq!(talk.ordered().last(), Some(&(Some(talk.key()), vec![])));

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_line_spoken_over_is_stopped_and_no_other() {
  let talk = talking_of_unmade_lines().await;

  talk.sends(LIVE, "speak", FIRST).await;
  talk.sends(LIVE, "speak", SECOND).await;

  let line = talk.aloud(FIRST).await.expect("the line kept ahead of its sound");

  talk.sounded(line, 0, 0).await;
  talk.answered_to(no_wait(), 0, Some(json!({ "messageId": line, "seconds": 1.5 }))).await;
  talk.stops_reach(&[1]).await;
  assert_eq!(talk.aloud(FIRST).await, Some(line), "a line spoken over stays, written");

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();
  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_line_given_up_while_it_is_made_is_stopped_and_never_sent_as_words() {
  let talk = talking_aloud().await;

  talk.choose("federation").await;
  talk.open_telling().await;
  *talk.front.standing.voice.state.lock().unwrap() = "waiting".to_owned();

  let voice = talk.front.standing.voice.clone();
  let given_up = async {
    until("the speech asked", || voice.briefed().len() == 1).await;
    talk.part(1, "and tomorrow").await;
    until("the line held", || !talk.drafts_told().is_empty()).await;
    talk.decided("drop").await;
  };
  let (answer, ()) = tokio::join!(talk.sends(LIVE, "speak", FIRST), given_up);

  talk.stops_reach(&[1]).await;
  assert_eq!(talk.aloud(FIRST).await, None, "{answer}");

  let kept = talk.taken_back().await;
  let [(1, line)] = voice.lines()[..] else {
    panic!("the listener was told no line of the speech: {:?}", voice.lines());
  };

  assert_eq!(kept, [format!("taken-back|outdated|{line}|{{}}")]);
  assert!(talk.chat.sent().is_empty(), "{:?}", talk.chat.sent());

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_line_waited_on_past_the_bound_is_stopped_alone() {
  let talk = talking_as(answering().holding_the_first(), speaking(), HELD, HELD, |receiver| {
    receiver.speaking_within(Duration::from_millis(50))
  })
  .await;

  taken(&talk.front.receiver(), AGENT, ROOM, FIRST, &Spoken::default(), None, &[])
    .await
    .unwrap();
  talk.open().await;
  until("the opening send", || talk.session.working()).await;
  talk.sends(LIVE, "speak", SECOND).await;

  talk.stops_reach(&[2]).await;
  assert!(talk.front.standing.voice.stops().is_empty(), "no room's speech is stopped with it");

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_line_whose_sound_still_grows_past_the_bound_is_not_stopped() {
  let talk = talking_as(answering().holding_the_first(), speaking(), HELD, HELD, |receiver| {
    receiver.speaking_within(Duration::from_millis(50))
  })
  .await;
  let voice = &talk.front.standing.voice;

  voice.grows.store(6, Ordering::SeqCst);
  taken(&talk.front.receiver(), AGENT, ROOM, FIRST, &Spoken::default(), None, &[])
    .await
    .unwrap();
  talk.open().await;
  until("the opening send", || talk.session.working()).await;
  talk.sends(LIVE, "speak", SECOND).await;

  talk.stops_reach(&[2]).await;
  assert_eq!(voice.grown(), 6, "the line was waited for while its sound grew");

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_line_whose_caller_stops_waiting_still_goes_out_aloud() {
  let talk = talking_and_telling().await;
  let voice = talk.front.standing.voice.clone();
  let taking = voice.taking.write().await;

  // The call is dropped while its line is with the engine.
  tokio::select! {
    _ = talk.sends(LIVE, "speak", FIRST) => panic!("the line's voice is not taken yet"),
    () = until("the speech handed over", || voice.handed.load(Ordering::SeqCst) == 1) => {}
  }
  drop(taking);

  let mut line = None;

  for _ in 0..400 {
    line = talk.aloud(FIRST).await;

    if line.is_some() {
      break;
    }

    tokio::time::sleep(Duration::from_millis(25)).await;
  }

  assert!(line.is_some(), "the line stands in the room, said aloud");
  talk.session.let_go();
  talk.rests().await;
}

#[test]
fn a_line_whose_voice_is_not_made_reads_as_given_up_only_while_the_talk_goes_on() {
  let floor = Floor::new(true);

  line(&floor, 1);
  assert!(!floor.unsaid(1), "a line that stood was not given up");
  assert!(floor.unsaid(1), "a line no longer standing was");
  floor.end();
  assert!(!floor.unsaid(1), "a talk over lets its lines go out written");
}
