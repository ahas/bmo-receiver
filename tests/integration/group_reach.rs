//! How far a supervisor's line has sounded, as every seat of the talk is told it (docs/messages.md, 「The talk
//! of several」).

use std::time::Duration;

use serde_json::Value;

use bmo_receiver::group_talk::sound::{self, Listener, Out};
use receiver_ports::models::Verdict;

use crate::integration::common::units::AGENT;
use crate::integration::group_sound::{coming, seat_of, sounding, told};
use crate::integration::group_talks::ROOM;

// The samples of a tenth of a second.
const FRAME: usize = 2400;
const WORDS: &str = "The museum closes at six this week.";

// The next word told of a line, the sound and every other word passed over.
pub(super) async fn line_note(listener: &Listener) -> Value {
  loop {
    if let Out::Note(note) = told(listener).await {
      let note: Value = serde_json::from_str(&note).unwrap();

      if note["on"].is_boolean() {
        return note;
      }
    }
  }
}

// Every word of the line until it stops, that one last.
pub(super) async fn until_over(listener: &Listener) -> Vec<Value> {
  let mut notes = vec![line_note(listener).await];

  while notes.last().unwrap()["on"] == true {
    notes.push(line_note(listener).await);
  }

  notes
}

#[tokio::test]
async fn a_line_said_to_its_end_tells_how_far_it_has_sounded_and_how_long_it_is() {
  let (talk, mine) = sounding(Duration::from_millis(5), FRAME * 25).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();

  talk.says(AGENT, 100, WORDS).await;

  let mut notes = until_over(&listener).await;
  let over = notes.pop().unwrap();
  let reached: Vec<u64> = notes.iter().map(|note| note["atMs"].as_u64().unwrap()).collect();

  assert_eq!(reached[0], 0, "{notes:?}");
  assert!(
    reached.windows(2).all(|pair| pair[0] < pair[1] && pair[1] - pair[0] <= 1_000),
    "{reached:?}"
  );
  assert!(*reached.last().unwrap() >= 1_500, "{reached:?}");
  assert!(notes.iter().any(|note| note["ofMs"] == 2_500), "{notes:?}");
  assert_eq!(
    (&over["atMs"], &over["ofMs"], &over["whole"]),
    (&2_500.into(), &2_500.into(), &true.into())
  );
}

#[tokio::test]
async fn a_line_stopped_by_words_meant_for_it_was_not_said_whole() {
  let (talk, mine) = sounding(Duration::from_millis(20), FRAME * 100).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();

  talk.front.standing.models.answering(Verdict::Stop);
  talk.says(AGENT, 100, WORDS).await;
  assert_eq!(line_note(&listener).await["on"], true);
  talk.part(&mine, 1, "hold on a moment").await;

  let over = until_over(&listener).await.pop().unwrap();

  assert_eq!(over["whole"], false, "{over}");
  assert!(over["atMs"].as_u64().unwrap() < 10_000, "{over}");
}

#[tokio::test]
async fn a_line_whose_sound_fails_has_no_length_and_was_not_said_whole() {
  let (talk, mine, pieces) = coming(FRAME * 6).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();

  talk.speaks(WORDS).await;
  assert_eq!(line_note(&listener).await["on"], true);
  pieces.send(Err("the engine gave up".to_owned())).unwrap();

  let over = until_over(&listener).await.pop().unwrap();

  assert_eq!((&over["ofMs"], &over["whole"]), (&Value::Null, &false.into()), "{over}");
}

#[tokio::test]
async fn a_line_that_gives_way_is_not_whole_and_counts_from_its_start_again() {
  let (talk, mine) = sounding(Duration::from_millis(100), FRAME * 20).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();

  talk.says(AGENT, 100, WORDS).await;
  assert_eq!(line_note(&listener).await["on"], true);
  talk.hearing(&mine, true).await;

  let gave = until_over(&listener).await.pop().unwrap();

  assert_eq!(gave["whole"], false, "{gave}");
  talk.hearing(&mine, false).await;

  let again = line_note(&listener).await;

  assert_eq!((&again["on"], &again["atMs"]), (&true.into(), &0.into()), "{again}");
}
