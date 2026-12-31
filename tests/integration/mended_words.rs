//! The words of voice messages read in writing (docs/messages.md, 「Words written down wrongly」): put right where
//! a model finds them wrong, within its own room, and read as heard where it cannot.

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};

use bmo_receiver::receiver::{Inbound, mended_words, platform, rows};
use receiver_client::{SpokenAt, SpokenLine};
use receiver_policy::roads::ROADS;

use crate::integration::common::Scratch;
use crate::integration::common::helpers::said_in;
use crate::integration::common::queue::{Front, post, stood};
use crate::integration::common::units::OWNER;

const ROOM: i64 = OWNER;
const ELSEWHERE: i64 = -77;

// A person's voice message in `room` with its recording, heard as `heard` where it was.
async fn voice(front: &Front, scratch: &Scratch, room: i64, id: i64, heard: Option<&str>) -> SpokenAt {
  let folder = front.standing.receiver.data_root().collected().join(room.to_string());
  let sound = folder.join(format!("note-{id}.wav"));

  std::fs::create_dir_all(&folder).unwrap();
  std::fs::write(&sound, b"RIFF-sound").unwrap();

  let message = Inbound {
    transcript: heard.map(str::to_owned),
    voice_state: heard.map(|_| "heard".to_owned()),
    voice_seconds: heard.map(|_| 2.0),
    ..said_in(room, id, &ROADS.marks.voice)
  };

  rows::save_message(scratch.db(), &message, None, None).await.unwrap();
  scratch
    .run(
      r#"INSERT INTO "collected_items" ("chat_id", "message_id", "sender_name", "kind", "source", "stored_path", "collected_at")
         VALUES ($1, $2, 'tester', 'audio', 'a road', $3, 1)"#,
      vec![room.into(), id.into(), sound.display().to_string().into()],
    )
    .await;

  SpokenAt {
    message_id: id,
    sent_at: message.sent_at,
  }
}

async fn typed(scratch: &Scratch, room: i64, id: i64, text: &str) {
  rows::save_message(scratch.db(), &said_in(room, id, text), None, None).await.unwrap();
}

async fn read(front: &Front, asked: &[SpokenAt], wait: Duration) -> Vec<SpokenLine> {
  mended_words::lines(&front.receiver(), Some(ROOM), asked, Some(wait)).await.unwrap()
}

fn words(lines: &[SpokenLine]) -> Vec<(Option<&str>, bool)> {
  lines.iter().map(|line| (line.words.as_deref(), line.settled)).collect()
}

const LONG: Duration = Duration::from_secs(20);

#[tokio::test]
async fn words_written_wrongly_are_put_right_and_the_transcript_is_kept() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let models = front.standing.models.clone();

  typed(&scratch, ROOM, 1, "the greenhouse fern looks dry").await;
  typed(&scratch, ELSEWHERE, 9, "a line of another room").await;

  let first = voice(&front, &scratch, ROOM, 2, Some("please water the barn in the greenhouse today")).await;
  let second = voice(&front, &scratch, ROOM, 3, Some("and close the window and the window")).await;

  models.mending(&[
    // Taken: the words stand once.
    (1, "barn", "fern"),
    // Left: they stand twice, and nothing is what was never there.
    (2, "window", "widow"),
    (2, "garden", "yard"),
  ]);

  let lines = read(&front, &[first.clone(), second], LONG).await;

  assert_eq!(
    words(&lines),
    [
      (Some("please water the fern in the greenhouse today"), true),
      (Some("and close the window and the window"), true),
    ]
  );
  assert_eq!(lines[0].heard.as_deref(), Some("please water the barn in the greenhouse today"));
  assert_eq!(lines[0].recording, Some(0));
  assert_eq!(
    scratch.texts(r#"SELECT "transcript" FROM "messages" WHERE "message_id" = 2"#).await,
    ["please water the barn in the greenhouse today"]
  );

  let asked = models.asked();

  assert_eq!(asked.len(), 1, "one room's lines are asked about at once");
  assert!(asked[0].2.contains("greenhouse fern looks dry"), "{}", asked[0].2);
  assert!(!asked[0].2.contains("another room"), "{}", asked[0].2);

  // Kept: asked about once.
  read(&front, std::slice::from_ref(&first), LONG).await;

  assert_eq!(models.asked().len(), 1);
}

#[tokio::test]
async fn edits_that_would_rewrite_a_line_are_all_dropped() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let asked = voice(&front, &scratch, ROOM, 1, Some("lock the shed")).await;

  front.standing.models.mending(&[(1, "shed", "shed and then paint every fence twice")]);

  assert_eq!(words(&read(&front, &[asked], LONG).await), [(Some("lock the shed"), true)]);
}

#[tokio::test]
async fn a_model_that_fails_or_is_late_leaves_the_words_as_heard() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let models = front.standing.models.clone();
  let asked = [voice(&front, &scratch, ROOM, 1, Some("feed the small cat now")).await];

  assert_eq!(words(&read(&front, &asked, LONG).await), [(Some("feed the small cat now"), false)]);

  models.mending(&[(1, "cat", "cot")]);
  models.hold();

  let short = Duration::from_millis(50);

  assert_eq!(words(&read(&front, &asked, short).await), [(Some("feed the small cat now"), false)]);

  models.release();

  // The work went on: the next asker waits for it and is given what it found.
  assert_eq!(words(&read(&front, &asked, LONG).await), [(Some("feed the small cot now"), true)]);
  assert_eq!(models.asked().len(), 2);
}

#[tokio::test]
async fn a_message_deleted_while_the_model_answered_keeps_no_words() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let models = front.standing.models.clone();
  let asked = [voice(&front, &scratch, ROOM, 1, Some("feed the small cat now")).await];

  models.mending(&[(1, "cat", "cot")]);
  models.hold();
  read(&front, &asked, Duration::from_millis(200)).await;
  platform::deleted(scratch.db(), ROOM, &[1]).await.unwrap();
  models.release();

  // Waits for the room's work to end, then finds nothing to tell of a deleted message.
  assert!(read(&front, &asked, LONG).await.is_empty());
  assert_eq!(scratch.count(r#"SELECT count(*) FROM "spoken_mended_words""#, vec![]).await, 0);
}

#[tokio::test]
async fn a_message_is_found_in_the_one_room_holding_it_and_told_with_the_recording_that_stands() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let moved = voice(&front, &scratch, ELSEWHERE, 4, Some("sweep the porch")).await;
  let twice = voice(&front, &scratch, ELSEWHERE, 5, Some("sweep the stairs")).await;
  let unheard = voice(&front, &scratch, ROOM, 6, None).await;
  let text = SpokenAt {
    message_id: 7,
    sent_at: said_in(ROOM, 7, "").sent_at,
  };

  voice(&front, &scratch, -78, 5, Some("sweep the stairs")).await;
  typed(&scratch, ROOM, 7, "typed words").await;
  std::fs::remove_file(
    front
      .standing
      .receiver
      .data_root()
      .collected()
      .join(ELSEWHERE.to_string())
      .join("note-4.wav"),
  )
  .unwrap();
  front.standing.hearing.saying("open the gate", Some(1.5));

  let request = |wait: bool| {
    json!({
      "room": ROOM,
      "wait": wait,
      "lines": [moved, twice, unheard, text],
    })
  };
  let (status, at_once) = post(&front, "/spoken-lines", request(false)).await;
  let told = |answer: &Value| -> Vec<Value> {
    answer["lines"]
      .as_array()
      .unwrap()
      .iter()
      .map(|line| json!([line["messageId"], line["roomId"], line["words"], line["recording"]]))
      .collect()
  };

  assert_eq!(status, StatusCode::OK, "{at_once}");
  assert_eq!(
    told(&at_once),
    [json!([4, ELSEWHERE, "sweep the porch", null]), json!([6, ROOM, null, 0])]
  );
  assert!(
    front.standing.hearing.asked().is_empty(),
    "nothing is heard for an asker that does not wait"
  );

  let (_, waited) = post(&front, "/spoken-lines", request(true)).await;

  assert_eq!(told(&waited)[1], json!([6, ROOM, "open the gate", 0]));
  assert_eq!(front.standing.hearing.asked().len(), 1);
}
