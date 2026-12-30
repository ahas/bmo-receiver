//! Which words said over a supervisor's line stop it (docs/messages.md, 「The talk of several」): a call by name
//! settles it, a model judges the rest, and where none answers only an exchange under way does.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use bmo_receiver::group_talk::sound::{self, Listener, Out};
use receiver_ports::models::Verdict;

use crate::integration::common::helpers::until;
use crate::integration::common::units::{AGENT, StandInModels};
use crate::integration::group_sound::{next, noted, seat_of, sounding, supervisor_seat};
use crate::integration::group_talks::{OTHER, Talk};

const FRAME: usize = 2400;
const LINE: &str = "The afternoon train leaves from the second platform.";

// A talk with a long line of the answering supervisor's sounding.
async fn telling() -> (Talk, Value, Arc<Listener>) {
  let (talk, mine) = sounding(Duration::from_millis(20), FRAME * 400).await;
  let listener =
    sound::listen(&talk.front.receiver(), crate::integration::group_talks::ROOM, seat_of(&mine));
  let listener = listener.unwrap();

  talk.says(AGENT, 100, LINE).await;
  assert_eq!(noted(&listener).await, (supervisor_seat(&mine, AGENT), true));

  (talk, mine, listener)
}

async fn goes_on(listener: &Listener) {
  // Past what already stood waiting, so that the frames are ones sent since.
  for _ in 0..30 {
    assert!(matches!(next(listener).await, Out::Sound(_)), "the line goes on");
  }
}

async fn stops(listener: &Listener) {
  while let Out::Sound(_) = next(listener).await {}
}

fn models(talk: &Talk) -> &StandInModels {
  &talk.front.standing.models
}

#[tokio::test]
async fn a_call_of_the_one_speaking_stops_it_and_of_another_alone_does_not_with_no_model_asked() {
  let (talk, mine, listener) = telling().await;
  let other = "Ben, come and see this";

  talk.part(&mine, 1, other).await;
  goes_on(&listener).await;
  assert_eq!(talk.cut_of(other).await, Value::Null);

  let called = "Ari, one thing";

  talk.part(&mine, 2, called).await;
  stops(&listener).await;
  assert_eq!(talk.cut_of(called).await["messageId"], 100);
  assert_eq!(models(&talk).asked(), []);
}

#[tokio::test]
async fn the_line_goes_on_while_the_model_judges_and_after_it_says_so_and_stops_where_it_says_stop() {
  let (talk, mine, listener) = telling().await;
  let chatter = "did you bring the umbrella";

  models(&talk).answering(Verdict::GoOn);
  models(&talk).hold();
  tokio::join!(talk.part(&mine, 1, chatter), async {
    until("the judge asked", || !models(&talk).asked().is_empty()).await;
    goes_on(&listener).await;
    models(&talk).release();
  });
  goes_on(&listener).await;
  assert_eq!(talk.cut_of(chatter).await, Value::Null);

  let (feature, instruction, said) = models(&talk).asked().remove(0);

  assert_eq!(feature, "talk-listener");
  assert!(instruction.contains("\"go_on\""), "{instruction}");
  assert!(said.contains(&format!("is saying: {LINE}\nDana said meanwhile: {chatter}")), "{said}");
  assert!(said.contains("Ben (assistant)"), "{said}");

  let question = "which day is that";

  models(&talk).answering(Verdict::Stop);
  talk.part(&mine, 2, question).await;
  stops(&listener).await;
  assert_eq!(talk.cut_of(question).await["messageId"], 100);
}

#[tokio::test]
async fn a_part_with_more_to_come_is_judged_with_the_one_after_it() {
  let (talk, mine, _listener) = telling().await;
  let first = json!({ "type": "part", "id": 1, "text": "the thing about", "from": 0, "to": 33_600, "more": true,
    "timings": {}, "speaker": null });

  models(&talk).answering(Verdict::GoOn);
  talk.posts(&mine, first).await;
  talk.part(&mine, 2, "our weekend").await;

  let said = models(&talk).asked().pop().unwrap().2;

  assert!(said.ends_with("Dana said meanwhile: the thing about our weekend"), "{said}");
  assert!(!said.contains("Dana: the thing about"), "{said}");
}

#[tokio::test]
async fn a_verdict_that_comes_after_its_line_ended_stops_no_later_line() {
  let (talk, mine) = sounding(Duration::from_millis(20), FRAME * 40).await;
  let room = crate::integration::group_talks::ROOM;
  let listener = sound::listen(&talk.front.receiver(), room, seat_of(&mine)).unwrap();
  let (first, second) = (supervisor_seat(&mine, AGENT), supervisor_seat(&mine, OTHER));
  let words = "which day is that";

  models(&talk).answering(Verdict::Stop);
  models(&talk).hold();
  talk.says(AGENT, 100, LINE).await;
  talk.says(OTHER, 101, "The second shelf holds the maps.").await;
  assert_eq!(noted(&listener).await, (first, true));
  tokio::join!(talk.part(&mine, 1, words), async {
    assert_eq!(noted(&listener).await, (first, false));
    assert_eq!(noted(&listener).await, (second, true));
    models(&talk).release();
  });

  for _ in 0..30 {
    assert!(matches!(next(&listener).await, Out::Sound(_)), "the next line goes on");
  }

  assert_eq!(talk.cut_of(words).await, Value::Null);
}

#[tokio::test]
async fn with_no_judgement_only_the_one_in_an_exchange_with_the_speaker_stops_it() {
  let (talk, mine, listener) = telling().await;
  let stray = "which day is that";

  models(&talk).hold();
  tokio::join!(talk.part(&mine, 1, stray), async {
    until("the judge asked", || !models(&talk).asked().is_empty()).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_millis(1600)).await;
    tokio::time::resume();
  });
  goes_on(&listener).await;
  assert_eq!(talk.cut_of(stray).await, Value::Null, "nobody was talking with it");
  models(&talk).release();

  // Called, so that the two are talking; the line it was cut in is followed by its answer's.
  talk.part(&mine, 2, "Ari, what did you find").await;
  stops(&listener).await;
  talk.rests().await;
  talk.says(AGENT, 102, "I found the old timetable.").await;

  while noted(&listener).await != (supervisor_seat(&mine, AGENT), true) {}

  let follows = "and for tomorrow as well";

  talk.part(&mine, 3, follows).await;
  stops(&listener).await;
  assert_eq!(talk.cut_of(follows).await["messageId"], 102);
}

#[tokio::test]
async fn with_the_agents_unreadable_the_part_is_still_kept_and_no_model_is_asked() {
  let (talk, mine, listener) = telling().await;
  let stray = "which day is that";

  models(&talk).answering(Verdict::Stop);
  talk.front.standing.agency.going_down();
  talk.part(&mine, 1, stray).await;
  goes_on(&listener).await;
  assert_eq!(talk.lines_saying(stray).await, 1);
  assert_eq!(talk.cut_of(stray).await, Value::Null);
  assert_eq!(models(&talk).asked(), []);
}

#[tokio::test]
async fn a_verdict_that_comes_after_its_line_ended_stops_the_next_line_of_the_same_supervisor() {
  let (talk, mine) = sounding(Duration::from_millis(20), FRAME * 40).await;
  let room = crate::integration::group_talks::ROOM;
  let listener = sound::listen(&talk.front.receiver(), room, seat_of(&mine)).unwrap();
  let seat = supervisor_seat(&mine, AGENT);
  let words = "which day is that";

  models(&talk).answering(Verdict::Stop);
  models(&talk).hold();
  talk.says(AGENT, 100, LINE).await;
  talk.says(AGENT, 101, "The evening one leaves from the first.").await;
  assert_eq!(noted(&listener).await, (seat, true));
  tokio::join!(talk.part(&mine, 1, words), async {
    assert_eq!(noted(&listener).await, (seat, false));
    assert_eq!(noted(&listener).await, (seat, true));
    models(&talk).release();
  });
  assert_eq!(noted(&listener).await, (seat, false));
  assert_eq!(talk.cut_of(words).await, Value::Null);
}
