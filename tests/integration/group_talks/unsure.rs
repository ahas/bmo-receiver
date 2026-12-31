//! Parts not made out in a talk of several: whom they ask, and what they leave standing.

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use bmo_receiver::group_talk::sound::{self, Out};
use serde_json::{Value, json};
use tower::ServiceExt;

use super::{GUEST, NEVER, OTHER, ROOM, Talk, talk};
use crate::integration::common::helpers::until;
use crate::integration::common::queue::{TOKEN, post};
use crate::integration::common::units::{AGENT, OWNERS_ACCOUNT};
use crate::integration::group_sound::{next, noted, seat_of, sounding, supervisor_seat};

// A part of 1.5 seconds in which no word was made out.
fn made_up(id: u64, more: bool) -> Value {
  json!({ "type": "part", "id": id, "text": "", "from": 0, "to": 24_000, "more": more, "wordsSure": false,
    "timings": {}, "speaker": null })
}

impl Talk {
  // Every send and push to any session.
  fn sends(&self) -> usize {
    self.session.carried().len() + self.front.standing.agency.pushes.lock().unwrap().len()
  }

  // The room's lines made `ms` older, as though that long had passed since.
  async fn passes(&self, ms: i64) {
    let aged = r#"UPDATE "messages" SET "sent_at" = "sent_at" - $1, "live" = COALESCE(jsonb_set("live"::jsonb,
      '{endedAt}', to_jsonb(("live"::jsonb ->> 'endedAt')::bigint - $1))::text, "live")"#;

    self.scratch.run(aged, vec![ms.into()]).await;
  }

  // The quiet after a part told with more to come.
  async fn quiet(&self, joined: &Value) {
    let body = json!({ "talk": joined["talk"], "messageId": 0 });
    let (status, answer) = post(&self.front, &format!("/rooms/{ROOM}/live-rests"), body).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
  }

  async fn breathes(&self, joined: &Value) {
    let part = |name: &str, value: &str| {
      format!("--line\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
    };
    let heard = json!({ "sounds": [{ "name": "breathing", "code": "breathing", "score": 0.5 }] });
    let body = format!(
      "{}{}--line\r\ncontent-disposition: form-data; name=\"file\"; filename=\"made.wav\"\r\n\
       content-type: audio/wav\r\n\r\nRIFF-sound\r\n--line--\r\n",
      part("talk", joined["talk"].as_str().unwrap()),
      part("sound", &heard.to_string()),
    );
    let request = Request::post(format!("/rooms/{ROOM}/live-sounds"))
      .header("authorization", format!("Bearer {TOKEN}"))
      .header("content-type", "multipart/form-data; boundary=line")
      .body(Body::from(body))
      .unwrap();
    let response = self.front.routes.clone().oneshot(request).await.unwrap();

    assert_eq!(response.status(), StatusCode::OK);
  }
}

#[tokio::test]
async fn a_sleep_after_talking_with_one_supervisor_asks_it_alone() {
  let talk = talk(NEVER).await;
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;

  talk.rests().await;
  talk.part(&mine, 1, "Ben, put the kettle on").await;
  until("the turn", || !talk.carried(OTHER, "put the kettle on").is_empty()).await;
  talk.rests().await;

  let before = talk.sends();

  talk.posts(&mine, made_up(2, false)).await;
  until("the ask back", || talk.sends() > before).await;
  talk.rests().await;
  talk.posts(&mine, made_up(3, false)).await;
  talk.rests().await;

  assert_eq!(talk.sends(), before + 1);
  assert!(talk.carried(AGENT, "").iter().all(|send| !send.contains("[audio:")));

  // The made sleep: two dozen parts of no words, every other one with more to come, and a dozen sounds.
  for at in 0..24_u64 {
    let more = at % 2 == 0;

    talk.posts(&mine, made_up(10 + at, more)).await;
    if more {
      talk.quiet(&mine).await;
    } else {
      talk.breathes(&mine).await;
    }
    talk.rests().await;
    talk.passes(5_000).await;
  }

  let asleep = talk.sends() - before;

  eprintln!("replay, a talk of several: {asleep} sends for the sleep");
  assert!(asleep <= 1, "{asleep} sends for the sleep");

  talk.part(&mine, 100, "Ben, what time is it").await;
  until("the next words", || !talk.carried(OTHER, "what time is it").is_empty()).await;
  talk.rests().await;

  let next = talk.carried(OTHER, "what time is it").remove(0);

  eprintln!("replay, a talk of several, the next words: {next}");
  assert!(next.contains("words not made out × 25") && !next.contains("sound: breathing"), "{next}");
}

#[tokio::test]
async fn one_persons_breath_takes_no_turn_from_words_another_waits_on() {
  let talk = talk(Duration::from_secs(2)).await;
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let words = "what a long day";

  talk.rests().await;
  talk.part(&mine, 1, words).await;
  talk.posts(&theirs, made_up(2, false)).await;

  assert!(talk.carried(AGENT, words).is_empty(), "the words still wait");
  until(words, || !talk.carried(AGENT, words).is_empty()).await;
  talk.rests().await;
}

#[tokio::test]
async fn sound_over_a_playing_line_that_wakes_nobody_leaves_it_to_its_end() {
  // Tenths of a second of sound, each ten of the frames a line goes out in.
  const TENTHS: usize = 150;
  let (talk, mine) = sounding(Duration::from_millis(2), 2_400 * TENTHS).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  let seat = supervisor_seat(&mine, AGENT);

  talk.part(&mine, 1, "Ari, what did you find").await;
  talk.rests().await;
  talk.says(AGENT, 100, "The afternoon train leaves from the second platform.").await;
  assert_eq!(noted(&listener).await, (seat, true));

  let heard = tokio::spawn(async move {
    let mut frames = 0;

    while let Out::Sound(_) = next(&listener).await {
      frames += 1;
    }

    frames
  });
  let before = talk.sends();

  talk.posts(&mine, made_up(2, false)).await;
  until("the ask back", || talk.sends() > before).await;
  talk.rests().await;

  let asked = talk.sends();

  talk.posts(&mine, made_up(3, false)).await;
  talk.rests().await;

  assert!(!heard.is_finished(), "the line still plays");
  assert_eq!(talk.sends(), asked);
  assert_eq!(heard.await.unwrap(), TENTHS * 10);
}
