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
use bmo_receiver::group_talk::decode::decode;
use bmo_receiver::group_talk::sound::{self, Listener, Out};
use bmo_receiver::group_talk::turns;
use bmo_receiver::receiver::rows;
use bmo_receiver::roads::providers;
use receiver_policy::chat_round::CHAT_ROUND;

use crate::integration::common::helpers::said_in;
use crate::integration::common::queue::{TOKEN, post, put};
use crate::integration::common::units::{AGENT, OWNERS_ACCOUNT, endless_wav};
use crate::integration::group_doors::{link, sits};
use crate::integration::group_talks::{GUEST, NEVER, OTHER, ROOM, STRANGER, Talk, talk};

pub(super) const FRAME: usize = 4800;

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
  assert_eq!(frame.len(), 12 + FRAME);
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
  let (talk, mine, pieces) = coming(FRAME).await;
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
  let (talk, mine, _pieces) = coming(FRAME).await;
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
  send(2, FRAME * 3 / 4);

  let mut heard = sound_of(&listener, 2).await;

  assert!(silent(&listener).await, "run out");
  send(3, FRAME / 2);
  assert!(silent(&listener).await, "not sent in scraps");
  send(4, FRAME * 3 / 2);
  heard.extend(sound_of(&listener, 4).await);
  send(5, FRAME / 4);
  drop(pieces);
  heard.extend(sound_of(&listener, 1).await);

  let sent = [
    piece(1, FRAME / 4),
    piece(2, FRAME * 3 / 4),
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

  assert_eq!(sound_of(&listener, 1).await, vec![1; FRAME / 2]);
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
