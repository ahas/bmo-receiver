//! A talk left open over somebody who is not speaking: parts that could not be made out, and the sounds between.

use super::*;

// What the talk's sessions have been sent so far: how many sends and pushes, and their characters.
fn sent(talk: &Talking) -> (usize, usize) {
  let carried = talk.session.carried();
  let pushed = talk.front.standing.agency.pushes.lock().unwrap().clone();
  let texts = carried.iter().map(|(_, prompt)| prompt).chain(pushed.iter().map(|push| &push.1));

  texts.fold((0, 0), |(sends, chars), text| (sends + 1, chars + text.chars().count()))
}

fn unmade(more: bool, length_ms: u64) -> Value {
  json!({ "type": "part", "id": numbered(), "text": "", "from": 0, "to": length_ms * 16, "more": more,
    "wordsSure": false, "timings": {}, "speaker": null })
}

impl Talking {
  // A part not made out, the rounds it opened over; its message.
  async fn mumbles(&self) -> i64 {
    let message = self.says(unmade(false, 1_500), 0).await;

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
    let talk = talking(answering(), apart(), HELD, HELD).await;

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
    let message = talk.says(unmade(more, 1_000 + at % 5 * 400), 0).await;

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
  let first = talk.says(unmade(false, 1_500), 0).await;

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
