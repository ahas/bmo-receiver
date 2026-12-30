//! The words a text is said in: what the narrator is asked, what the engine could not read asked once more, and a
//! text the narrator does not answer for said as it stands.

use std::time::Duration;

use bmo_receiver::chat::aloud::{Unsaid, rules, worded};
use bmo_receiver::chat::draft::Draft;
use receiver_policy::voice_briefing::VOICE_BRIEFING;
use receiver_ports::speech::{Closing, SpeechEngine};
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
  let receiver = &front.standing.receiver;
  let engine: &dyn SpeechEngine = front.standing.voice.as_ref();
  let unsaid = Unsaid {
    agent: AGENT,
    chat_id: None,
    text,
    language: Some(language),
    said: None,
    spoken,
    voice: "voice-a",
  };

  let draft = Draft::default();

  // Stopped waiting for, it has come as far as its draft says.
  let _ = tokio::time::timeout(within, worded(receiver, engine, unsaid, &draft)).await;

  draft.text().unwrap_or_else(|| OPEN.to_owned())
}

// What a draft with no words to hand on reads as here.
const OPEN: &str = "(a reading is open)";

const LONG: Duration = Duration::from_secs(20);

fn plain() -> String {
  format!("{}\n\n{}", rules(), VOICE_BRIEFING.figures_note)
}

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
  assert_eq!(asked[0].note, plain());
  assert!(!rules().is_empty() && !rules().contains("bmo/") && !rules().contains("`spoken`"));
}

#[tokio::test]
async fn words_the_engine_cannot_read_are_named_in_the_one_asking() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["The build is vee 1.2.3."]).await;

  *front.standing.voice.unread.lock().unwrap() = ["v1.2.3", "CI/CD", "café"].map(str::to_owned).to_vec();

  assert_eq!(
    said(&front, "build: v1.2.3 on CI/CD at café", false, LONG).await,
    "The build is vee 1.2.3."
  );

  let asked = front.standing.agency.narrated.lock().unwrap().clone();

  assert_eq!(asked.len(), 1);
  assert!(
    asked[0].note.starts_with(&plain()) && asked[0].note.contains("v1.2.3 becomes <v as it sounds> 1.2.3"),
    "{}",
    asked[0].note
  );
  assert!(asked[0].note.contains("CI, CD, café"), "{}", asked[0].note);
}

#[tokio::test]
async fn words_an_answer_newly_leaves_unread_are_asked_once_more_and_the_first_answer_stands_without_it() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["The build is nightly.", "The build is for the night."]).await;

  *front.standing.voice.unread.lock().unwrap() = vec!["nightly".to_owned()];

  assert_eq!(said(&front, "- build: done", false, LONG).await, "The build is for the night.");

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

  let unsaid = Unsaid {
    agent: AGENT,
    chat_id: None,
    text: "- build: done",
    language: Some(Language::English),
    said: None,
    spoken: false,
    voice: "voice-a",
  };
  let draft = Draft::default();
  let whole = worded(&front.standing.receiver, front.standing.voice.as_ref(), unsaid, &draft).await;

  assert_eq!((draft.text().as_deref(), whole), (Some("The build is nightly."), true));
}

#[derive(serde::Deserialize)]
struct Korean {
  written: String,
  answer: String,
  left: Vec<String>,
  figures: Figures,
  speech: Vec<Spoken>,
}

#[derive(serde::Deserialize)]
struct Spoken {
  written: String,
  written_closes: Vec<Closing>,
  answer: String,
  answer_closes: Vec<Closing>,
  stands: bool,
}

#[derive(serde::Deserialize)]
struct Figures {
  twice: String,
  readings: Vec<String>,
  kept: String,
  other_value: String,
  longer_number: String,
  latin: String,
  numbered: String,
  garbled: String,
  two_ways: String,
  left: Vec<String>,
  again: String,
  again_word: String,
  again_readings: Vec<String>,
  again_dropped: String,
  again_said: String,
}

fn korean() -> Korean {
  toml::from_str(include_str!("../fixtures/aloud-korean.toml")).unwrap()
}

async fn front_reading_two_ways(scratch: &Scratch, answers: &[&str]) -> Front {
  let front = front(scratch, answers).await;
  let voice = &front.standing.voice;

  let lines = korean().figures;

  *voice.unread.lock().unwrap() = lines.left;
  voice.readings.lock().unwrap().insert(lines.two_ways, lines.readings);

  front
}

#[tokio::test]
async fn a_figure_read_two_ways_is_named_with_both_and_may_be_said_as_one_of_them() {
  let lines = korean().figures;
  let scratch = Scratch::new().await;
  let front = front_reading_two_ways(&scratch, &[&lines.kept]).await;
  let pick = format!("1. {}", lines.readings[0]);
  let picked = lines.twice.replacen(&lines.two_ways, &lines.readings[0], 1);

  assert_eq!(said_in(Language::Korean, &front, &lines.twice, false, LONG).await, lines.kept);

  let note = front.standing.agency.narrated.lock().unwrap()[0].note.clone();

  assert!(note.contains(&lines.readings.join(" / ")), "{note}");
  assert!(note.contains("40GB becomes 40<GB as it sounds>"), "{note}");

  for wrong in [&lines.other_value, &lines.longer_number] {
    front.standing.agency.narrations.lock().unwrap().extend([wrong.clone(), wrong.clone()]);
    picking(&front, &[&pick]);

    assert_eq!(said_in(Language::Korean, &front, &lines.twice, false, LONG).await, picked, "{wrong}");
  }
}

#[tokio::test]
async fn a_reading_the_text_already_says_in_its_own_words_covers_no_figure() {
  let lines = korean().figures;

  let picked = lines.again.replacen(&lines.again_word, &lines.again_readings[0], 1);

  for (answer, expected) in [(&lines.again_dropped, &picked), (&lines.again_said, &lines.again_said)] {
    let scratch = Scratch::new().await;
    let front = front(&scratch, &[answer, answer]).await;
    let voice = &front.standing.voice;

    *voice.unread.lock().unwrap() = vec![lines.again_word.clone()];
    voice
      .readings
      .lock()
      .unwrap()
      .insert(lines.again_word.clone(), lines.again_readings.clone());
    picking(&front, &[&format!("1. {}", lines.again_readings[0])]);

    assert_eq!(&said_in(Language::Korean, &front, &lines.again, false, LONG).await, expected);
  }
}

#[tokio::test]
async fn letters_left_in_an_answer_are_asked_once_more_and_a_second_answer_of_another_value_is_not_used() {
  let lines = korean().figures;

  for (second, expected) in [(&lines.kept, &lines.kept), (&lines.other_value, &lines.latin)] {
    let scratch = Scratch::new().await;
    let front = front_reading_two_ways(&scratch, &[&lines.latin, second]).await;

    assert_eq!(&said_in(Language::Korean, &front, &lines.twice, false, LONG).await, expected);
    assert_eq!(front.standing.agency.narrated.lock().unwrap().len(), 2);
  }
}

#[tokio::test]
async fn a_figure_an_answer_garbles_leaves_the_text_as_written() {
  let lines = korean().figures;
  let scratch = Scratch::new().await;
  let front = front(&scratch, &[&lines.garbled, &lines.garbled]).await;

  assert_eq!(said_in(Language::Korean, &front, &lines.numbered, false, LONG).await, lines.numbered);
  assert_eq!(front.standing.agency.narrated.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn hangul_left_as_written_and_the_word_of_an_item_number_ask_nothing_more() {
  let lines = korean();
  let scratch = Scratch::new().await;
  let front = front(&scratch, &[&lines.answer]).await;

  *front.standing.voice.unread.lock().unwrap() = lines.left;

  assert_eq!(said_in(Language::Korean, &front, &lines.written, false, LONG).await, lines.answer);

  let asked = front.standing.agency.narrated.lock().unwrap().clone();

  assert_eq!(asked.len(), 1);
  assert_eq!(asked[0].note, plain());
}

#[tokio::test]
async fn words_already_said_aloud_are_asked_of_the_narrator_only_where_some_are_unread() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["It is 24 gigabytes."]).await;

  assert_eq!(said(&front, "It is done.", true, LONG).await, "It is done.");
  assert!(front.standing.agency.narrated.lock().unwrap().is_empty());

  *front.standing.voice.unread.lock().unwrap() = vec!["24GB".to_owned()];

  assert_eq!(said(&front, "It is 24GB.", true, LONG).await, "It is 24 gigabytes.");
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

// With no language held, an answer must stand in the writing its text is in; names in Latin letters do not count.
#[tokio::test]
async fn an_unread_word_of_a_line_in_any_writing_is_taken_in_that_writing_alone() {
  let said: toml::Table =
    include_str!("../fixtures/line-languages.toml").parse().expect("the fixture is TOML");
  let line_of = |key: &str| said[key].as_str().expect("words");

  for (line, answer, foreign) in [
    (line_of("unread"), line_of("worded"), "The new GPU server is on."),
    (line_of("japanese_unread"), line_of("japanese_worded"), line_of("russian_other")),
    (line_of("russian_unread"), line_of("russian_worded"), line_of("other")),
  ] {
    for (narrated, expected) in [(answer, answer), (foreign, line)] {
      let scratch = Scratch::new().await;
      let front = front(&scratch, &[narrated, narrated]).await;

      front.standing.voice.unread.lock().unwrap().push("GPU".to_owned());

      let receiver = &front.standing.receiver;
      let engine: &dyn SpeechEngine = front.standing.voice.as_ref();
      let unsaid = Unsaid {
        agent: AGENT,
        chat_id: None,
        text: line,
        language: None,
        said: None,
        spoken: true,
        voice: "voice-a",
      };
      let draft = Draft::default();

      worded(receiver, engine, unsaid, &draft).await;

      assert_eq!(draft.text().as_deref(), Some(expected), "{line} answered {narrated}");
    }
  }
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
async fn only_figures_of_code_and_paths_may_go_and_a_fraction_keeps_its_zeros() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &[]).await;

  for (written, answer, stands) in [
    ("- v2.4.1 keeps 40GB of logs.", "The new build keeps forty gigabytes of logs.", false),
    ("- It copies at 40MB/s.", "It copies fast.", false),
    ("- It runs on A100/H100.", "It runs on both cards.", false),
    (
      "Run `make step3` over src/v2/a.rs\n\n```\nretry 5\n```",
      "Run the build over the source.",
      true,
    ),
    ("- v1.02 is out.", "Version 1.02 is out.", true),
    ("- It took 1.05 seconds.", "It took 1.5 seconds.", false),
  ] {
    front
      .standing
      .agency
      .narrations
      .lock()
      .unwrap()
      .extend([answer.to_owned(), answer.to_owned()]);

    let expected = if stands { answer } else { written };
    let before = front.standing.agency.narrated.lock().unwrap().len();

    assert_eq!(said(&front, written, false, LONG).await, expected, "{written}");
    assert!(front.standing.agency.narrated.lock().unwrap().len() > before, "{written}");
    front.standing.agency.narrations.lock().unwrap().clear();
  }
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
  assert_eq!(asked[0].note, plain());
}

#[tokio::test]
async fn an_item_number_written_another_way_is_asked_once_more_and_its_answer_still_said() {
  const LINE: &str = "# Task#12 is done.";
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["Task 12 is done.", "Task#12 is now done.", "Task 12 is done."]).await;

  assert_eq!(said(&front, LINE, false, LONG).await, "Task#12 is now done.");
  assert!(front.standing.agency.narrated.lock().unwrap()[1].note.contains("Task#12"));
  assert_eq!(said(&front, LINE, false, LONG).await, "Task 12 is done.");
}

#[tokio::test]
async fn an_answer_that_changes_how_the_text_speaks_is_asked_once_more_and_then_not_used() {
  for line in korean().speech {
    let scratch = Scratch::new().await;
    let front = front(&scratch, &[&line.answer, &line.answer]).await;
    let note = if line.written_closes[0].polite {
      &VOICE_BRIEFING.polite_note
    } else {
      &VOICE_BRIEFING.casual_note
    };

    front
      .standing
      .voice
      .closings
      .lock()
      .unwrap()
      .extend([(line.written.clone(), line.written_closes), (line.answer.clone(), line.answer_closes)]);

    let said = said_in(Language::Korean, &front, &line.written, false, LONG).await;
    let asked = front.standing.agency.narrated.lock().unwrap().clone();
    let (expected, askings) = if line.stands { (&line.answer, 1) } else { (&line.written, 2) };

    assert_eq!((&said, asked.len()), (expected, askings), "{}", line.answer);
    assert!(asked[0].note.contains(note), "{}", asked[0].note);
  }
}

#[tokio::test]
async fn a_plain_line_is_said_as_written_without_the_narrator_and_markup_or_an_unread_word_asks_it() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &[]).await;
  let asked = || front.standing.agency.narrated.lock().unwrap().len();

  *front.standing.voice.unread.lock().unwrap() = vec!["nightly".to_owned()];

  let plain = "The **backup** finished.\n\nNothing else changed.";

  assert_eq!(said(&front, plain, false, LONG).await, plain);
  assert_eq!(asked(), 0);

  for written in ["- done", "# Done", "Run `make`.", "See https://example.test/7", "The nightly is done."] {
    let before = asked();

    said(&front, written, false, LONG).await;

    assert_eq!(asked(), before + 1, "{written}");
  }
}

#[tokio::test]
async fn a_text_stopped_waiting_for_holds_the_parts_already_worded() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["The first part, said."]).await;
  let written = format!("# One\n\n{}\n\n# Two\n\n{}", "alpha ".repeat(150), "bravo ".repeat(150));

  *front.standing.agency.narrator_stuck_on.lock().unwrap() = Some("bravo".to_owned());

  let said = said(&front, &written, false, Duration::from_secs(2)).await;

  assert!(said.starts_with("The first part, said.") && said.ends_with("bravo "), "{said}");
}

#[tokio::test]
async fn a_part_with_no_sentence_of_its_own_is_held_to_the_whole_text_s_level() {
  let line = korean().speech.remove(0);
  let scratch = Scratch::new().await;
  let front = front(&scratch, &[&line.answer, &line.answer]).await;
  let written = format!("{}\n\n{WRITTEN}", "alpha ".repeat(198));

  front
    .standing
    .voice
    .closings
    .lock()
    .unwrap()
    .extend([(written.clone(), line.written_closes), (line.answer.clone(), line.answer_closes)]);

  assert_eq!(said_in(Language::Korean, &front, &written, false, LONG).await, written);

  let asked = front.standing.agency.narrated.lock().unwrap().clone();

  assert_eq!(asked.len(), 2);
  assert_eq!(asked[0].text, WRITTEN);
}

// Two two-way words under made-up readings, in a text of no language the receiver knows.
const TWO_WAYS: &str = "Zed 4qa and 7qa, 4qa.";

fn reading_made_up_two_ways(front: &Front, listed: &[&str]) {
  let voice = &front.standing.voice;

  *voice.unread.lock().unwrap() = listed.iter().map(|one| (*one).to_owned()).collect();
  voice.readings.lock().unwrap().extend([
    ("4qa".to_owned(), vec!["foru".to_owned(), "vieru".to_owned()]),
    ("7qa".to_owned(), vec!["sevu".to_owned(), "siebu".to_owned()]),
  ]);
}

fn picking(front: &Front, answers: &[&str]) {
  front
    .standing
    .agency
    .picks
    .lock()
    .unwrap()
    .extend(answers.iter().map(|one| (*one).to_owned()));
}

fn asked_to_pick(front: &Front) -> Vec<String> {
  front
    .standing
    .agency
    .picked
    .lock()
    .unwrap()
    .iter()
    .map(|one| one.note.clone())
    .collect()
}

#[tokio::test]
async fn words_read_two_ways_each_take_their_own_pick_with_one_asking_and_no_narration() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &[]).await;

  reading_made_up_two_ways(&front, &["4qa", "7qa", "4qa"]);
  picking(&front, &["3. 4qa vieru\n1. foru\n2 siebu"]);

  assert_eq!(said(&front, TWO_WAYS, false, LONG).await, "Zed foru and siebu, vieru.");
  assert!(front.standing.agency.narrated.lock().unwrap().is_empty());

  let asked = asked_to_pick(&front);

  assert_eq!(asked.len(), 1);
  assert!(asked[0].contains("1. 4qa: foru / vieru\n2. 7qa: sevu / siebu\n3. 4qa:"), "{}", asked[0]);
}

#[tokio::test]
async fn only_the_word_given_no_listed_reading_is_asked_again_and_it_stays_open_without_one() {
  for (second, expected) in [("2. sevu", "Zed foru and sevu, foru."), ("2. seven", OPEN)] {
    let scratch = Scratch::new().await;
    let front = front(&scratch, &[]).await;

    reading_made_up_two_ways(&front, &["4qa", "7qa", "4qa"]);
    picking(&front, &["1. foru\n2. seven\n3. foru", second]);

    assert_eq!(said(&front, TWO_WAYS, false, LONG).await, expected);

    let asked = asked_to_pick(&front);

    assert_eq!(asked.len(), 2);
    assert!(asked[1].contains("2. 7qa") && !asked[1].contains("4qa"), "{}", asked[1]);
  }
}

#[tokio::test]
async fn a_word_is_placed_where_the_engine_reads_it_two_ways_and_nowhere_longer() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &[]).await;

  reading_made_up_two_ways(&front, &["4qa"]);
  picking(&front, &["1. foru"]);

  let written = "14qa 4qa.\n\n```\n4qa\n```";

  assert_eq!(said(&front, written, true, LONG).await, "14qa foru.\n\n```\n4qa\n```");
}

#[tokio::test]
async fn a_narration_that_comes_late_leaves_the_written_text_with_its_picks() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["Too late."]).await;

  reading_made_up_two_ways(&front, &["4qa"]);
  picking(&front, &["1. vieru"]);
  front.standing.agency.narrator_held.send_replace(true);

  assert_eq!(said(&front, "- 4qa done", false, Duration::from_secs(1)).await, "- vieru done");
}

#[tokio::test]
async fn an_answer_s_own_two_way_words_take_the_written_word_s_pick_else_the_written_text_is_said() {
  // One pick for every word of the figure; differing picks go place by place where the counts agree.
  for (listed, answer, picks, expected) in [
    (&["4qa", "4qx"][..], "Now 4qx.", "1. vieru", "Now vieru."),
    (&["4qa", "4qa", "4qx"][..], "Now 4qx.", "1. vieru\n2. foru", "- vieru, foru"),
    (
      &["4qa", "4qa", "4qx", "4qx"][..],
      "Now 4qx, 4qx.",
      "1. vieru\n2. foru",
      "Now vieru, foru.",
    ),
  ] {
    let scratch = Scratch::new().await;
    let front = front(&scratch, &[answer]).await;
    let written = if listed.len() == 2 { "- 4qa" } else { "- 4qa, 4qa" };

    reading_made_up_two_ways(&front, listed);
    front
      .standing
      .voice
      .readings
      .lock()
      .unwrap()
      .insert("4qx".to_owned(), vec!["foru".to_owned(), "vieru".to_owned()]);
    picking(&front, &[picks]);

    assert_eq!(said(&front, written, false, LONG).await, expected);
  }
}

#[tokio::test]
async fn an_answer_may_go_on_from_a_reading_otherwise_than_the_written_word_does() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &["foruzo done"]).await;
  let voice = &front.standing.voice;

  *voice.unread.lock().unwrap() = vec!["4qa".to_owned()];
  voice
    .readings
    .lock()
    .unwrap()
    .insert("4qa".to_owned(), vec!["foruxa".to_owned(), "vieruxa".to_owned()]);

  assert_eq!(said(&front, "- 4qa done", false, LONG).await, "foruzo done");
}

#[tokio::test]
async fn a_word_parted_by_emphasis_marks_is_placed_and_picked() {
  let scratch = Scratch::new().await;
  let front = front(&scratch, &[]).await;

  reading_made_up_two_ways(&front, &["4qa"]);
  picking(&front, &["1. vieru"]);

  assert_eq!(said(&front, "Zed **4**qa.", false, LONG).await, "Zed vieru.");
}
