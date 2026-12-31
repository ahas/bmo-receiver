//! A talk left open over somebody who is not speaking: parts that could not be made out, and the sounds between.

use bmo_receiver::chat::talk_lane;
use bmo_receiver::receiver::rows;

use super::*;

// What the talk's sessions have been sent so far: how many sends and pushes, and their characters.
fn sent(talk: &Talking) -> (usize, usize) {
  texts(talk)
    .iter()
    .fold((0, 0), |(sends, chars), text| (sends + 1, chars + text.chars().count()))
}

// The words of each send and push.
fn texts(talk: &Talking) -> Vec<String> {
  let carried = talk.session.carried().into_iter().map(|(_, prompt)| prompt);
  let pushed = talk.front.standing.agency.pushes.lock().unwrap().clone();

  carried.chain(pushed.into_iter().map(|push| push.1)).collect()
}

// The one send that holds `words`.
fn told(talk: &Talking, words: &str) -> String {
  let mut held: Vec<String> = texts(talk).into_iter().filter(|text| text.contains(words)).collect();

  assert_eq!(held.len(), 1, "{words}: {held:?}");
  held.remove(0)
}

fn made_up(more: bool, length_ms: u64) -> Value {
  json!({ "type": "part", "id": numbered(), "text": "", "from": 0, "to": length_ms * 16, "more": more,
    "wordsSure": false, "timings": {}, "speaker": null })
}

impl Talking {
  // A part not made out, the rounds it opened over; its message.
  async fn mumbles(&self) -> i64 {
    let message = self.says(made_up(false, 1_500), 0).await;

    self.rests().await;
    message
  }

  async fn woke_nobody(&self, message: i64) -> bool {
    let kept = format!(
      r#"SELECT COALESCE("live"::jsonb ->> 'unwoken', 'false') FROM "messages"
         WHERE "chat_id" = {ROOM} AND "message_id" = {message}"#
    );

    self.scratch.texts(&kept).await == ["true"]
  }

  // A talk open and its opening read.
  async fn listening() -> Talking {
    Talking::listening_for(HELD).await
  }

  // The same, held for `grace` once let go.
  async fn listening_for(grace: Duration) -> Talking {
    let talk = talking(answering(), apart(), grace, HELD).await;

    talk.open().await;
    talk.reaches(OPENS).await;
    talk.rests().await;
    talk
  }

  async fn told_words(&self, id: u64, text: &str) {
    self.part(id, text).await;
    self.reaches(text).await;
    self.rests().await;
  }

  // The room's lines made `ms` older, as though that long had passed since.
  async fn passes(&self, ms: i64) {
    let aged = r#"UPDATE "messages" SET "sent_at" = "sent_at" - $1, "live" = COALESCE(jsonb_set("live"::jsonb,
      '{endedAt}', to_jsonb(("live"::jsonb ->> 'endedAt')::bigint - $1))::text, "live")"#;

    self.scratch.run(aged, vec![ms.into()]).await;
  }
}

// Made sounds only: two dozen parts of 1 to 2.6 seconds, five seconds apart, between two things said.
#[tokio::test]
async fn a_replayed_sleep_is_counted() {
  let talk = talking(answering(), apart(), HELD, HELD).await;

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  talk.part(1_000_000, "put the kettle on").await;
  talk.reaches("put the kettle on").await;
  talk.rests().await;
  talk.answers(LIVE, "The kettle is on.").await;
  talk.rests().await;

  let before = sent(&talk);

  for at in 0..24_u64 {
    let more = at % 2 == 0;
    let message = talk.says(made_up(more, 1_000 + at % 5 * 400), 0).await;

    talk.rests().await;
    if more {
      talk.quiet(message).await;
      talk.rests().await;
    }
    if at % 2 == 1 {
      talk.heard("breathing").await;
      talk.rests().await;
    }
    talk.passes(5_000).await;
  }

  let asleep = sent(&talk);

  talk.part(1_000_001, "what time is it").await;
  talk.reaches("what time is it").await;
  talk.rests().await;

  let after = sent(&talk);

  // The first part, its quiet, and the two sounds still within `sound_wake_ms` of it.
  assert!(asleep.0 - before.0 <= 4, "{} sends for the sleep", asleep.0 - before.0);
  eprintln!(
    "replay: the sounds: {} sends, {} characters; the words after: {} sends, {} characters",
    asleep.0 - before.0,
    asleep.1 - before.1,
    after.0 - asleep.0,
    after.1 - asleep.1,
  );
}

#[tokio::test]
async fn parts_not_made_out_and_the_sounds_after_them_wake_the_talk_once() {
  let talk = Talking::listening().await;
  let first = talk.mumbles().await;

  assert!(!talk.woke_nobody(first).await);
  talk.passes(30_000).await;

  let before = sent(&talk);
  let second = talk.mumbles().await;

  talk.heard("breathing").await;
  talk.rests().await;

  assert!(talk.woke_nobody(second).await);
  assert_eq!(sent(&talk), before);

  talk.told_words(1_000_000, "put the kettle on").await;

  assert_eq!(sent(&talk).0, before.0 + 1);
}

#[tokio::test]
async fn an_agent_asking_back_every_time_is_woken_no_more_than_the_cap() {
  let talk = Talking::listening().await;

  talk.told_words(1_000_000, "put the kettle on").await;
  for _ in 0..CHAT_ROUND.live_lane.unsure_wakes_most {
    let woken = talk.mumbles().await;

    assert!(!talk.woke_nobody(woken).await);
    talk.answers(LIVE, "Say that again?").await;
  }

  let capped = talk.mumbles().await;

  assert!(talk.woke_nobody(capped).await);
  talk.passes(CHAT_ROUND.live_lane.unsure_wakes_within_ms).await;

  let later = talk.mumbles().await;

  assert!(!talk.woke_nobody(later).await);
}

#[tokio::test]
async fn words_made_out_between_short_answers_keep_the_cap_from_being_met() {
  let talk = Talking::listening().await;

  for round in 0..=CHAT_ROUND.live_lane.unsure_wakes_most {
    talk.told_words(1_000_000 + round as u64, &format!("question number {round}")).await;

    let answer = talk.mumbles().await;

    assert!(!talk.woke_nobody(answer).await, "round {round}");
    talk.passes(5_000).await;
  }

  // An agent's line wakes the next one as words do.
  talk.answers(LIVE, "Say that again?").await;

  let asked_again = talk.mumbles().await;

  assert!(!talk.woke_nobody(asked_again).await);
}

#[tokio::test]
async fn a_part_that_wakes_nobody_holds_no_line_not_yet_heard() {
  let talk = talking_and_telling().await;

  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the spoken line");
  let first = talk.says(made_up(false, 1_500), 0).await;

  talk.session.let_go();
  talk.rests().await;
  until("the line let go", || talk.held_told() == [(line, true), (line, false)]).await;

  let second = talk.mumbles().await;

  assert!(!talk.woke_nobody(first).await);
  assert!(talk.woke_nobody(second).await);
  assert_eq!(talk.held_told(), [(line, true), (line, false)]);

  // The line could still be held: words made out do hold it.
  talk.told_words(1_000_000, "wait a moment").await;

  assert_eq!(talk.held_told().get(2), Some(&(line, true)));
}

#[tokio::test]
async fn the_quiet_after_an_unfinished_part_is_told_once_past_parts_that_woke_nobody() {
  // The web tells the quiet after a part with more to come; one said to its end brings none.
  for more in [true, false] {
    let talk = Talking::listening().await;
    let unfinished = talk.says(made_up(true, 1_500), 0).await;

    talk.rests().await;

    let before = sent(&talk).0;
    let second = talk.says(made_up(more, 1_500), 0).await;

    assert!(talk.woke_nobody(second).await);
    if more {
      assert!(talk.quiet(second).await);
    }
    talk.rests().await;

    told(&talk, &format!("stayed quiet since message {unfinished},"));
    assert_eq!(sent(&talk).0, before + 1, "more: {more}");

    let third = talk.says(made_up(more, 1_500), 0).await;

    if more {
      assert!(!talk.quiet(third).await);
    }
    talk.rests().await;

    assert_eq!(sent(&talk).0, before + 1, "more: {more}");
  }
}

#[tokio::test]
async fn parts_that_woke_nobody_open_no_round_after_a_restart() {
  let talk = Talking::listening().await;

  talk.told_words(1_000_000, "put the kettle on").await;
  let woken = talk.mumbles().await;
  let second = talk.mumbles().await;
  let third = talk.mumbles().await;

  assert!(talk.woke_nobody(second).await && talk.woke_nobody(third).await);

  let before = sent(&talk);
  let receiver = talk.front.receiver();

  // The stopped process had read the room up to the last part that woke.
  receiver.talk_lanes().forget(ROOM);
  rows::set_last_read(talk.scratch.db(), ROOM, woken).await.unwrap();

  bmo_receiver::chat::restart::resume_backlog(&receiver, &talk.runner).await.unwrap();
  talk.rests().await;

  assert_eq!(sent(&talk), before);

  // What a room's note counts unread is what it is then handed.
  let db = talk.scratch.db();
  let listed = rows::messages_since_row(db, ROOM, 0, "").await.unwrap().len();

  assert_eq!(rows::count_since_row(db, ROOM, 0).await.unwrap(), listed as i64);
}

#[tokio::test]
async fn a_restarts_backlog_leaves_out_a_sound_that_woke_nobody() {
  let talk = Talking::listening().await;

  talk.told_words(1_000_000, "put the kettle on").await;
  talk.a_while_passes().await;
  talk.heard("Knock").await;

  let receiver = talk.front.receiver();
  let before = talk.handed("put the kettle on").len();

  // The stopped process had read nothing of the room: a number below every line's.
  rows::set_last_read(talk.scratch.db(), ROOM, -1_000_000).await.unwrap();
  restarted(&talk).await;

  let after = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings(), AGENT);

  bmo_receiver::chat::restart::resume_backlog(&receiver, &after).await.unwrap();
  talk.open().await;
  until("the words again", || talk.handed("put the kettle on").len() > before).await;
  until("the round's end", || after.idle() && !talk.session.working()).await;

  assert!(talk.handed("sound: Knock").is_empty(), "{:?}", talk.handed("sound: Knock"));
}

#[tokio::test]
async fn what_was_heard_meanwhile_is_told_in_one_note_under_the_next_part() {
  let talk = Talking::listening_for(SOON).await;

  talk.mumbles().await;
  talk.passes(30_000).await;
  talk.mumbles().await;
  talk.mumbles().await;
  for _ in 0..30 {
    talk.heard("breathing").await;
  }
  talk.told_words(1_000_000, "what time is it").await;

  let next = told(&talk, "what time is it");

  assert_eq!(next.matches("heard before it").count(), 1, "{next}");
  assert!(next.contains("words not made out × 2, breathing × 30"), "{next}");

  talk.told_words(1_000_001, "and the date").await;

  let after = told(&talk, "and the date");

  assert!(!after.contains("heard before it"), "{after}");

  // The working session reads them under that part alone.
  talk.session.hold_next();
  talk.part(1_000_003, "set a timer").await;
  until("the talk's round", || talk.session.working()).await;

  let (status, answer) = talk.hands_over(LIVE, "ask", "set a timer").await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  talk.session.let_go();
  talk.rests().await;

  let report = talk.row().await;

  assert!(report.contains("breathing × 30") && !report.contains("sound: breathing"), "{report}");

  // A session opened afresh is told the room without them.
  let receiver = talk.front.receiver();
  let note = talk_lane::note(&receiver, ROOM, AGENT, false, &Vec::new).await.unwrap();
  let note = note.expect("the opening note");

  assert!(note.contains("what time is it") && !note.contains("sound: breathing"), "{note}");

  talk.passes(30_000).await;
  for _ in 0..4 {
    talk.heard("breathing").await;
  }
  // The end's row is then the only one.
  talk.scratch.run(r#"DELETE FROM "instructions""#, vec![]).await;
  talk.close().await;
  until("the talk's end", || !talk.handed(SUMMARY_ASK).is_empty()).await;
  talk.rests().await;

  let summary = talk.row().await;

  assert!(summary.contains("breathing × 4"), "{summary}");
}

#[tokio::test]
async fn an_unfinished_sentence_followed_by_two_sounds_is_told_its_quiet_once() {
  let talk = Talking::listening().await;
  let half = json!({ "type": "part", "id": numbered(), "text": "could you put the", "from": 0, "to": 24_000,
    "more": true, "wordsSure": true, "timings": {}, "speaker": null });

  talk.says(half, 0).await;
  talk.reaches("could you put the").await;
  talk.rests().await;

  let first = talk.says(made_up(true, 1_500), 0).await;

  talk.rests().await;

  let second = talk.says(made_up(true, 1_500), 0).await;

  assert!(talk.woke_nobody(second).await);

  let before = sent(&talk).0;

  assert!(talk.quiet(second).await);
  talk.rests().await;
  told(&talk, &format!("stayed quiet since message {first},"));
  assert_eq!(sent(&talk).0, before + 1);

  let third = talk.says(made_up(true, 1_500), 0).await;

  assert!(!talk.quiet(third).await);
  talk.rests().await;
  assert_eq!(sent(&talk).0, before + 1);
}

#[tokio::test]
async fn sound_over_a_playing_line_that_wakes_nobody_leaves_it_playing() {
  let talk = talking_and_telling().await;

  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the spoken line");

  talk.says(made_up(false, 1_500), 0).await;
  talk.session.let_go();
  talk.rests().await;
  *talk.front.standing.voice.state.lock().unwrap() = "speaking".to_owned();

  let before = sent(&talk);
  let cut = json!({ "messageId": line, "seconds": 1.0 });
  let answer = talk.answered_to(made_up(false, 1_500), 0, Some(cut.clone())).await;

  talk.rests().await;

  assert!(talk.woke_nobody(answer["messageId"].as_i64().expect("a kept part")).await);
  assert_eq!(sent(&talk), before);
  assert_eq!(talk.front.standing.voice.stopped(), Vec::<i64>::new());

  // Words made out over the same line do stop it.
  talk.answered_to(no_wait(), 0, Some(cut)).await;
  until("the line stopped", || !talk.front.standing.voice.stopped().is_empty()).await;
  talk.rests().await;
}
