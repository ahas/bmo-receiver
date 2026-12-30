//! The look back over a live talk (docs/messages.md, 「Looking back over a talk」): what it is found by, when the
//! supervisor is asked, and that no talk meets it.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};

use bmo_receiver::chat::instructions::{self, Queued};
use bmo_receiver::chat::live::{self, Part, Talk};
use bmo_receiver::chat::talk_floor::Floor;
use bmo_receiver::chat::talk_review::findings::{self, Review};
use bmo_receiver::chat::talk_review::{self, Kind, Trace, due};
use bmo_receiver::events::Events;
use bmo_receiver::now_ms;
use bmo_receiver::receiver::{Inbound, rows};
use bmo_receiver::roads::providers::SaidBy;
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::talk_review::TALK_REVIEW;
use receiver_ports::agency::Said;

use crate::integration::common::helpers::{said_in, until};
use crate::integration::common::units::{AGENT, OWNERS_ACCOUNT};
use crate::integration::talk_lanes::{
  HELD, LIVE, MAIN, ROOM, Talking, WORK, answering, talking, talking_with, thinking,
};

fn reviewing() -> Value {
  json!({ "liveReview": true })
}

// A moment long enough after now that no talk let go by then still counts.
fn later() -> i64 {
  now_ms() + TALK_REVIEW.after_ms + 1_000
}

async fn heard(talk: &Talking, id: i64, at: i64, text: &str) {
  let message = Inbound {
    sent_at: at,
    ..said_in(ROOM, id, text)
  };

  rows::save_message(talk.scratch.db(), &message, None, None).await.unwrap();
}

async fn part(talk: &Talking, id: i64, ended: i64) {
  let db = talk.scratch.db();
  let part = Part {
    talk: "a-talk".into(),
    ended_at: Some(ended),
    ..Default::default()
  };

  heard(talk, id, ended, "an invented question").await;
  live::keep_part(db, ROOM, id, &part).await.unwrap();
}

async fn said(talk: &Talking, id: i64, at: i64) {
  let db = talk.scratch.db();

  heard(talk, id, at, "an invented answer").await;
  live::keep_said(db, ROOM, id, at, &json!({ "spokeAt": at })).await.unwrap();
}

#[tokio::test]
async fn late_and_missing_answers_and_a_changed_voice_are_counted() {
  let talk = talking(answering(), reviewing(), HELD, HELD).await;
  let late = TALK_REVIEW.late_ms;

  part(&talk, 1, 1_000).await;
  part(&talk, 2, 2_000).await;
  said(&talk, 3, 3_000).await;
  part(&talk, 4, 10_000).await;
  said(&talk, 5, 11_000 + late).await;
  part(&talk, 6, 20_000 + late).await;
  heard(&talk, 7, 20_500 + late, "an answer outdated unheard").await;
  live::keep_taken_back(talk.scratch.db(), ROOM, &[7]).await.unwrap();

  let taken_back = Trace {
    room: ROOM,
    talk: "a-talk",
    line: Some(7),
    kind: Kind::TakenBack,
    code: "outdated",
    numbers: &[],
  };

  talk_review::trace(talk.scratch.db(), taken_back).await;

  for (code, numbers) in [("own", &[][..]), ("service", &[("service", 3)][..])] {
    let voice = Trace {
      room: ROOM,
      talk: "a-talk",
      line: Some(3),
      kind: Kind::Voice,
      code,
      numbers,
    };

    talk_review::trace(talk.scratch.db(), voice).await;
  }

  let review = Review {
    talk: "a-talk".into(),
    room: ROOM,
    agent: AGENT.into(),
    account: OWNERS_ACCOUNT,
    first_line: None,
    opened_at: 0,
  };
  let found = findings::of(&talk.front.receiver(), &review).await.unwrap().expect("someone spoke");
  let facts = found.facts.join("\n");

  assert!(facts.contains("late answer: message 4 waited"), "{facts}");
  assert!(facts.contains("no answer: message 6"), "{facts}");
  assert!(facts.contains("the voice changed during the talk: own, service 3"), "{facts}");
  // Two parts said on and answered once are one thing answered.
  assert!(!facts.contains("message 1") && !facts.contains("message 2"), "{facts}");
  assert!(facts.contains("taken back before it was heard: message 7"), "{facts}");
  assert_eq!(found.lines.len(), 7, "{:?}", found.lines);
  assert!(found.lines[6].contains("an answer outdated unheard"), "{:?}", found.lines);
  assert!(TALK_REVIEW.after_ms > CHAT_ROUND.live_lane.grace_ms as i64);
}

async fn asked(talk: &Talking) -> Vec<String> {
  talk
    .scratch
    .texts(r#"SELECT "text" FROM "instructions" WHERE "publisher" = 'talk-review' ORDER BY "id""#)
    .await
}

async fn spoken(talk: &Talking) {
  talk.open().await;
  talk.part(1, "a word said aloud").await;
  talk.reaches("a word said aloud").await;
  talk.rests().await;
  talk.close().await;
}

async fn look(talk: &Talking, now: i64) {
  due::pass(&talk.front.receiver(), now).await.unwrap();
}

#[tokio::test]
async fn with_the_switch_off_a_talk_is_closed_and_nothing_is_asked() {
  let talk = talking(answering(), json!({}), HELD, HELD).await;

  spoken(&talk).await;
  look(&talk, later()).await;

  assert!(asked(&talk).await.is_empty());
  assert_eq!(
    talk
      .scratch
      .texts(r#"SELECT "talk" FROM "live_talk_reviews" WHERE "done_at" IS NULL"#)
      .await,
    Vec::<String>::new()
  );
}

#[tokio::test]
async fn a_talk_waits_while_the_switch_cannot_be_read_and_is_asked_about_once_it_can() {
  let talk = talking(answering(), reviewing(), HELD, HELD).await;
  let unread = &talk.front.standing.agency.unread;

  spoken(&talk).await;
  *unread.lock().unwrap() = true;
  assert!(due::pass(&talk.front.receiver(), later()).await.is_err());
  assert!(asked(&talk).await.is_empty());

  *unread.lock().unwrap() = false;
  look(&talk, later()).await;
  look(&talk, later()).await;

  assert_eq!(asked(&talk).await.len(), 1);
}

#[tokio::test]
async fn a_talk_the_working_session_answered_is_asked_about_once_after_every_talk_is_over() {
  let talk = talking(answering(), reviewing(), HELD, HELD).await;

  spoken(&talk).await;
  look(&talk, now_ms()).await;
  assert!(asked(&talk).await.is_empty(), "asked before the talk had been over for long enough");

  let other = Talk {
    key: String::new(),
    room: WORK,
    account: OWNERS_ACCOUNT,
    supervisor: AGENT.into(),
    sender_id: OWNERS_ACCOUNT,
    name: "tester".into(),
    said_by: SaidBy::Room,
    called: vec![],
    heard_last: None,
    order: Default::default(),
    floor: Floor::new(false),
  };

  let receiver = talk.front.receiver();
  let name = receiver.live_talks().open(1, other).name;
  let standing = later();

  receiver.live_talks().renew(WORK, 1, OWNERS_ACCOUNT, standing);
  receiver.live_talks().said(&name, standing);
  look(&talk, standing).await;
  assert!(asked(&talk).await.is_empty(), "asked while another room's talk stands");

  let unheard = standing + CHAT_ROUND.live_lane.lease_ms as i64 + TALK_REVIEW.after_ms + 1_000;

  look(&talk, unheard).await;
  assert_eq!(asked(&talk).await.len(), 1);

  // As a process that stopped between the asking and its mark finds the row again.
  talk.scratch.run(r#"UPDATE "live_talk_reviews" SET "done_at" = NULL"#, vec![]).await;
  look(&talk, unheard).await;

  let rows = asked(&talk).await;

  assert_eq!(rows.len(), 1, "{rows:?}");
  assert!(rows[0].contains("a word said aloud"), "{rows:?}");
  assert!(!rows[0].lines().next().unwrap().contains("a word said aloud"), "{rows:?}");
}

#[tokio::test]
async fn a_talk_answered_apart_is_asked_about_once_its_lane_is_given_up() {
  let settings = json!({ "liveAnswer": "separate", "liveReview": true });
  let talk = talking(answering(), settings, Duration::from_millis(100), HELD).await;

  spoken(&talk).await;
  until("the lane given up", || talk.front.receiver().talk_lanes().awaited_rooms().is_empty()).await;
  talk.rests().await;
  look(&talk, later()).await;
  look(&talk, later()).await;

  assert_eq!(asked(&talk).await.len(), 1);
}

async fn queued(talk: &Talking, publisher: &str, text: &str) {
  let row = Queued {
    publisher: Some(publisher),
    ..Default::default()
  };

  instructions::queue(talk.scratch.db(), MAIN, ROOM, text, &row).await.unwrap();
}

async fn delivered_at(talk: &Talking, now: i64) {
  instructions::deliver_pending(&talk.front.receiver(), &talk.runner, &mut 0, now, 0)
    .await
    .unwrap();
}

fn sent(talk: &Talking, words: &str) -> usize {
  talk.session.prompts().iter().filter(|prompt| prompt.contains(words)).count()
}

async fn row(talk: &Talking, words: &str) -> String {
  let state = format!(
    r#"SELECT CASE WHEN "let_go" IS NOT NULL THEN "let_go" WHEN "delivered_at" IS NOT NULL THEN 'delivered'
       WHEN "handed_at" IS NOT NULL THEN 'handed' ELSE 'pending' END FROM "instructions" WHERE "text" = '{words}'"#
  );

  talk.scratch.texts(&state).await.concat()
}

#[tokio::test]
async fn a_review_a_restart_gave_back_waits_until_no_talk_stands() {
  let talk = talking(answering(), reviewing(), HELD, HELD).await;

  queued(&talk, "talk-review", "look back over it").await;
  talk.scratch.run(r#"UPDATE "instructions" SET "restarts" = 1"#, vec![]).await;
  talk.open().await;
  delivered_at(&talk, later()).await;
  assert_eq!(row(&talk, "look back over it").await, "pending");

  talk.close().await;
  delivered_at(&talk, now_ms()).await;
  assert_eq!(row(&talk, "look back over it").await, "pending");

  delivered_at(&talk, later()).await;
  until("the review's send", || sent(&talk, "look back over it") == 1).await;
  talk.rests().await;
}

const REVIEW: &str = "look back over it";

fn interrupted(talk: &Talking) -> usize {
  talk.front.standing.agency.interrupts.lock().unwrap().len()
}

async fn failures(talk: &Talking, words: &str) -> i64 {
  talk
    .scratch
    .count(r#"SELECT "failures" FROM "instructions" WHERE "text" = $1"#, vec![words.into()])
    .await
}

async fn failure_orders(talk: &Talking) -> Vec<String> {
  talk
    .scratch
    .texts(r#"SELECT "text" FROM "instructions" WHERE "kind" LIKE 'failure-order%'"#)
    .await
}

// A review under way in the working session, its send held.
async fn reviewing_now(talk: &Talking) {
  queued(talk, "talk-review", REVIEW).await;
  delivered_at(talk, later()).await;
  until("the review's send", || talk.session.working()).await;
}

// A talk opened and looked at while the held round works, which then ends as answered.
async fn talked_beside(talk: &Talking) {
  talk.open().await;
  look(talk, now_ms()).await;
  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_talk_stops_a_review_under_way_which_goes_again_after_it_and_loses_nothing() {
  let talk = talking(answering().holding_sends(&[1]), reviewing(), HELD, HELD).await;

  reviewing_now(&talk).await;
  talk.open().await;
  until("the round stopped", || interrupted(&talk) > 0).await;
  talk.rests().await;
  talk.session.end_as(None);

  assert_eq!(row(&talk, REVIEW).await, "pending");
  assert_eq!(failures(&talk, REVIEW).await, 0);
  assert!(failure_orders(&talk).await.is_empty());
  delivered_at(&talk, later()).await;
  assert_eq!(row(&talk, REVIEW).await, "pending", "handed while the talk stands");

  talk.close().await;
  delivered_at(&talk, later()).await;
  until("the review again", || sent(&talk, REVIEW) == 2).await;
  talk.rests().await;

  assert_eq!(row(&talk, REVIEW).await, "delivered");
  assert_eq!(sent(&talk, REVIEW), 2);
}

// The review's round opened on `REVIEW` and what `beside` adds, both waiting while another room's round works, and
// its run named.
async fn opening_together(beside: &str) -> (Talking, i64) {
  let talk = talking(answering().holding_sends(&[1, 2]), reviewing(), HELD, HELD).await;
  let lane = talk.runner.of(AGENT);
  let other = {
    let lane = lane.clone();

    tokio::spawn(async move { lane.consolidate(MAIN, WORK).await })
  };

  until("the other room's send", || talk.session.working()).await;
  *talk.front.standing.agency.saying.lock().unwrap() = Some(Said::Refused);
  queued(&talk, "talk-review", REVIEW).await;

  let review = talk.scratch.count(r#"SELECT "id" FROM "instructions""#, vec![]).await;

  lane.instruct(ROOM, REVIEW.to_owned(), Some(review), None, Vec::new()).await;

  match beside {
    "a row" => {
      queued(&talk, "another", "a row beside it").await;

      let id = talk.scratch.count(r#"SELECT max("id") FROM "instructions""#, vec![]).await;

      lane.instruct(ROOM, "a row beside it".to_owned(), Some(id), None, Vec::new()).await;
    }
    words => talk.written(ROOM, 2, words).await,
  }

  talk.session.let_go();
  other.await.unwrap();
  until("the round's send", || sent(&talk, REVIEW) == 1).await;

  let named = r#"SELECT "session" FROM "instructions" WHERE "session" IS NOT NULL"#;

  let naming = async {
    while talk.scratch.texts(named).await.is_empty() {
      tokio::task::yield_now().await;
    }
  };

  tokio::time::timeout(Duration::from_secs(10), naming)
    .await
    .expect("the round's run named");

  (talk, review)
}

#[tokio::test]
async fn a_round_opened_on_a_review_and_other_work_is_not_stopped() {
  for beside in ["a row beside it", "words typed before it"] {
    let kind = if beside == "a row beside it" { "a row" } else { beside };
    let (talk, review) = opening_together(kind).await;

    assert_eq!(sent(&talk, beside), 1, "not in the send that holds the review");
    talk.runner.of(AGENT).stop_reviews(&[review].into());
    talk.session.let_go();
    talk.rests().await;

    assert_eq!(interrupted(&talk), 0, "{beside}");
  }
}

#[tokio::test]
async fn a_review_that_another_row_joined_goes_on_through_a_talk() {
  let talk = talking(answering().holding_sends(&[1]), reviewing(), HELD, HELD).await;

  reviewing_now(&talk).await;
  queued(&talk, "another", "a row that came later").await;
  delivered_at(&talk, later()).await;
  talk.reaches("a row that came later").await;
  talked_beside(&talk).await;

  assert_eq!(interrupted(&talk), 0);

  for words in [REVIEW, "a row that came later"] {
    assert_eq!(row(&talk, words).await, "delivered");
    assert_eq!(talk.handed(words).len(), 1);
  }
}

#[tokio::test]
async fn a_review_that_words_joined_goes_on_through_a_talk() {
  let talk = talking(answering().holding_sends(&[1]), reviewing(), HELD, HELD).await;

  reviewing_now(&talk).await;
  talk.written(ROOM, 2, "words typed meanwhile").await;
  talk.reaches("words typed meanwhile").await;
  talked_beside(&talk).await;

  assert_eq!(interrupted(&talk), 0);
  assert_eq!(row(&talk, REVIEW).await, "delivered");
}

#[tokio::test]
async fn a_review_that_joined_the_sessions_own_work_is_not_stopped() {
  let talk = talking(answering().holding_sends(&[1]), reviewing(), HELD, HELD).await;
  let lane = talk.runner.of(AGENT);
  let quiet = {
    let lane = lane.clone();

    tokio::spawn(async move { lane.consolidate(MAIN, ROOM).await })
  };

  until("the session's own send", || talk.session.working()).await;
  queued(&talk, "talk-review", REVIEW).await;

  let id = talk.scratch.count(r#"SELECT "id" FROM "instructions""#, vec![]).await;

  lane.instruct(ROOM, REVIEW.to_owned(), Some(id), None, Vec::new()).await;
  talk.reaches(REVIEW).await;
  lane.stop_reviews(&[id].into());
  talk.session.let_go();
  quiet.await.unwrap();
  talk.rests().await;

  assert_eq!(interrupted(&talk), 0);
}

#[tokio::test]
async fn words_a_stopped_review_had_been_told_are_answered_while_the_talk_stands() {
  let talk = talking(answering().holding_sends(&[1, 2]), reviewing(), HELD, HELD).await;

  talk.front.standing.agency.interrupt_lingers.store(true, Ordering::SeqCst);
  reviewing_now(&talk).await;
  talk.open().await;
  until("the stop asked", || interrupted(&talk) > 0).await;
  talk.written(ROOM, 2, "words typed meanwhile").await;
  talk.reaches("words typed meanwhile").await;
  talk
    .session
    .end_as(Some(json!({ "outcome": "failed", "reason": "the run was interrupted" })));
  talk.session.let_go();

  // No pass runs here: the room opens its own round on them, the held review being no row it waits for.
  until("the typed words again", || sent(&talk, "words typed meanwhile") == 1).await;
  talk.session.end_as(None);
  talk.session.let_go();
  talk.rests().await;
  assert_eq!(row(&talk, REVIEW).await, "pending");
}

#[tokio::test]
async fn a_second_stop_refused_leaves_the_first_one_a_talk_s() {
  let talk = talking(answering().holding_sends(&[1]), reviewing(), HELD, HELD).await;

  talk.front.standing.agency.interrupt_lingers.store(true, Ordering::SeqCst);
  reviewing_now(&talk).await;
  talk.open().await;
  until("the first stop", || interrupted(&talk) == 1).await;
  look(&talk, now_ms()).await;
  until("the second stop", || interrupted(&talk) == 2).await;

  talk
    .session
    .end_as(Some(json!({ "outcome": "failed", "reason": "the run was interrupted" })));
  talk.session.let_go();
  talk.rests().await;

  assert_eq!(row(&talk, REVIEW).await, "pending");
  assert!(failure_orders(&talk).await.is_empty());
}

// A talk's first words said while a round that was not stopped still works.
async fn first_words_beside_a_round(settings: Value) -> Talking {
  let talk = talking(answering().holding_sends(&[1]), settings, HELD, HELD).await;

  queued(&talk, "talk-review", REVIEW).await;
  queued(&talk, "another", "a row beside it").await;
  delivered_at(&talk, later()).await;
  until("the round's send", || talk.session.working()).await;
  talk.reaches("a row beside it").await;
  talk.open().await;
  look(&talk, now_ms()).await;
  talk.part(1, "an invented question").await;
  talk.reaches("an invented question").await;
  assert_eq!(row(&talk, "a row beside it").await, "handed", "the round had ended");

  talk
}

#[tokio::test]
async fn a_talks_first_words_go_at_once_into_the_working_session_s_round_that_goes_on() {
  let settings = json!({ "liveAnswer": "working", "liveReview": true });
  let talk = first_words_beside_a_round(settings).await;
  let agency = &talk.front.standing.agency;

  assert_eq!(agency.pushed_now.lock().unwrap().last(), Some(&true));
  talk.session.let_go();
  talk.rests().await;
  assert_eq!(interrupted(&talk), 0);
}

#[tokio::test]
async fn a_talks_own_session_takes_its_first_words_while_a_round_goes_on() {
  let settings = json!({ "liveAnswer": "separate", "liveReview": true });
  let talk = first_words_beside_a_round(settings).await;

  assert_eq!(talk.handed("an invented question"), [LIVE]);
  talk.session.let_go();
  until("the round's end", || !talk.session.working()).await;
  assert_eq!(interrupted(&talk), 0);
}

#[tokio::test]
async fn a_review_a_person_stopped_is_let_go_as_before() {
  let talk = talking(answering().holding_sends(&[1]), reviewing(), HELD, HELD).await;

  queued(&talk, "talk-review", "look back over it").await;
  delivered_at(&talk, later()).await;
  until("the review's send", || talk.session.working()).await;
  talk.session.end_as(Some(json!({ "outcome": "stopped" })));
  talk.session.let_go();
  talk.rests().await;

  assert_eq!(row(&talk, "look back over it").await, instructions::why::STOPPED);
}

#[tokio::test]
async fn a_review_never_shows_as_thinking_and_the_words_it_was_told_do_once_a_talk_stops_it() {
  let events = Arc::new(Events::new());
  let session = answering().holding_sends(&[1, 2]);
  let talk = talking_with(session, reviewing(), HELD, HELD, Some(events.clone())).await;
  let shown = || thinking(&events.picture());

  let agency = &talk.front.standing.agency;

  agency.interrupt_lingers.store(true, Ordering::SeqCst);
  queued(&talk, "talk-review", "look back over it").await;
  delivered_at(&talk, later()).await;
  until("the review's send", || talk.session.working()).await;
  talk.open().await;
  until("the stop asked", || !agency.interrupts.lock().unwrap().is_empty()).await;
  talk.part(1, "an invented question").await;
  talk.reaches("an invented question").await;
  assert_eq!(shown(), [None]);

  talk.session.end_as(Some(json!({ "outcome": "stopped" })));
  talk.session.let_go();
  until("the words again", || sent(&talk, "an invented question") == 1).await;
  assert_eq!(shown(), [Some(true)]);

  talk.session.end_as(None);
  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_part_that_woke_nobody_waits_for_no_answer() {
  let talk = talking(answering(), reviewing(), HELD, HELD).await;
  let asleep = Part {
    talk: "a-talk".into(),
    ended_at: Some(3_000),
    unwoken: true,
    ..Default::default()
  };

  part(&talk, 1, 1_000).await;
  said(&talk, 2, 2_000).await;
  heard(&talk, 3, 3_000, "").await;
  live::keep_part(talk.scratch.db(), ROOM, 3, &asleep).await.unwrap();

  let review = Review {
    talk: "a-talk".into(),
    room: ROOM,
    agent: AGENT.into(),
    account: OWNERS_ACCOUNT,
    first_line: None,
    opened_at: 0,
  };
  let found = findings::of(&talk.front.receiver(), &review).await.unwrap().expect("someone spoke");

  assert!(!found.facts.join("\n").contains("no answer"), "{:?}", found.facts);
}
