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
async fn words_the_engine_cannot_read_are_named_in_the_one_asking() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["The build is v one two three."]).await;

  *front.standing.voice.unread.lock().unwrap() = vec!["v1.2.3".to_owned()];

  assert_eq!(said(&front, "build: v1.2.3", false, LONG).await, "The build is v one two three.");

  let asked = front.standing.agency.narrated.lock().unwrap().clone();

  assert_eq!(asked.len(), 1);
  assert!(
    asked[0].note.starts_with(rules()) && asked[0].note.contains("v1.2.3"),
    "{}",
    asked[0].note
  );
}

#[tokio::test]
async fn words_an_answer_newly_leaves_unread_are_asked_once_more_and_the_first_answer_stands_without_it() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["The build is nightly.", "The build is for the night."]).await;

  *front.standing.voice.unread.lock().unwrap() = vec!["nightly".to_owned()];

  assert_eq!(said(&front, "build: done", false, LONG).await, "The build is for the night.");

  let asked = front.standing.agency.narrated.lock().unwrap().clone();

  assert_eq!(asked.len(), 2);
  assert_eq!(asked[1].text, "The build is nightly.");
  assert!(asked[1].note.contains("nightly"), "{}", asked[1].note);

  front
    .standing
    .agency
    .narrations
    .lock()
    .unwrap()
    .push_back("The build is nightly.".to_owned());

  let receiver = front.standing.receiver.clone().wording_within(LONG);
  let unsaid = Unsaid {
    agent: AGENT,
    text: "build: done",
    language: Some(Language::English),
    spoken: false,
    voice: "voice-a",
  };
  let made = worded(&receiver, front.standing.voice.as_ref(), unsaid).await;

  assert_eq!((made.text.as_str(), made.whole), ("The build is nightly.", true));
}

#[derive(serde::Deserialize)]
struct Korean {
  written: String,
  answer: String,
  left: Vec<String>,
}

#[tokio::test]
async fn hangul_left_as_written_and_the_word_of_an_item_number_ask_nothing_more() {
  let lines: Korean = toml::from_str(include_str!("../fixtures/aloud-korean.toml")).unwrap();
  let scratch = Scratch::new().await;
  let front = front(&scratch, &[&lines.answer]).await;

  *front.standing.voice.unread.lock().unwrap() = lines.left;

  assert_eq!(said_in(Language::Korean, &front, &lines.written, false, LONG).await, lines.answer);

  let asked = front.standing.agency.narrated.lock().unwrap().clone();

  assert_eq!(asked.len(), 1);
  assert_eq!(asked[0].note, rules());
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
async fn an_answer_that_drops_or_adds_a_figure_is_asked_once_more_and_then_leaves_the_text_as_it_stands() {
  const LINE: &str = "1. Item 12 closed on 2026-03-04 with 1,200 rows, see https://example.test/7";
  let scratch = Scratch::new().await;
  let front = front(&scratch, &[]).await;
  let asked = |answer: &str| {
    front.standing.agency.narrations.lock().unwrap().push_back(answer.to_owned());
  };
  let askings = || front.standing.agency.narrated.lock().unwrap().len();

  for answer in [
    "Item closed on 2026-03-04 with 1,200 rows.",
    "Item 12 closed on 2026-03-04 with 1,200 rows in 3 tables.",
  ] {
    asked(answer);
    asked(answer);
    let before = askings();

    assert_eq!(said(&front, LINE, false, LONG).await, LINE, "{answer}");
    assert_eq!(askings() - before, 2);
  }

  let kept = "Item 12 closed on 2026-3-4 with 1200 rows at 7.";
  asked("Item closed.");
  asked(kept);

  assert_eq!(said(&front, LINE, false, LONG).await, kept);

  let last = front.standing.agency.narrated.lock().unwrap().last().cloned().unwrap();

  assert_eq!(last.text, LINE);
  assert!(last.note.contains("12") && last.note.contains("1,200"), "{}", last.note);
}

#[tokio::test]
async fn figures_joined_to_latin_letters_may_go_and_a_fraction_keeps_its_zeros() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["The new build keeps logs for ninety days."]).await;

  assert_eq!(
    said(&front, "v2.4.1 keeps 40GB of logs for 90d.", false, LONG).await,
    "The new build keeps logs for ninety days."
  );
  assert_eq!(front.standing.agency.narrated.lock().unwrap().len(), 1);

  front
    .standing
    .agency
    .narrations
    .lock()
    .unwrap()
    .push_back("Version 1.02 is out.".to_owned());

  assert_eq!(said(&front, "v1.02 is out.", false, LONG).await, "Version 1.02 is out.");
  assert_eq!(front.standing.agency.narrated.lock().unwrap().len(), 2);

  front
    .standing
    .agency
    .narrations
    .lock()
    .unwrap()
    .push_back("It took 1.5 seconds.".to_owned());

  assert_eq!(said(&front, "It took 1.05 seconds.", false, LONG).await, "It took 1.05 seconds.");
}

#[tokio::test]
async fn an_item_number_that_labels_a_link_is_held_as_one() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["Task#12 is done."]).await;

  *front.standing.voice.unread.lock().unwrap() = vec!["Task".to_owned()];

  let written = "[Task#12](https://example.test/12) is done.";

  assert_eq!(said(&front, written, false, LONG).await, "Task#12 is done.");

  let asked = front.standing.agency.narrated.lock().unwrap().clone();

  assert_eq!(asked.len(), 1);
  assert_eq!(asked[0].note, rules());
}

#[tokio::test]
async fn an_item_number_written_another_way_is_asked_once_more_and_its_answer_still_said() {
  const LINE: &str = "Task#12 is done.";
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["Task 12 is done.", "Task#12 is now done.", "Task 12 is done."]).await;

  assert_eq!(said(&front, LINE, false, LONG).await, "Task#12 is now done.");
  assert!(front.standing.agency.narrated.lock().unwrap()[1].note.contains("Task#12"));
  assert_eq!(said(&front, LINE, false, LONG).await, "Task 12 is done.");
}
