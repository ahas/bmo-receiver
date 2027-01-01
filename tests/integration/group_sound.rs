//! The sound of a talk of several (docs/messages.md, 「The talk of several」): who is sent whose frames, the
//! supervisors heard one at a time and stopped when spoken over, and a voice heard back never kept as a person's.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::http::StatusCode;
use bmo_chat_client::ChatCapability;
use futures_util::{SinkExt, StreamExt};
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use receiver_ports::models::Verdict;

use bmo_receiver::accounts::let_in;
use bmo_receiver::config::Sound;
use bmo_receiver::group_talk::decode::decode;
use bmo_receiver::group_talk::sound::{self, Listener, Out};
use bmo_receiver::group_talk::{turns, udp};
use bmo_receiver::receiver::rows;
use bmo_receiver::roads::providers;
use bmo_receiver::sound_udp::{Limits, SoundUdp};
use receiver_policy::chat_round::CHAT_ROUND;

use crate::integration::common::helpers::said_in;
use crate::integration::common::peer::{LOOPBACK, Offering, Peer, packet, sounds};
use crate::integration::common::queue::{TOKEN, post, put};
use crate::integration::common::units::{AGENT, OWNERS_ACCOUNT, endless_wav};
use crate::integration::group_doors::{link, sits};
use crate::integration::group_talks::{GUEST, NEVER, OTHER, ROOM, STRANGER, Talk, talk};

pub(super) const FRAME: usize = 4800;
// The bytes of one frame of a supervisor's line, ten milliseconds of it.
const PIECE: usize = 480;
const WITHIN: Duration = Duration::from_secs(20);

// A talk whose supervisors' speech is whole at once and played as fast as the test goes.
pub(super) async fn sounding(pace: Duration, samples: usize) -> (Talk, Value) {
  let mut talk = talk(NEVER).await;

  // Declared before the talk opens, which reads it.
  talk.chat.cans.lock().unwrap().insert(ChatCapability::Voice);
  talk.front.standing.receiver = talk.front.receiver().sound_paced(pace);
  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();
  talk.front.standing.voice.samples.store(samples, Ordering::Relaxed);

  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;

  talk.rests().await;

  (talk, mine)
}

// A talk in a room a messenger answers, whose next speech comes as the test sends it, `samples` of it so far.
pub(super) async fn coming(samples: usize) -> (Talk, Value, UnboundedSender<Result<Vec<u8>, String>>) {
  let (talk, mine) = sounding(Duration::from_millis(1), 0).await;
  let voice = &talk.front.standing.voice;
  let (pieces, chunks) = unbounded_channel();

  providers::choose(talk.scratch.db(), ROOM, &["road-a".to_owned(), "record".to_owned()])
    .await
    .unwrap();
  *voice.state.lock().unwrap() = "speaking".to_owned();
  voice.grows.store(1 << 30, Ordering::SeqCst);
  *voice.coming.lock().unwrap() = Some(chunks);
  pieces.send(Ok(endless_wav(samples))).unwrap();

  (talk, mine, pieces)
}

// The samples of the next `frames` frames of sound, the notes before them passed over.
pub(super) async fn sound_of(listener: &Listener, frames: usize) -> Vec<u8> {
  let mut heard = Vec::new();
  let mut left = frames;

  while left > 0 {
    if let Out::Sound(frame) = next(listener).await {
      heard.extend_from_slice(&frame[12..]);
      left -= 1;
    }
  }

  heard
}

// Past the end the echoes keep of a line whose last sound has just been heard, one frame after it.
pub(super) async fn past_the_sound() {
  tokio::time::sleep(Duration::from_millis(CHAT_ROUND.group_lane.frame_ms + 1)).await;
}

pub(super) fn seat_of(joined: &Value) -> u32 {
  u32::try_from(joined["seat"].as_u64().unwrap()).unwrap()
}

pub(super) fn supervisor_seat(joined: &Value, agent: &str) -> u64 {
  let seats = joined["groupTalk"]["seats"].as_array().unwrap();

  seats.iter().find(|seat| seat["agentName"] == agent).unwrap()["seat"].as_u64().unwrap()
}

// The next thing told or sounded, what only says how far a sounding line has come passed over.
pub(super) async fn next(listener: &Listener) -> Out {
  loop {
    let out = told(listener).await;

    if !matches!(&out, Out::Note(note) if goes_on(&serde_json::from_str(note).unwrap())) {
      return out;
    }
  }
}

pub(super) async fn told(listener: &Listener) -> Out {
  tokio::time::timeout(Duration::from_secs(20), listener.next())
    .await
    .expect("something to hear")
    .unwrap()
}

// Whether `note` follows a line's start with its place: a line of this server's starts at 0, and one of another
// server's, whose seats are numbered from 2^20 here, with no place.
pub(super) fn goes_on(note: &Value) -> bool {
  let far = note["seat"].as_u64() >= Some(1 << 20);

  note["on"] == true && note["atMs"].as_u64() >= Some(u64::from(!far))
}

// The next note of a line starting or stopping, the sound before it passed over.
pub(super) async fn noted(listener: &Listener) -> (u64, bool) {
  loop {
    if let Out::Note(note) = next(listener).await {
      let note: Value = serde_json::from_str(&note).unwrap();

      return (note["seat"].as_u64().unwrap(), note["on"].as_bool().unwrap());
    }
  }
}

// The next words in progress told to `listener`: the seat saying them and what it says.
pub async fn words_of(listener: &Listener) -> (u64, String) {
  loop {
    if let Out::Note(note) = next(listener).await {
      let note: Value = serde_json::from_str(&note).unwrap();

      if let Some(words) = note["words"].as_str() {
        return (note["seat"].as_u64().unwrap(), words.to_owned());
      }
    }
  }
}

pub(super) async fn silent(listener: &Listener) -> bool {
  tokio::time::timeout(Duration::from_millis(300), listener.next()).await.is_err()
}

impl Talk {
  // A line of `agent`'s in the room, voiced by the briefing numbered as it and queued to be heard.
  pub(super) async fn says(&self, agent: &str, message: i64, words: &str) {
    let line = said_in(ROOM, message, words);

    rows::save_message(self.scratch.db(), &line, Some(agent), None).await.unwrap();
    turns::queue(&self.front.receiver(), ROOM, agent, message, message, words);
  }

  // What the talk session says aloud in the room, as the send tool sends it.
  pub(super) async fn speaks(&self, words: &str) {
    self.speaks_as(AGENT, words).await;
  }

  async fn speaks_as(&self, agent: &str, words: &str) {
    let asker = json!({ "room": ROOM, "agentName": agent, "session": format!("{agent}@live-{ROOM}"),
      "by": format!("chat:{ROOM}") });
    let body = json!({ "asker": asker, "tool": "speak", "input": { "text": words } });
    let (status, answer) = post(&self.front, "/sends", body).await;

    assert_eq!((status, &answer["refusal"]), (StatusCode::OK, &Value::Null), "{answer}");
  }

  async fn number_of(&self, words: &str) -> i64 {
    let asked = Statement::from_sql_and_values(
      DbBackend::Postgres,
      r#"SELECT "message_id" FROM "messages" WHERE "chat_id" = $1 AND "agent_name" = $2
         AND ("text" = $3 OR "transcript" = $3)"#,
      [ROOM.into(), AGENT.into(), words.into()],
    );
    let row = self.scratch.db().query_one(asked).await.unwrap().unwrap();

    row.try_get("", "message_id").unwrap()
  }

  async fn kept_of(&self, message: i64) -> (Option<String>, Option<String>) {
    let asked = Statement::from_sql_and_values(
      DbBackend::Postgres,
      r#"SELECT "kind", "live" FROM "messages" WHERE "chat_id" = $1 AND "message_id" = $2"#,
      [ROOM.into(), message.into()],
    );
    let row = self.scratch.db().query_one(asked).await.unwrap().unwrap();

    (row.try_get("", "kind").unwrap(), row.try_get("", "live").unwrap())
  }

  pub(super) async fn cut_of(&self, words: &str) -> Value {
    let asked = Statement::from_sql_and_values(
      DbBackend::Postgres,
      r#"SELECT "live" FROM "messages" WHERE "chat_id" = $1 AND "transcript" = $2"#,
      [ROOM.into(), words.into()],
    );
    let row = self.scratch.db().query_one(asked).await.unwrap().unwrap();
    let live: String = row.try_get("", "live").unwrap();

    serde_json::from_str::<Value>(&live).unwrap()["cut"].clone()
  }
}

#[tokio::test]
async fn a_slow_seat_loses_its_own_old_sound_alone_and_a_muted_seat_is_not_heard() {
  let (talk, mine) = sounding(Duration::from_millis(1), 0).await;

  let_in(talk.scratch.db(), ROOM, STRANGER, OWNERS_ACCOUNT).await.unwrap();

  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let (_, third) = talk.join(&mine, STRANGER, "Finn").await;
  let receiver = talk.front.receiver();
  let listen = |joined: &Value| sound::listen(&receiver, ROOM, seat_of(joined)).unwrap();
  let (speaker, quick, slow) = (listen(&mine), listen(&theirs), listen(&third));
  let number = |out: Out| match out {
    Out::Sound(frame) => u32::from_le_bytes(frame[4..8].try_into().unwrap()),
    Out::Note(note) => panic!("{note}"),
  };

  for sent in 0..50 {
    sound::spread(&receiver, ROOM, seat_of(&mine), 24_000, &[0; FRAME], false);
    assert_eq!(number(next(&quick).await), sent);
  }

  // Two seconds of sound are kept waiting, a tenth of a second a frame.
  assert_eq!(number(next(&slow).await), 30);
  assert!(silent(&speaker).await, "a seat is not sent its own frames");

  let body = json!({ "account": OWNERS_ACCOUNT, "muted": true });
  let (status, answer) = put(&talk.front, &talk.seat_path(&mine, &mine["seat"]), body).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  sound::spread(&receiver, ROOM, seat_of(&mine), 24_000, &[0; FRAME], false);
  assert!(silent(&quick).await);
}

#[tokio::test]
async fn a_seat_s_socket_is_its_own_account_s_and_its_frames_carry_its_own_seat() {
  let (talk, mine) = sounding(Duration::from_millis(1), 0).await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let listening = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let address = listening.local_addr().unwrap();
  let routes = talk.front.routes.clone();

  tokio::spawn(async move { axum::serve(listening, routes).await });

  let connect = |seat: &Value, account: i64| {
    let path = format!("ws://{address}{}/sound?account={account}", talk.seat_path(&mine, seat));
    let mut request = path.into_client_request().unwrap();

    request
      .headers_mut()
      .insert("authorization", format!("Bearer {TOKEN}").parse().unwrap());
    tokio_tungstenite::connect_async(request)
  };

  assert!(connect(&mine["seat"], GUEST).await.is_err(), "another account's seat");

  let (mut speaking, _) = connect(&mine["seat"], OWNERS_ACCOUNT).await.unwrap();
  let (mut hearing, _) = connect(&theirs["seat"], GUEST).await.unwrap();
  let mut frame = [99_u32, 7, 24_000].iter().flat_map(|part| part.to_le_bytes()).collect::<Vec<u8>>();

  frame.extend_from_slice(&[1; 480]);

  let (mut told, mut got) = (None, None);
  let heard = tokio::time::timeout(Duration::from_secs(20), async {
    loop {
      // Sent until the other socket is up to hear it.
      speaking.send(Message::Binary(frame.clone().into())).await.unwrap();

      if let Ok(Some(message)) = tokio::time::timeout(Duration::from_millis(50), hearing.next()).await {
        match message.unwrap() {
          Message::Text(note) => told = Some(serde_json::from_str::<Value>(&note).unwrap()),
          message => got = Some(message.into_data()),
        }
      }

      if told.is_some()
        && let Some(sound) = got.take()
      {
        break sound;
      }
    }
  })
  .await
  .unwrap();
  // A socket is told who sits and is muted as it opens.
  let told = told.unwrap();
  let seats = told["seats"].as_array().unwrap();

  assert!(
    seats.contains(&json!({ "seat": seat_of(&mine), "muted": false, "deafened": false, "unable": false })),
    "{told}"
  );

  assert_eq!(u32::from_le_bytes(heard[..4].try_into().unwrap()), seat_of(&mine));
  assert_eq!(heard[12..], frame[12..]);

  for text in ["not a note", r#"{"words": "are we all here"}"#] {
    speaking.send(Message::Text(text.into())).await.unwrap();
  }

  let words = tokio::time::timeout(Duration::from_secs(20), async {
    loop {
      if let Message::Text(note) = hearing.next().await.unwrap().unwrap() {
        let note: Value = serde_json::from_str(&note).unwrap();

        if note.get("words").is_some() {
          break note;
        }
      }
    }
  })
  .await
  .unwrap();

  assert_eq!(words, json!({ "seat": seat_of(&mine), "words": "are we all here" }));
}

#[tokio::test]
async fn a_line_said_aloud_is_heard_by_the_seats_and_timed_by_when_it_sounded() {
  let (talk, mine) = sounding(Duration::from_millis(1), 4800).await;

  providers::choose(talk.scratch.db(), ROOM, &["record".to_owned(), "road-a".to_owned()])
    .await
    .unwrap();

  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  talk.speaks("The bench is free today.").await;

  let seat = supervisor_seat(&mine, AGENT);

  assert_eq!(noted(&listener).await, (seat, true));

  let Out::Sound(frame) = next(&listener).await else { panic!("no sound") };

  assert_eq!(u64::from(u32::from_le_bytes(frame[..4].try_into().unwrap())), seat);
  assert_eq!(frame.len(), 12 + PIECE);
  assert_eq!(noted(&listener).await, (seat, false));

  let briefed = talk.front.standing.voice.briefed().pop().unwrap();

  assert_eq!((briefed.plays, briefed.talk_account), (false, Some(OWNERS_ACCOUNT)));
}

#[tokio::test]
async fn supervisors_are_heard_one_at_a_time_and_only_so_many_before_a_person_speaks() {
  let (talk, mine) = sounding(Duration::from_millis(5), 7200).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  let (first, second) = (supervisor_seat(&mine, AGENT), supervisor_seat(&mine, OTHER));

  for (at, agent) in [AGENT, OTHER, AGENT, OTHER, AGENT].into_iter().enumerate() {
    talk.says(agent, 100 + at as i64, "Here is what I found about it.").await;
  }

  for seat in [first, second, first, second] {
    assert_eq!(noted(&listener).await, (seat, true));
    assert_eq!(noted(&listener).await, (seat, false), "the next waits for this one's end");
  }

  assert!(silent(&listener).await, "the fifth waits for a person");

  talk.part(&mine, 1, "go on then, all of you").await;

  assert_eq!(noted(&listener).await, (first, true));

  let (kind, live) = talk.kept_of(104).await;

  assert!(kind.is_some() && live.is_some(), "a heard line is timed");
}

#[tokio::test]
async fn no_line_begins_while_a_person_is_being_heard() {
  let (talk, mine) = sounding(Duration::from_millis(1), 4800).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  let heard = |on: bool| {
    let body = json!({ "talk": mine["talk"], "on": on });

    put_json(&talk, format!("/rooms/{ROOM}/live-hearing"), body)
  };

  heard(true).await;
  talk.says(AGENT, 100, "Here is what I found about it.").await;
  assert!(silent(&listener).await);
  heard(false).await;
  assert_eq!(noted(&listener).await, (supervisor_seat(&mine, AGENT), true));
}

pub(super) async fn put_json(talk: &Talk, path: String, body: Value) {
  let (status, answer) = put(&talk.front, &path, body).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test]
async fn a_person_speaking_over_a_line_stops_it_and_how_far_it_was_heard_is_kept() {
  let (talk, mine) = sounding(Duration::from_millis(20), FRAME * 100).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  let seat = supervisor_seat(&mine, AGENT);
  let line = "The afternoon train leaves from the second platform.";
  let echoed = "train leaves from the second platform";

  talk.front.standing.models.answering(Verdict::Stop);

  talk.says(AGENT, 100, line).await;
  assert_eq!(noted(&listener).await, (seat, true));

  talk.part(&mine, 1, echoed).await;
  assert_eq!(talk.lines_saying(echoed).await, 0, "its own voice heard back is no one's words");

  for _ in 0..3 {
    assert!(matches!(next(&listener).await, Out::Sound(_)), "and it goes on");
  }

  // Too short to be told apart from the line, and too unclear to read: neither stops it.
  talk.part(&mine, 3, "platform").await;
  let doubted = json!({ "type": "part", "id": 4, "text": "", "wordsSure": false, "from": 0, "to": 33_600,
    "more": false, "timings": {}, "speaker": null });

  talk.posts(&mine, doubted).await;

  for _ in 0..3 {
    assert!(matches!(next(&listener).await, Out::Sound(_)), "a piece of its own voice stops nothing");
  }

  let words = "wait, I meant tomorrow morning";

  talk.part(&mine, 2, words).await;
  assert_eq!(noted(&listener).await, (seat, false));
  assert!(silent(&listener).await);
  assert_eq!(talk.cut_of(words).await["messageId"], 100);
}

#[tokio::test]
async fn words_said_while_a_line_waits_for_more_of_its_sound_stop_it() {
  let (talk, mine, _pieces) = coming(FRAME * 6).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  let words = "The afternoon train leaves from the second platform.";
  let over = "wait, I meant tomorrow morning";

  talk.front.standing.models.answering(Verdict::Stop);

  talk.speaks(words).await;
  assert!(noted(&listener).await.1);
  // Six tenths of a second twice over, in the hundredths a line goes out in.
  sound_of(&listener, 120).await;
  past_the_sound().await;
  talk.part(&mine, 1, over).await;

  assert!(!noted(&listener).await.1);
  talk.front.receiver().sends().done().await;
  assert_eq!(talk.cut_of(over).await["messageId"], talk.number_of(words).await);
}

#[tokio::test]
async fn words_said_after_all_of_a_line_went_out_cut_nothing() {
  // The pace holds the line on the air long after its one frame, a hundredth of a second of sound.
  let (talk, mine) = sounding(Duration::from_secs(30), FRAME / 20).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  let over = "wait, I meant tomorrow morning";

  talk.front.standing.models.answering(Verdict::Stop);

  talk.says(AGENT, 100, "The afternoon train leaves from the second platform.").await;
  assert!(noted(&listener).await.1);
  sound_of(&listener, 1).await;
  past_the_sound().await;
  talk.part(&mine, 1, over).await;

  assert_eq!(talk.cut_of(over).await, Value::Null);
}

#[tokio::test]
async fn another_microphone_s_copy_is_dropped_and_other_words_and_short_answers_are_kept() {
  let (talk, mine) = sounding(Duration::from_millis(1), 0).await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let words = "shall we move the meeting to friday";

  talk.part(&mine, 1, words).await;
  talk.part(&theirs, 2, "move the meeting to friday").await;
  talk.part(&theirs, 3, "I cannot make it on friday, sorry").await;
  talk.part(&mine, 4, "yes").await;
  talk.part(&theirs, 5, "yes").await;
  talk.rests().await;

  assert_eq!(talk.lines_saying(words).await, 1);
  assert_eq!(talk.lines_saying("move the meeting to friday").await, 0);
  assert_eq!(talk.lines_saying("I cannot make it on friday, sorry").await, 1);
  assert_eq!(talk.lines_saying("yes").await, 2);
}

#[test]
fn an_ogg_opus_speech_is_decoded_to_its_own_length() {
  let mut encoder = opus_pure::OpusEncoder::new(24_000, 1, opus_pure::Application::Voip).unwrap();
  let head = opus_pure::OpusHead::for_encoder(&encoder, 24_000);
  let mut writer = opus_pure::OggOpusWriter::new(Vec::new(), head).unwrap();
  let mut packet = vec![0_u8; 4000];

  for _ in 0..50 {
    let size = encoder.encode_s16(&[500; 480], 480, &mut packet).unwrap();

    writer.write_packet(&packet[..size]).unwrap();
  }

  let ogg = writer.finish().unwrap();
  let heard = Arc::new(std::sync::atomic::AtomicUsize::new(0));
  let counted = heard.clone();

  decode("audio/ogg", ogg.as_slice(), move |rate, samples| {
    assert_eq!(rate, 24_000);
    counted.fetch_add(samples.len(), Ordering::Relaxed);
    true
  })
  .unwrap();

  let heard = heard.load(Ordering::Relaxed);

  assert!((23_000..=24_000).contains(&heard), "{heard} samples of a second");
}

#[tokio::test]
async fn a_line_is_heard_while_its_sound_is_made_and_goes_to_no_messenger_when_it_is_whole() {
  let (talk, mine, pieces) = coming(FRAME * 3 / 2).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  let words = "The library closes at eight tonight.";

  talk.speaks(words).await;
  assert!(noted(&listener).await.1);
  assert!(matches!(next(&listener).await, Out::Sound(_)), "heard before the rest is made");

  talk.front.standing.voice.states.lock().unwrap().insert(1, "done".to_owned());
  drop(pieces);
  assert!(!noted(&listener).await.1);
  talk.front.receiver().sends().done().await;
  assert!(talk.chat.sent().is_empty(), "{:?}", talk.chat.sent());
}

#[tokio::test]
async fn a_line_cut_while_its_sound_is_made_stops_the_making_and_stays_written() {
  let (talk, mine, _pieces) = coming(FRAME * 3 / 2).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  let words = "The afternoon train leaves from the second platform.";
  let over = "wait, I meant tomorrow morning";

  talk.front.standing.models.answering(Verdict::Stop);

  talk.speaks(words).await;
  assert!(noted(&listener).await.1);
  talk.part(&mine, 1, over).await;

  talk.front.receiver().sends().done().await;

  let line = talk.number_of(words).await;
  let (_, live) = talk.kept_of(line).await;

  assert!(talk.chat.sent().is_empty(), "{:?}", talk.chat.sent());
  assert_eq!(talk.front.standing.voice.stopped(), [1]);
  assert_eq!(talk.cut_of(over).await["messageId"], line);
  assert!(live.is_some_and(|live| live.contains("spokeAt")), "still timed by when it was heard");
}

#[tokio::test]
async fn a_talk_s_lines_are_one_talk_s_to_the_voice_and_the_one_called_first_goes_ahead_of_those_behind() {
  let (talk, mine) = sounding(Duration::from_millis(1), 4800).await;

  talk.part(&mine, 1, "Ari, what did you find?").await;
  talk.rests().await;
  talk.part(&mine, 2, "Ben, and what about you?").await;
  talk.rests().await;
  // No line begins while a person is heard, so both stand waiting.
  put_json(
    &talk,
    format!("/rooms/{ROOM}/live-hearing"),
    json!({ "talk": mine["talk"], "on": true }),
  )
  .await;
  talk.speaks_as(OTHER, "The second shelf holds the maps.").await;
  talk.speaks_as(AGENT, "I found the old timetable.").await;

  let briefed = talk.front.standing.voice.briefed();
  let name = format!("{ROOM}-g{}", mine["groupTalk"]["talkId"]);

  assert_eq!(
    briefed.iter().map(|one| one.talk.clone()).collect::<Vec<_>>(),
    [Some(name.clone()), Some(name)]
  );
  assert_eq!(briefed[0].ahead_of, [] as [i64; 0]);
  assert_eq!(briefed[1].ahead_of, [1]);
}

#[tokio::test]
async fn a_line_whose_sound_runs_out_is_gathered_again_and_goes_on_with_nothing_lost() {
  let (talk, mine, pieces) = coming(FRAME / 4).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  // Each piece's bytes tell it apart, the first being the ones the sound's head came with.
  let piece = |mark: u8, samples: usize| vec![mark; samples * 2];
  let send = |mark: u8, samples: usize| pieces.send(Ok(piece(mark, samples))).unwrap();

  talk.speaks("The ferry to the island sails at noon.").await;
  assert!(silent(&listener).await, "too little to begin with");
  send(2, FRAME * 5 / 4);

  let mut heard = sound_of(&listener, 30).await;

  assert!(silent(&listener).await, "run out");
  send(3, FRAME / 2);
  assert!(silent(&listener).await, "not sent in scraps");
  send(4, FRAME * 3 / 2);
  heard.extend(sound_of(&listener, 40).await);
  send(5, FRAME / 4);
  drop(pieces);
  heard.extend(sound_of(&listener, 5).await);

  let sent = [
    piece(1, FRAME / 4),
    piece(2, FRAME * 5 / 4),
    piece(3, FRAME / 2),
    piece(4, FRAME * 3 / 2),
  ]
  .concat();

  assert_eq!(heard, [sent, piece(5, FRAME / 4)].concat());
}

#[tokio::test]
async fn a_line_shorter_than_what_is_gathered_is_heard_to_its_end() {
  let (talk, mine, pieces) = coming(FRAME / 4).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();

  talk.speaks("Yes.").await;
  drop(pieces);

  assert_eq!(sound_of(&listener, 5).await, vec![1; FRAME / 2]);
}

// The receiver's road over UDP, on the loopback address.
async fn udp_road(talk: &Talk) {
  let road = SoundUdp::bind(&Sound::default(), Limits::default(), Some(LOOPBACK)).await.unwrap();

  talk.front.receiver().hold_sound_udp(road);
}

// The seat `joined` connected over UDP, its microphone saying `microphone` all along.
async fn over_udp(talk: &Talk, mine: &Value, joined: &Value, account: i64, microphone: i16) -> Peer {
  let offering = Offering::new(2).await;
  let talk_id = mine["groupTalk"]["talkId"].as_i64().unwrap();
  let answer =
    udp::offer(&talk.front.receiver(), ROOM, talk_id, seat_of(joined), account, &offering.offer).await;

  assert_eq!(answer["udp"], "answer", "{answer}");
  offering.answered(answer["sdp"].as_str().unwrap(), Some(packet(microphone)))
}

// A frame off the websocket with its rate, loud or not.
fn framed(out: Out) -> (u32, bool) {
  let Out::Sound(frame) = out else { return (0, false) };
  let loud = frame[12..]
    .as_chunks::<2>()
    .0
    .iter()
    .any(|&two| i16::from_le_bytes(two).unsigned_abs() > 1000);

  (u32::from_le_bytes(frame[8..12].try_into().unwrap()), loud)
}

// What the seat's websocket says, a loud tenth of a second at 16 kHz.
fn says_over_websocket(talk: &Talk, joined: &Value) {
  let loud: Vec<u8> = 8000_i16.to_le_bytes().into_iter().cycle().take(3200).collect();

  sound::spread(&talk.front.receiver(), ROOM, seat_of(joined), 16_000, &loud, false);
}

// The seat `from` speaking over its websocket until the peer hears it.
async fn until_heard(talk: &Talk, from: &Value, peer: &mut Peer) {
  tokio::time::timeout(WITHIN, async {
    loop {
      says_over_websocket(talk, from);

      if let Ok(Some((_, opus))) = tokio::time::timeout(Duration::from_millis(100), peer.heard.recv()).await
        && sounds(&opus)
      {
        return;
      }
    }
  })
  .await
  .expect("the peer hears the other seat");
}

// Everything on its way passed over, until nothing comes for a while.
async fn drained<T>(mut next: impl AsyncFnMut() -> Option<T>) {
  tokio::time::timeout(WITHIN, async {
    while let Ok(Some(_)) = tokio::time::timeout(Duration::from_millis(300), next()).await {}
  })
  .await
  .expect("the sound stops");
}

#[tokio::test]
async fn a_udp_seat_and_a_websocket_seat_hear_each_other_and_a_muted_udp_seat_nobody() {
  let (talk, mine) = sounding(Duration::from_millis(1), 0).await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let receiver = talk.front.receiver();
  let listener = sound::listen(&receiver, ROOM, seat_of(&theirs)).unwrap();
  let own = sound::listen(&receiver, ROOM, seat_of(&mine)).unwrap();

  udp_road(&talk).await;

  let mut peer = over_udp(&talk, &mine, &mine, OWNERS_ACCOUNT, 8000).await;

  // Decoded from the packets, at the rate the websocket is sent.
  while framed(next(&listener).await) != (24_000, true) {}

  until_heard(&talk, &theirs, &mut peer).await;
  drained(async || Some(own.next().await)).await;
  says_over_websocket(&talk, &theirs);
  assert!(silent(&own).await, "one road to a listener");

  let body = json!({ "account": OWNERS_ACCOUNT, "muted": true });
  let (status, answer) = put(&talk.front, &talk.seat_path(&mine, &mine["seat"]), body).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  drained(async || Some(listener.next().await)).await;
}

#[tokio::test]
async fn a_speaker_s_two_roads_are_heard_once_and_the_websocket_goes_on_as_udp_stops() {
  let (talk, mine) = sounding(Duration::from_millis(1), 0).await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let receiver = talk.front.receiver();
  let listener = sound::listen(&receiver, ROOM, seat_of(&theirs)).unwrap();
  let own = sound::listen(&receiver, ROOM, seat_of(&mine)).unwrap();

  udp_road(&talk).await;

  let peer = over_udp(&talk, &mine, &mine, OWNERS_ACCOUNT, 8000).await;

  while framed(next(&listener).await).0 != 24_000 {}

  for _ in 0..20 {
    says_over_websocket(&talk, &mine);
    assert_eq!(framed(next(&listener).await).0, 24_000, "the websocket's copy is not passed on");
  }

  drop(peer);
  tokio::time::timeout(WITHIN, async {
    loop {
      says_over_websocket(&talk, &mine);

      if let Ok(Some(out)) = tokio::time::timeout(Duration::from_millis(100), listener.next()).await
        && framed(out).0 == 16_000
      {
        return;
      }
    }
  })
  .await
  .expect("the websocket's sound goes on");

  // The seat whose UDP stopped hears the other one over its websocket again.
  drained(async || Some(own.next().await)).await;
  tokio::time::timeout(WITHIN, async {
    loop {
      says_over_websocket(&talk, &theirs);

      if let Ok(Some(Out::Sound(_))) = tokio::time::timeout(Duration::from_millis(100), own.next()).await {
        return;
      }
    }
  })
  .await
  .expect("it hears over the websocket");
}

#[tokio::test]
async fn a_cut_line_comes_no_more_over_udp_and_a_left_seat_s_connection_closes() {
  let (talk, mine) = sounding(Duration::from_millis(20), FRAME * 100).await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;

  udp_road(&talk).await;

  let mut peer = over_udp(&talk, &mine, &theirs, GUEST, 0).await;

  // Heard by the server, which sends this way from then.
  until_heard(&talk, &mine, &mut peer).await;
  drained(async || peer.heard.recv().await).await;
  talk.front.standing.models.answering(Verdict::Stop);
  talk.says(AGENT, 100, "The afternoon train leaves from the second platform.").await;

  for _ in 0..20 {
    tokio::time::timeout(WITHIN, peer.heard.recv())
      .await
      .expect("the line is heard")
      .unwrap();
  }

  talk.part(&mine, 1, "wait, I meant tomorrow morning").await;
  drained(async || peer.heard.recv().await).await;

  assert!(talk.leave(&mine, GUEST, &theirs["seat"]).await.is_success());
  tokio::time::timeout(WITHIN, async { while peer.heard.recv().await.is_some() {} })
    .await
    .expect("the connection closes");
}

// The next answer about UDP on the seat's socket, everything else it is sent passed over.
async fn answered<S>(socket: &mut S) -> Value
where
  S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
  tokio::time::timeout(WITHIN, async {
    loop {
      if let Message::Text(word) = socket.next().await.unwrap().unwrap() {
        let word: Value = serde_json::from_str(&word).unwrap();

        if word.get("udp").is_some() {
          return word;
        }
      }
    }
  })
  .await
  .expect("an answer about UDP")
}

#[tokio::test]
async fn a_seat_s_socket_connects_it_over_udp_keeps_it_while_closed_and_lets_it_go() {
  let (talk, mine) = sounding(Duration::from_millis(1), 0).await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let listening = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let address = listening.local_addr().unwrap();
  let routes = talk.front.routes.clone();

  udp_road(&talk).await;
  tokio::spawn(async move { axum::serve(listening, routes).await });

  let connect = async || {
    let path = talk.seat_path(&mine, &mine["seat"]);
    let mut request = format!("ws://{address}{path}/sound?account={OWNERS_ACCOUNT}")
      .into_client_request()
      .unwrap();

    request
      .headers_mut()
      .insert("authorization", format!("Bearer {TOKEN}").parse().unwrap());
    tokio_tungstenite::connect_async(request).await.unwrap().0
  };
  let said = |word: Value| Message::Text(word.to_string().into());
  let mut socket = connect().await;
  let offering = Offering::new(2).await;

  socket.send(said(json!({ "udp": "ask" }))).await.unwrap();

  let ready = answered(&mut socket).await;

  assert_eq!((&ready["udp"], ready["stun"].is_array()), (&json!("ready"), true), "{ready}");
  socket.send(said(json!({ "udp": "offer", "sdp": offering.offer }))).await.unwrap();

  let answer = answered(&mut socket).await;

  assert_eq!(answer["udp"], "answer", "{answer}");

  let mut peer = offering.answered(answer["sdp"].as_str().unwrap(), Some(packet(0)));

  until_heard(&talk, &theirs, &mut peer).await;
  socket.close(None).await.unwrap();
  tokio::time::timeout(WITHIN, async { while socket.next().await.is_some() {} })
    .await
    .expect("the socket closes");
  drained(async || peer.heard.recv().await).await;
  until_heard(&talk, &theirs, &mut peer).await;

  let mut socket = connect().await;

  socket.send(said(json!({ "udp": "off" }))).await.unwrap();
  tokio::time::timeout(WITHIN, async { while peer.heard.recv().await.is_some() {} })
    .await
    .expect("the connection closes");
}

#[tokio::test]
async fn a_voice_mark_is_told_in_words_to_a_seat_that_hears_it_over_udp() {
  let (talk, mine) = sounding(Duration::from_millis(1), 0).await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let receiver = talk.front.receiver();
  let own = sound::listen(&receiver, ROOM, seat_of(&mine)).unwrap();

  udp_road(&talk).await;

  let mut peer = over_udp(&talk, &mine, &mine, OWNERS_ACCOUNT, 0).await;
  let speaker = seat_of(&theirs);
  let loud: Vec<u8> = 8000_i16.to_le_bytes().into_iter().cycle().take(3200).collect();

  until_heard(&talk, &theirs, &mut peer).await;

  // Its socket was told whose sound the line carries, by which it sets how loud that is.
  assert_eq!(line_told(&own).await["seat"], json!(speaker));
  drained(async || Some(own.next().await)).await;

  for voiced in [true, false] {
    sound::spread(&receiver, ROOM, speaker, 16_000, &loud, voiced);

    let told = tokio::time::timeout(WITHIN, own.next()).await.expect("the mark is told");
    let Some(Out::Note(note)) = told else { panic!("sound over the websocket: {told:?}") };
    let note: Value = serde_json::from_str(&note).unwrap();

    assert_eq!(note["voiced"], json!({ "seat": speaker, "on": voiced }));
  }

  // A socket made again is told anew whose sound each line carries, the connection having stayed.
  let again = sound::listen(&receiver, ROOM, seat_of(&mine)).unwrap();

  assert_eq!(line_told(&again).await["seat"], json!(speaker));
}

// The next word of which seat a line carries, everything else the socket is sent passed over.
async fn line_told(listener: &Listener) -> Value {
  loop {
    let told = tokio::time::timeout(WITHIN, listener.next()).await.expect("the line is told");

    if let Some(Out::Note(note)) = told {
      let note: Value = serde_json::from_str(&note).unwrap();

      if note["udp"] == json!("seat") {
        return note;
      }
    }
  }
}

#[tokio::test]
async fn what_a_seat_is_saying_reaches_the_members_and_no_guest_and_is_cleared_with_the_seat() {
  let (talk, mine) = sounding(Duration::from_millis(1), 0).await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let (_, invited) = link(&talk, &mine, OWNERS_ACCOUNT).await;
  let (status, guest) = sits(&talk, invited["token"].as_str().unwrap(), "Gale", "").await;

  assert_eq!(status, StatusCode::OK, "{guest}");

  let receiver = talk.front.receiver();
  let listen = |joined: &Value| sound::listen(&receiver, ROOM, seat_of(joined)).unwrap();
  let say = |joined: &Value, words: &str| sound::say(&receiver, ROOM, seat_of(joined), words);
  let (own, member, outsider) = (listen(&mine), listen(&theirs), listen(&guest));
  let seat = u64::from(seat_of(&mine));

  // Only the latest telling waits for a seat that has not read the one before.
  say(&mine, "the ferry");
  say(&mine, "the ferry leaves at noon");

  for ear in [&own, &member] {
    assert_eq!(words_of(ear).await, (seat, "the ferry leaves at noon".to_owned()));
    assert!(silent(ear).await);
  }

  assert!(silent(&outsider).await, "a guest is told nothing of the room");

  say(&guest, "hello from outside");

  for ear in [&own, &member, &outsider] {
    assert_eq!(words_of(ear).await, (u64::from(seat_of(&guest)), "hello from outside".to_owned()));
  }

  let most = CHAT_ROUND.group_lane.words_most;

  say(&mine, &format!("{}the end", "a ".repeat(most)));

  let (_, long) = words_of(&member).await;

  assert!(long.chars().count() == most && long.ends_with("the end"), "{long}");

  let body = json!({ "account": OWNERS_ACCOUNT, "muted": true });
  let (status, answer) = put(&talk.front, &talk.seat_path(&mine, &mine["seat"]), body).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  assert_eq!(words_of(&member).await, (seat, String::new()));

  say(&mine, "said while muted");
  assert!(silent(&member).await);
}

#[tokio::test]
async fn words_another_microphone_hears_back_are_not_shared_and_the_first_speaker_s_line_stays() {
  let (talk, mine) = sounding(Duration::from_millis(1), 0).await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let receiver = talk.front.receiver();
  let say = |joined: &Value, words: &str| sound::say(&receiver, ROOM, seat_of(joined), words);
  let member = sound::listen(&receiver, ROOM, seat_of(&theirs)).unwrap();
  let words = "shall we move the meeting to friday";

  say(&mine, "shall we move the meeting");
  words_of(&member).await;
  say(&theirs, "move the meeting");
  assert!(silent(&member).await, "its own microphone's copy");

  // The first to speak goes on being shown though the copy says the same.
  say(&mine, words);
  assert_eq!(words_of(&member).await, (u64::from(seat_of(&mine)), words.to_owned()));

  talk.part(&mine, 1, words).await;
  talk.rests().await;
  assert_eq!(talk.lines_saying(words).await, 1);

  // A seat that never said it stopped, and now copies one who has spoken since, is no earlier than them.
  let reply = "the harbour office opens late";

  say(&theirs, reply);
  assert_eq!(words_of(&member).await.1, reply);
  say(&mine, "harbour office opens late");
  assert_eq!(words_of(&member).await, (u64::from(seat_of(&mine)), String::new()));
  say(&theirs, &format!("{reply} on fridays"));
  assert_eq!(words_of(&member).await.1, format!("{reply} on fridays"));
}

#[tokio::test]
async fn a_seat_s_words_go_with_its_socket_and_an_old_one_takes_none_of_the_new_one_s() {
  let (talk, mine) = sounding(Duration::from_millis(1), 0).await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let receiver = talk.front.receiver();
  let seat = seat_of(&mine);
  let member = sound::listen(&receiver, ROOM, seat_of(&theirs)).unwrap();
  let first = sound::listen(&receiver, ROOM, seat).unwrap();

  sound::say(&receiver, ROOM, seat, "one moment");
  words_of(&member).await;

  let second = sound::listen(&receiver, ROOM, seat).unwrap();

  assert_eq!(words_of(&member).await, (u64::from(seat), String::new()));

  sound::say(&receiver, ROOM, seat, "as I was saying");
  words_of(&member).await;
  sound::unlisten(&receiver, ROOM, seat, &first);
  assert!(silent(&member).await);
  sound::unlisten(&receiver, ROOM, seat, &second);
  assert_eq!(words_of(&member).await, (u64::from(seat), String::new()));
}
