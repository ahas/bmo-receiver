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
