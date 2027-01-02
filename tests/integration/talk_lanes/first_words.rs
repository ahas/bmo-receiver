//! The first words of a talk's answer: asked as a part ends, said at once and handed to the talk's session.

use receiver_ports::agency::{FirstWords, FirstWordsAsk};
use receiver_ports::http::PortFailure;

use super::*;

// A bound no test waits out, and one already past but for the policy's slack.
const AMPLE: Duration = Duration::from_secs(600);
const PAST: Duration = Duration::ZERO;

const WORDS: &str = "The bench, then.";
const ASKED: &str = "Said aloud for you";

// A talk in the agent's own voice whose first words are waited for `within`, its session opened.
async fn asking(within: Duration) -> Talking {
  asking_as(answering(), speaking(), within).await
}

async fn asking_as(session: StandInSession, settings: Value, within: Duration) -> Talking {
  let talk =
    talking_as(session, settings, HELD, HELD, |receiver| receiver.asking_first_words(Some(within))).await;

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();
  // The opening send may be over before it is looked at, so its words are waited for.
  let body = json!({ "account": OWNERS_ACCOUNT, "name": "Someone", "since": 0, "tellsSounded": true });
  let (status, answer) = post(&talk.front, &format!("/rooms/{ROOM}/live-talks"), body).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  talk.reaches(OPENS).await;
  talk.rests().await;

  talk
}

fn words(text: &str) -> Result<FirstWords, PortFailure> {
  Ok(FirstWords {
    text: Some(text.to_owned()),
    why: None,
  })
}

fn no_route() -> Result<FirstWords, PortFailure> {
  Err(PortFailure::Answered {
    url: "sessions/first-words".into(),
    status: 404,
    answer: None,
  })
}

impl Talking {
  fn answered_with(&self, answer: Result<FirstWords, PortFailure>) {
    self.front.standing.agency.first_answers.lock().unwrap().push_back(answer);
  }

  fn hold_first_words(&self) -> Arc<Notify> {
    let held = Arc::new(Notify::new());

    *self.front.standing.agency.held_first_words.lock().unwrap() = Some(held.clone());
    held
  }

  // The asks that waited on words, the one standing the program apart.
  fn asks(&self) -> Vec<(String, FirstWordsAsk)> {
    let asks = self.front.standing.agency.first_asks.lock().unwrap().clone();

    asks.into_iter().filter(|(_, ask)| ask.within_ms > 0).collect()
  }

  // The line is written after the part's post is answered.
  async fn comes_aloud(&self, words: &str) -> i64 {
    let came = async {
      loop {
        if let Some(line) = self.aloud(words).await {
          return line;
        }

        tokio::time::sleep(Duration::from_millis(5)).await;
      }
    };

    tokio::time::timeout(Duration::from_secs(20), came).await.expect(words)
  }

  async fn agent_lines(&self) -> i64 {
    let counted = Statement::from_sql_and_values(
      DbBackend::Postgres,
      r#"SELECT COUNT(*) AS "n" FROM "messages" WHERE "chat_id" = $1 AND "agent_name" = $2"#,
      [ROOM.into(), AGENT.into()],
    );

    self.scratch.db().query_one(counted).await.unwrap().unwrap().try_get("", "n").unwrap()
  }
}

// A part surely heard in `language`, answered and over, the program having nothing to say first.
async fn says_in(talk: &Talking, text: &str, language: &str) {
  let heard = json!({ "type": "part", "id": numbered(), "text": text, "from": 0, "to": 33_600, "more": false, "timings": {}, "speaker": null, "language": language, "languageSure": true });

  talk.answered_with(words("None."));
  talk.says(heard, 0).await;
  talk.reaches(text).await;
  talk.rests().await;
}

// The language the latest ask names.
fn named(talk: &Talking) -> String {
  let asks = talk.asks();
  let prompt = &asks.last().expect("an ask").1.prompt;

  prompt.lines().next().unwrap().trim_start_matches("The talk's language: ").to_owned()
}

#[tokio::test]
async fn first_words_are_asked_in_the_language_the_talk_s_session_last_named() {
  let session = answering().answering(&["language: de", "Answered.", "language: fr", "language: zzzz"]);
  let talk = asking_as(session, speaking(), AMPLE).await;

  assert_eq!(talk.agent_lines().await, 0, "the line alone is no words of the talk");

  says_in(&talk, "oh la la", "fr").await;
  assert_eq!(named(&talk), "de", "a phrase heard in another leaves it");

  says_in(&talk, "on continue en francais", "fr").await;
  assert_eq!(named(&talk), "de", "a round with no line keeps it");

  says_in(&talk, "et le banc", "fr").await;
  assert_eq!(named(&talk), "fr", "the session named another");

  restarted(&talk).await;
  talk.open().await;
  says_in(&talk, "und die Bank", "de").await;
  assert_eq!(named(&talk), "fr", "neither a code that is none nor a restart loses it");
}

#[tokio::test]
async fn the_agent_s_voice_language_goes_before_the_session_s() {
  let mut settings = speaking();

  settings["voiceLanguage"] = json!("ja");

  let talk = asking_as(answering().answering(&["language: de"]), settings, AMPLE).await;

  says_in(&talk, "oh la la", "fr").await;

  assert_eq!(named(&talk), "ja");
}

#[tokio::test]
async fn first_words_before_any_language_is_named_go_by_the_latest_lines() {
  let talk = asking(AMPLE).await;

  says_in(&talk, "oh la la", "fr").await;

  assert_eq!(named(&talk), CHAT_ROUND.live_lane.first_words_language);
}

#[tokio::test]
async fn first_words_are_said_once_and_the_session_goes_on_from_them() {
  let talk = asking(AMPLE).await;
  let stood: Vec<u64> = talk
    .front
    .standing
    .agency
    .first_asks
    .lock()
    .unwrap()
    .iter()
    .map(|(_, ask)| ask.within_ms)
    .collect();

  assert_eq!(stood, [0], "the program is stood as the talk's session starts");

  talk.answered_with(words(WORDS));
  talk.part(1, "where is the bench").await;
  talk.reaches(ASKED).await;
  talk.rests().await;

  let asks = talk.asks();

  assert_eq!(asks.len(), 1);
  assert_eq!(asks[0].0, LIVE);
  assert!(asks[0].1.prompt.contains("where is the bench"), "{}", asks[0].1.prompt);
  assert!(!asks[0].1.prompt.contains(&CHAT_ROUND.live_lane.first_words_misheard));
  assert_eq!(talk.handed(WORDS), [LIVE]);
  assert!(talk.handed(&CHAT_ROUND.live_lane.answer_first).is_empty());
  // A session that adds nothing leaves the one sentence as the whole answer.
  assert_eq!(talk.agent_lines().await, 1);

  let line = talk.aloud(WORDS).await.expect("the first words in the room");
  let first = talk.sounded(line, 0, 0).await;

  // The ask stands where a run would.
  assert!(first["stages"]["thinkingMs"].is_i64(), "{first}");
  adds_up(&first["stages"], first["stages"]["totalMs"].as_i64().unwrap());
}

#[tokio::test]
async fn first_words_for_words_that_may_be_written_wrong_are_asked_not_to_answer_them() {
  let talk = asking(AMPLE).await;
  let heard = json!({ "type": "part", "id": numbered(), "text": "la porte du jardin", "from": 0, "to": 33_600, "more": false, "timings": {}, "speaker": null, "language": "fr", "languageClear": false });

  talk.answered_with(words(WORDS));
  talk.says(heard, 0).await;
  talk.reaches(ASKED).await;
  talk.rests().await;

  let asks = talk.asks();
  let prompt = &asks.last().expect("an ask").1.prompt;

  assert!(prompt.ends_with(&CHAT_ROUND.live_lane.first_words_misheard), "{prompt}");
  assert_eq!(talk.handed(WORDS), [LIVE]);
}

#[tokio::test]
async fn parts_handed_over_in_one_send_carry_each_their_first_words_in_order() {
  let talk = asking(AMPLE).await;

  // A working send that takes no push, so what is said meanwhile goes on together.
  *talk.front.standing.agency.saying.lock().unwrap() = Some(Said::Refused);
  talk.session.hold_next();
  talk.part(1, "what is the time").await;
  talk.reaches("what is the time").await;

  talk.answered_with(words(WORDS));
  talk.answered_with(words("The chart, then."));
  talk.part(2, "where is the bench").await;

  let first = talk.comes_aloud(WORDS).await;

  // A line still unheard would be held by the next part, and nothing new is asked over held lines.
  talk.sounded(first, 0, 0).await;
  talk.part(3, "and the chart").await;

  talk.comes_aloud("The chart, then.").await;
  talk.session.let_go();

  let both = format!("\"{WORDS} The chart, then.\"");

  until(&both, || talk.session.prompts().iter().any(|prompt| prompt.contains(&both))).await;
  talk.rests().await;

  let sent = talk.session.prompts();
  let carried = sent.iter().find(|prompt| prompt.contains(&both)).unwrap();

  assert!(carried.contains("where is the bench") && carried.contains("and the chart"), "{carried}");
}

#[tokio::test]
async fn the_answer_after_the_first_words_is_timed_apart() {
  let talk = asking(AMPLE).await;

  talk.answered_with(words(WORDS));
  talk.session.hold_next();
  talk.part(1, "where is the bench").await;
  talk.reaches(ASKED).await;

  let first = talk.aloud(WORDS).await.expect("the first words in the room");

  assert!(talk.sounded(first, 0, 0).await["stages"].is_object());

  talk.sends(LIVE, "speak", "It stands by the door.").await;

  let rest = talk.aloud("It stands by the door.").await.expect("the rest of the answer");

  let rest = talk.sounded(rest, 0, 0).await;

  adds_up(&rest["stages"], rest["stages"]["totalMs"].as_i64().unwrap());
  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn first_words_newer_words_or_the_talk_s_end_overtook_are_not_said() {
  let talk = asking(AMPLE).await;
  let held = talk.hold_first_words();

  talk.answered_with(words("Overtaken."));
  talk.answered_with(words("Too late to say."));
  talk.part(1, "where is the bench").await;
  until("the first ask", || talk.asks().len() == 1).await;
  talk.part(2, "no, the chart").await;
  until("the second ask", || talk.asks().len() == 2).await;
  held.notify_one();
  // The first part's send goes once its ask has ended.
  talk.reaches("where is the bench").await;
  talk.close().await;
  held.notify_one();
  talk.rests().await;

  assert_eq!(talk.aloud("Overtaken.").await, None);
  assert_eq!(talk.aloud("Too late to say.").await, None);
}

#[tokio::test]
async fn words_past_the_wait_are_not_said_and_the_part_is_answered_as_without_them() {
  let talk = asking(PAST).await;
  let held = talk.hold_first_words();

  talk.answered_with(words(WORDS));
  talk.part(1, "where is the bench").await;
  talk.reaches(&CHAT_ROUND.live_lane.answer_first).await;
  held.notify_one();
  talk.rests().await;

  assert_eq!(talk.aloud(WORDS).await, None);
  assert!(talk.handed(ASKED).is_empty());
}

#[tokio::test]
async fn two_asks_in_a_row_that_failed_end_the_asking_for_the_talk() {
  let talk = asking(AMPLE).await;

  talk.answered_with(no_route());
  talk.answered_with(no_route());

  for (id, said) in [(1, "where is the bench"), (2, "and the chart"), (3, "and the door")] {
    talk.part(id, said).await;
    talk.reaches(said).await;
    talk.rests().await;
  }

  assert_eq!(talk.asks().len(), 2);
  assert!(talk.handed(ASKED).is_empty());
  assert!(!talk.handed(&CHAT_ROUND.live_lane.answer_first).is_empty());
}

#[tokio::test]
async fn a_program_with_nothing_to_say_leaves_the_part_to_its_session() {
  for nothing in ["None.", "..."] {
    let talk = asking(AMPLE).await;

    talk.answered_with(words(nothing));
    talk.part(1, "where is the bench").await;
    talk.reaches(&CHAT_ROUND.live_lane.answer_first).await;
    talk.rests().await;

    assert_eq!(talk.agent_lines().await, 0, "{nothing}");
  }
}

#[tokio::test]
async fn the_quiet_after_an_unfinished_part_says_first_words_without_holding_new_ones_up() {
  let talk = asking(AMPLE).await;
  let held = talk.hold_first_words();

  talk.answered_with(words("Overtaken."));
  talk.answered_with(words(WORDS));

  let first = talk.unfinished("the thing is").await;

  talk.reaches("the thing is").await;
  assert!(talk.quiet(first).await);
  until("the first ask", || talk.asks().len() == 1).await;

  // Taken while the ask is out.
  let second = talk.unfinished("no, mine").await;

  held.notify_one();
  talk.reaches("no, mine").await;
  assert!(talk.quiet(second).await);
  until("the second ask", || talk.asks().len() == 2).await;
  held.notify_one();

  let told = format!("since message {second}");

  talk.reaches(&told).await;
  talk.rests().await;

  assert!(talk.handed(&format!("since message {first}")).is_empty());
  assert_eq!(talk.handed(WORDS), [LIVE]);
  assert_eq!(talk.aloud("Overtaken.").await, None);
}

#[tokio::test]
async fn bare_agreement_after_a_part_still_tells_the_session_once_he_is_quiet() {
  let talk = asking(AMPLE).await;

  talk.unfinished("the thing is").await;
  talk.reaches("the thing is").await;

  let bare = talk.unfinished("uh-huh").await;
  let told = format!("since message {bare}");

  assert!(talk.quiet(bare).await);
  talk.reaches(&told).await;
  talk.rests().await;

  assert!(talk.asks().is_empty());
}

#[tokio::test]
async fn first_words_are_not_said_over_him_speaking_again_after_the_quiet() {
  let talk = asking(AMPLE).await;
  let held = talk.hold_first_words();

  talk.answered_with(words(WORDS));

  let part = talk.unfinished("the thing is").await;

  talk.reaches("the thing is").await;

  // Begun before the quiet was told, and not handed on yet.
  let floor = talk.front.receiver().live_talks().talk_in(ROOM, AGENT).unwrap();

  floor.floor.hearing(now_ms() - 1);
  assert!(talk.quiet(part).await);
  until("the ask", || talk.asks().len() == 1).await;
  held.notify_one();
  talk.reaches(&format!("since message {part}")).await;
  talk.rests().await;

  assert_eq!(talk.aloud(WORDS).await, None);
}
