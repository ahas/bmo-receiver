//! A supervisor's voice beside a person's speech (docs/messages.md, 「The talk of several」): no line begins over
//! it, a line is quieter while it lasts, and one that met it at its start gives way and is said again.

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tower::ServiceExt;

use bmo_receiver::group_talk::sound::{self, Listener, Out};
use bmo_receiver::group_talk::turns;
use receiver_ports::models::Verdict;
use receiver_ports::speech::HeardPhase;

use crate::integration::common::federation::asked;
use crate::integration::common::queue::{TOKEN, put};
use crate::integration::common::units::{AGENT, OWNERS_ACCOUNT};
use crate::integration::federation_talks;
use crate::integration::group_sound::{
  coming, next, noted, seat_of, silent, sound_of, sounding, supervisor_seat,
};
use crate::integration::group_talks::{ROOM, Talk};

// The samples of a tenth of a second, ten of the frames a line goes out in.
const FRAME: usize = 2400;
// What the stand-in voice says every sample is, and that sample while a person is heard.
const FULL: i16 = 257;
const DUCKED: i16 = 77;
const WORDS: &str = "Here is what I found about it.";

impl Talk {
  pub(super) async fn hearing(&self, joined: &Value, on: bool) {
    let body = json!({ "talk": joined["talk"], "on": on });
    let (status, answer) = put(&self.front, &format!("/rooms/{ROOM}/live-hearing"), body).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
  }
}

impl Talk {
  async fn sent_at(&self, message: i64) -> i64 {
    let asked = Statement::from_sql_and_values(
      DbBackend::Postgres,
      r#"SELECT "sent_at" FROM "messages" WHERE "chat_id" = $1 AND "message_id" = $2"#,
      [ROOM.into(), message.into()],
    );
    let row = self.scratch.db().query_one(asked).await.unwrap().unwrap();

    row.try_get("", "sent_at").unwrap()
  }
}

// The next frame's number and samples, none where the line is told over instead.
async fn frame(listener: &Listener) -> Option<(u32, Vec<i16>)> {
  match next(listener).await {
    Out::Sound(frame) => {
      let samples = frame[12..].as_chunks::<2>().0.iter().map(|&one| i16::from_le_bytes(one)).collect();

      Some((u32::from_le_bytes(frame[4..8].try_into().unwrap()), samples))
    }
    Out::Note(note) => {
      assert_eq!(serde_json::from_str::<Value>(&note).unwrap()["on"], false, "{note}");
      None
    }
  }
}

type Words = UnboundedReceiver<(i64, HeardPhase, i64)>;

// What the voice engine is told from now of where lines are heard.
fn engine_words(talk: &Talk) -> Words {
  let (told, words) = unbounded_channel();

  *talk.front.standing.voice.hearing.lock().unwrap() = Some(told);

  words
}

// The next phase told and its place, a line said to play on passed over.
async fn word(words: &mut Words, playing: bool) -> (HeardPhase, i64) {
  loop {
    let (_, phase, place) = tokio::time::timeout(Duration::from_secs(20), words.recv())
      .await
      .expect("a word")
      .unwrap();

    if !(playing && phase == HeardPhase::Playing) {
      return (phase, place);
    }
  }
}

// Time passed on the service's clock alone, which no test waits for.
async fn passes(span: Duration) {
  tokio::time::pause();
  tokio::time::advance(span).await;
  tokio::time::resume();
}

#[tokio::test]
async fn no_line_begins_over_one_who_speaks_on_past_the_wait_of_a_send_until_the_most_given() {
  let (talk, mine) = sounding(Duration::from_millis(1), FRAME).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();

  talk.hearing(&mine, true).await;
  passes(Duration::from_secs(30)).await;
  talk.says(AGENT, 100, WORDS).await;
  assert!(silent(&listener).await);

  passes(Duration::from_secs(31)).await;
  assert_eq!(noted(&listener).await, (supervisor_seat(&mine, AGENT), true));
}

#[tokio::test]
async fn a_sound_nobody_made_words_of_lets_a_waiting_line_begin() {
  let (talk, mine) = sounding(Duration::from_millis(1), FRAME).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  let seat = supervisor_seat(&mine, AGENT);
  let unclear = json!({ "type": "part", "id": 1, "text": "", "wordsSure": false, "from": 0, "to": 33_600,
    "more": false, "timings": {}, "speaker": null });

  talk.hearing(&mine, true).await;
  talk.says(AGENT, 100, WORDS).await;
  assert!(silent(&listener).await);
  talk.posts(&mine, unclear).await;
  assert_eq!(noted(&listener).await, (seat, true));
  assert!(frame(&listener).await.is_some());
  assert_eq!(noted(&listener).await, (seat, false));

  talk.hearing(&mine, true).await;
  talk.says(AGENT, 101, WORDS).await;
  assert!(silent(&listener).await);
  talk.makes_a_sound(&mine).await;
  assert_eq!(noted(&listener).await, (seat, true));
}

impl Talk {
  // A cough, told as a sound with no words.
  async fn makes_a_sound(&self, joined: &Value) {
    let part = |name: &str, value: &str| {
      format!("--line\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
    };
    let sound = json!({ "sounds": [{ "name": "Cough", "code": "cough", "score": 0.9 }], "quietMs": 0 });
    let body = format!(
      "{}{}--line\r\ncontent-disposition: form-data; name=\"file\"; filename=\"sound.wav\"\r\n\
       content-type: audio/wav\r\n\r\nRIFF-sound\r\n--line--\r\n",
      part("talk", joined["talk"].as_str().unwrap()),
      part("sound", &sound.to_string()),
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
async fn a_seat_whose_connection_went_or_was_made_again_holds_no_line_back() {
  let (talk, mine) = sounding(Duration::from_millis(1), FRAME).await;
  let receiver = talk.front.receiver();
  let seat = supervisor_seat(&mine, AGENT);
  let gone = sound::listen(&receiver, ROOM, seat_of(&mine)).unwrap();

  // No word that the speech ended comes from a connection that is lost.
  talk.hearing(&mine, true).await;
  talk.says(AGENT, 100, WORDS).await;
  assert!(silent(&gone).await);
  sound::unlisten(&receiver, ROOM, seat_of(&mine), &gone);

  let listener = sound::listen(&receiver, ROOM, seat_of(&mine)).unwrap();

  assert_eq!(noted(&listener).await, (seat, true));
  assert!(frame(&listener).await.is_some());
  assert_eq!(noted(&listener).await, (seat, false));

  talk.hearing(&mine, true).await;
  talk.says(AGENT, 101, WORDS).await;
  assert!(silent(&listener).await);
  assert_eq!(talk.join(&mine, OWNERS_ACCOUNT, "Dana").await.0, StatusCode::OK);
  assert_eq!(noted(&listener).await, (seat, true));
}

#[tokio::test]
async fn a_line_is_quieter_while_a_person_is_heard_and_none_of_it_is_left_out() {
  let (talk, mine) = sounding(Duration::from_millis(3), FRAME * 60).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();

  talk.says(AGENT, 100, WORDS).await;
  assert_eq!(noted(&listener).await, (supervisor_seat(&mine, AGENT), true));

  let mut frames: Vec<(u32, Vec<i16>)> = Vec::new();

  while let Some(came) = frame(&listener).await {
    frames.push(came);

    // Past the line's opening, where a person heard would have it give way.
    match frames.len() {
      150 => talk.hearing(&mine, true).await,
      300 => talk.hearing(&mine, false).await,
      _ => {}
    }
  }

  let numbers: Vec<u32> = frames.iter().map(|(number, _)| *number).collect();
  let samples: Vec<i16> = frames.into_iter().flat_map(|(_, samples)| samples).collect();

  assert_eq!(numbers, (0..600).collect::<Vec<_>>());
  assert_eq!(samples.len(), FRAME * 60);
  assert_eq!((samples[0], *samples.last().unwrap()), (FULL, FULL));
  assert!(samples.contains(&DUCKED));
  assert!(samples.iter().all(|sample| (DUCKED..=FULL).contains(sample)));
  assert!(samples.windows(2).all(|pair| pair[0].abs_diff(pair[1]) <= 1), "no step is heard");
}

#[tokio::test]
async fn a_line_that_meets_a_person_at_its_start_gives_way_once_and_is_said_again_whole() {
  let (talk, mine) = sounding(Duration::from_millis(10), FRAME * 20).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  let seat = supervisor_seat(&mine, AGENT);

  talk.says(AGENT, 100, WORDS).await;
  assert_eq!(noted(&listener).await, (seat, true));
  assert!(frame(&listener).await.is_some());

  let first_heard = talk.sent_at(100).await;

  // As the console tells it: with no word of when the speech began.
  talk.hearing(&mine, true).await;

  while frame(&listener).await.is_some() {}

  assert!(silent(&listener).await, "it waits for them to be done");
  talk.hearing(&mine, false).await;
  assert_eq!(noted(&listener).await, (seat, true));

  let (_, first) = frame(&listener).await.unwrap();

  assert!(
    talk.sent_at(100).await > first_heard,
    "filed by when it was heard, after what it gave way to"
  );

  assert!(first.iter().all(|&sample| sample == FULL));
  talk.hearing(&mine, true).await;

  let mut frames = 1;

  while frame(&listener).await.is_some() {
    frames += 1;
  }

  assert_eq!(frames, 200, "heard again, it only grows quieter");
  talk.hearing(&mine, false).await;

  // It counts once among the lines heard since a person last spoke, so three more may follow it.
  talk.front.standing.voice.samples.store(FRAME, std::sync::atomic::Ordering::Relaxed);

  for message in 101..105 {
    talk.says(AGENT, message, WORDS).await;
  }

  for _ in 101..104 {
    assert_eq!(noted(&listener).await, (seat, true));
    assert_eq!(noted(&listener).await, (seat, false));
  }

  assert!(silent(&listener).await);
}

#[tokio::test]
async fn a_line_that_gives_way_while_its_sound_is_made_is_then_heard_whole_and_once() {
  let (talk, mine, pieces) = coming(FRAME * 6).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  let seat = supervisor_seat(&mine, AGENT);
  // Each piece's bytes tell it apart, the first being the ones the sound's head came with.
  let piece = |mark: u8, frames: usize| vec![mark; FRAME * frames * 2];
  let send = |mark: u8, frames: usize| pieces.send(Ok(piece(mark, frames))).unwrap();

  talk.speaks("The ferry to the island sails at noon.").await;
  assert_eq!(noted(&listener).await, (seat, true));
  assert_eq!(sound_of(&listener, 60).await, piece(1, 6));

  // Heard while the sound has run out, still within the line's opening.
  talk.hearing(&mine, true).await;
  send(2, 4);
  assert_eq!(noted(&listener).await, (seat, false));
  send(3, 3);
  drop(pieces);
  assert!(silent(&listener).await);

  talk.hearing(&mine, false).await;
  assert_eq!(noted(&listener).await, (seat, true));
  assert_eq!(sound_of(&listener, 130).await, [piece(1, 6), piece(2, 4), piece(3, 3)].concat());
  assert_eq!(noted(&listener).await, (seat, false));
}

#[tokio::test]
async fn words_said_to_a_line_that_gave_way_stop_it_with_nothing_of_it_heard() {
  let (talk, mine) = sounding(Duration::from_millis(100), FRAME * 20).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  let words = "wait, I meant tomorrow morning";

  talk.front.standing.models.answering(Verdict::Stop);
  talk.says(AGENT, 100, "The afternoon train leaves from the second platform.").await;
  assert_eq!(noted(&listener).await, (supervisor_seat(&mine, AGENT), true));
  talk.hearing(&mine, true).await;

  while frame(&listener).await.is_some() {}

  talk.part(&mine, 1, words).await;
  assert!(silent(&listener).await);

  let cut = talk.cut_of(words).await;

  assert_eq!((cut["messageId"].as_i64(), cut["seconds"].as_f64()), (Some(100), Some(0.0)));
}

#[tokio::test]
async fn a_person_on_another_server_has_a_line_give_way_and_can_still_stop_it() {
  let [ann, bea, _cal] = federation_talks::three().await;
  let ear = ann.ear();
  // Paced so that word of the other server's person comes within the line's opening.
  let paced = bea.on.receiver.clone().sound_paced(Duration::from_millis(150));

  bea.on.standing.voice.samples.store(FRAME * 20, std::sync::atomic::Ordering::Relaxed);
  bea.answers_over(&paced, AGENT, 900, WORDS).await;
  assert!(federation_talks::noted(&ear).await);

  let body = json!({ "talk": ann.joined["talk"], "on": true, "account": ann.account }).to_string();
  let path = format!("/rooms/{}/live-hearing", ann.room);
  let (status, answer) = asked(&ann.on, "PUT", &path, "application/json", body).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  assert!(!federation_talks::noted(&ear).await, "it gave way");

  ann.on.standing.models.answering(Verdict::Stop);
  ann.says(1, "wait, I meant tomorrow morning").await;

  // Word that it is over may still come; word that it sounds again may not.
  let again =
    tokio::time::timeout(Duration::from_secs(2), async { while !federation_talks::noted(&ear).await {} })
      .await;

  assert!(again.is_err(), "the words stopped it, so it is not said again");
}

#[tokio::test]
async fn the_voice_engine_is_told_as_a_line_begins_gives_way_goes_on_and_is_stopped() {
  let (talk, mine) = sounding(Duration::from_millis(10), FRAME * 40).await;
  let mut words = engine_words(&talk);

  talk.says(AGENT, 100, WORDS).await;
  assert_eq!(word(&mut words, false).await, (HeardPhase::Playing, 0));

  talk.hearing(&mine, true).await;

  let (phase, place) = word(&mut words, true).await;

  assert_eq!(phase, HeardPhase::Paused);
  assert!(place > 0);

  talk.hearing(&mine, false).await;
  assert_eq!(word(&mut words, false).await, (HeardPhase::Playing, 0), "said again from its start");
  assert_eq!(word(&mut words, false).await, (HeardPhase::Playing, 1_000));

  turns::silence(&talk.front.receiver(), ROOM, AGENT);

  let (phase, place) = word(&mut words, true).await;

  assert_eq!(phase, HeardPhase::Ended);
  assert!((1_000..4_000).contains(&place), "{place}");
}

#[tokio::test]
async fn the_voice_engine_is_told_a_line_stands_while_its_sound_runs_out_and_when_it_ends() {
  let (talk, _mine, pieces) = coming(FRAME * 6).await;
  let mut words = engine_words(&talk);

  talk.speaks("The ferry to the island sails at noon.").await;
  assert_eq!(word(&mut words, false).await, (HeardPhase::Playing, 0));
  assert_eq!(word(&mut words, true).await, (HeardPhase::Paused, 600));

  pieces.send(Ok(vec![1; FRAME * 4 * 2])).unwrap();
  // The end waits behind the sound, so that the line cannot run out a second time.
  drop(pieces);
  assert_eq!(word(&mut words, false).await, (HeardPhase::Playing, 600));

  let ended = word(&mut words, true).await;

  assert_eq!(ended, (HeardPhase::Ended, 1_000));
}
