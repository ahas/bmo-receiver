//! The words a text is said in: what the narrator is asked, what the engine could not read asked once more, and a
//! text the narrator does not answer for said as it stands.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bmo_receiver::chat::aloud::{Unsaid, rules, worded};
use receiver_ports::speech::SpeechEngine;
use room_calls::output_language::Language;

use crate::integration::common::Scratch;
use crate::integration::common::queue::{Front, stood};
use crate::integration::common::units::{AGENT, OWNERS_ACCOUNT, owned_by, registration};

const WRITTEN: &str = "| disk | state |\n| --- | --- |\n| one | full |";

async fn front(scratch: &Scratch, answers: &[&str]) -> Front {
  let front = stood(scratch, -500).await;
  let agency = &front.standing.agency;

  agency.registering(vec![owned_by(registration(AGENT, "Agent A", vec![], None), OWNERS_ACCOUNT)]);
  agency.narrations.lock().unwrap().extend(answers.iter().map(|one| (*one).to_owned()));

  front
}

async fn said(front: &Front, text: &str, spoken: bool, within: Duration) -> String {
  said_in(Language::English, front, text, spoken, within).await
}

async fn said_in(language: Language, front: &Front, text: &str, spoken: bool, within: Duration) -> String {
  let receiver = front.standing.receiver.clone().wording_within(within);
  let engine: &dyn SpeechEngine = front.standing.voice.as_ref();
  let unsaid = Unsaid {
    agent: AGENT,
    text,
    language: Some(language),
    spoken,
    voice: "voice-a",
  };

  worded(&receiver, engine, unsaid).await.text
}

const LONG: Duration = Duration::from_secs(20);

#[tokio::test]
async fn a_written_text_is_worded_by_the_narrator_under_the_manual_s_rules_for_its_agent_s_owner() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["Disk one is full."]).await;

  assert_eq!(said(&front, WRITTEN, false, LONG).await, "Disk one is full.");

  let asked = front.standing.agency.narrated.lock().unwrap().clone();

  assert_eq!(asked.len(), 1);
  assert_eq!(
    (asked[0].language.as_str(), asked[0].text.as_str(), asked[0].owner),
    ("English", WRITTEN, Some(OWNERS_ACCOUNT))
  );
  assert_eq!(asked[0].note, rules());
  assert!(!rules().is_empty() && !rules().contains("bmo/") && !rules().contains("`spoken`"));
}

#[tokio::test]
async fn words_the_engine_could_not_read_are_asked_of_the_narrator_once_more() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["The build is v1.2.3.", "The build is v one two three."]).await;

  *front.standing.voice.unread.lock().unwrap() = vec!["v1.2.3".to_owned(), "one".to_owned()];

  assert_eq!(said(&front, "build: v1.2.3", false, LONG).await, "The build is v one two three.");

  let asked = front.standing.agency.narrated.lock().unwrap().clone();

  assert_eq!(asked.len(), 2);
  assert_eq!(asked[1].text, "The build is v1.2.3.");
  assert!(
    asked[1].note.starts_with(rules()) && asked[1].note.contains("v1.2.3"),
    "{}",
    asked[1].note
  );
}

#[tokio::test]
async fn words_already_said_aloud_are_asked_of_the_narrator_only_where_some_are_unread() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["It is twenty four gigabytes."]).await;

  assert_eq!(said(&front, "It is done.", true, LONG).await, "It is done.");
  assert!(front.standing.agency.narrated.lock().unwrap().is_empty());

  *front.standing.voice.unread.lock().unwrap() = vec!["24GB".to_owned()];

  assert_eq!(said(&front, "It is 24GB.", true, LONG).await, "It is twenty four gigabytes.");
}

#[tokio::test]
async fn a_text_the_narrator_fails_or_answers_in_another_language_is_said_as_it_stands() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &[]).await;

  assert_eq!(said(&front, WRITTEN, false, LONG).await, WRITTEN);

  for (language, answer) in
    [(Language::English, ""), (Language::Korean, "The first disk is now completely full.")]
  {
    front.standing.agency.narrations.lock().unwrap().push_back(answer.to_owned());

    assert_eq!(said_in(language, &front, WRITTEN, false, LONG).await, WRITTEN, "{answer}");
  }
}

#[tokio::test]
async fn a_text_the_narrator_does_not_answer_within_the_bound_is_said_as_it_stands() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &[]).await;

  front.standing.agency.narrator_hangs.store(true, Ordering::SeqCst);

  assert_eq!(said(&front, WRITTEN, false, Duration::from_millis(200)).await, WRITTEN);
}

#[tokio::test]
async fn a_line_the_engine_needs_written_out_is_asked_again_with_the_engine_s_sentence() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["Twelve is done."]).await;
  let sentence = "Write out what the line holds: 12.";

  *front.standing.voice.refusing.lock().unwrap() = Some(("spoken-needed".to_owned(), sentence.to_owned()));

  assert_eq!(said(&front, "12 is done.", true, LONG).await, "Twelve is done.");

  let note = front.standing.agency.narrated.lock().unwrap()[0].note.clone();

  assert!(note.contains(sentence) && !note.contains("http"), "{note}");
}

#[tokio::test]
async fn an_answer_that_drops_or_adds_a_figure_leaves_the_text_as_it_stands() {
  const LINE: &str = "1. Item 12 closed on 2026-03-04 with 1,200 rows, see https://example.test/7";
  let scratch = Scratch::new().await;
  let front = front(&scratch, &[]).await;
  let asked = |answer: &str| {
    front.standing.agency.narrations.lock().unwrap().push_back(answer.to_owned());
  };

  for answer in [
    "Item closed on 2026-03-04 with 1,200 rows.",
    "Item 12 closed on 2026-03-04 with 1,200 rows in 3 tables.",
  ] {
    asked(answer);

    assert_eq!(said(&front, LINE, false, LONG).await, LINE, "{answer}");
  }

  let kept = "Item 12 closed on 2026-03-04 with 1200 rows.";
  asked(kept);

  assert_eq!(said(&front, LINE, false, LONG).await, kept);
}
