//! A talk of several shared between servers (docs/messages.md, 「The talk of several」): connected with no centre,
//! its sound and state encrypted, its words kept on each as one message and answered once, going on when a server
//! drops.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::http::StatusCode;
use bmo_chat_client::{ChatSend, FileBody};
use bmo_receiver::chat::around::Around;
use bmo_receiver::chat::reply::{Origin, OutgoingReply, send_reply};
use bmo_receiver::chat::runner::Runner;
use bmo_receiver::config::Sound;
use bmo_receiver::federation::{outbox, store, talks};
use bmo_receiver::group_talk::mesh::{self, Note, Step, Theirs};
use bmo_receiver::group_talk::sound::{self, Listener, Out};
use bmo_receiver::group_talk::turns;
use bmo_receiver::group_talk::{self, Change};
use bmo_receiver::now_ms;
use bmo_receiver::receiver::Receiver;
use bmo_receiver::receiver::rows;
use bmo_receiver::roads::providers::{Carried, Delivery, SaidBy};
use bmo_receiver::sound_udp::{Limits, Owner, Reach, SoundUdp};
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_ports::agency::Said;
use serde_json::{Value, json};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::integration::common::Scratch;
use crate::integration::common::federation::*;
use crate::integration::common::helpers::{said_in, timings, until};
use crate::integration::common::peer::{LOOPBACK, Offering};
use crate::integration::common::session::StandInSession;
use crate::integration::common::units::{
  AGENT, StandInChat, endless_wav, owned_by, registration, unrun, woken,
};
use crate::integration::group_reach::{line_note, until_over};
use crate::integration::group_sound::{next, past_the_sound, sound_of, words_of};
use crate::integration::group_talks::{NEVER, OTHER};

const AWAY: Duration = Duration::from_secs(1);
const SOON: Duration = Duration::from_millis(200);
const PACE: Duration = Duration::from_millis(2);

pub struct Talking {
  pub on: Server,
  session: Arc<StandInSession>,
  runner: Runner,
  pub account: i64,
  pub room: i64,
  pub joined: Value,
}

// A server whose account `account` owns the supervisors named, each able to talk.
async fn talking(account: i64, supervisors: &[(&str, &str)]) -> Talking {
  talking_over(account, supervisors, vec![]).await
}

// The same, over the chat services given.
pub async fn talking_over(
  account: i64,
  supervisors: &[(&str, &str)],
  chats: Vec<Arc<StandInChat>>,
) -> Talking {
  talking_kept(account, supervisors, chats, AWAY).await
}

// The same, a talk that nobody sits in held for `grace`.
async fn talking_kept(
  account: i64,
  supervisors: &[(&str, &str)],
  chats: Vec<Arc<StandInChat>>,
  grace: Duration,
) -> Talking {
  let scratch = Scratch::new().await;

  crate::integration::common::session::no_stages(scratch.db()).await;

  let on = server_of(scratch, |db, data_root| {
    let chats = chats.into_iter().map(|chat| chat as _).collect();
    let mut standing = woken(unrun(db, data_root, chats, crate::integration::common::units::deployment()));

    standing.receiver = standing
      .receiver
      .keeping_talks_for(grace, NEVER)
      .keeping_lost_talks_for(AWAY)
      .asking_after(SOON)
      .sound_paced(PACE);
    *standing.voice.state.lock().unwrap() = "done".to_owned();
    // A second of speech, so a line lasts long enough for another to be heard over it.
    standing.voice.samples.store(24_000, Ordering::Relaxed);
    standing
  })
  .await;
  let session = Arc::new(StandInSession::new(AGENT, "ready"));
  let receiver = on.receiver.clone();
  let runner = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings(), AGENT);
  let registered = supervisors.iter().map(|(name, label)| {
    let mut agent = owned_by(registration(name, label, vec![], None), account);

    agent.row.insert("liveOn".to_owned(), json!(true));
    agent.row.insert("voice".to_owned(), json!("tester"));
    agent
  });

  on.standing.agency.registering(registered.collect());
  on.standing.agency.carrying_on(session.clone());
  *on.standing.agency.saying.lock().unwrap() = Some(Said::Delivered);
  receiver.hold_runner(Arc::new(runner.clone()));
  outbox::keep(receiver);

  Talking {
    on,
    session,
    runner,
    account,
    room: 0,
    joined: Value::Null,
  }
}

impl Talking {
  pub async fn supervised(&self, names: &[&str]) {
    for name in names {
      rows::add_supervisor(self.on.receiver.db(), self.room, name).await.unwrap();
    }
  }

  async fn asks(&self, path: &str, mut body: Value) -> (StatusCode, Value) {
    body["account"] = json!(self.account);
    let path = format!("/rooms/{}{path}", self.room);

    post(&self.on, &path, body).await
  }

  pub async fn starts(&mut self, name: &str) {
    let (status, answer) = self.asks("/group-talks", json!({ "name": name })).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    self.joined = answer;
  }

  async fn posts(&self, id: u64, heard: Value) {
    let part = |name: &str, value: &str| {
      format!("--line\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
    };
    let mut told = json!({ "type": "part", "id": id, "from": 0, "to": 33_600, "more": false, "timings": {}, "speaker": null });

    for (key, value) in heard.as_object().unwrap() {
      told[key.as_str()] = value.clone();
    }

    let body = format!(
      "{}{}--line\r\ncontent-disposition: form-data; name=\"file\"; filename=\"part.wav\"\r\n\
       content-type: audio/wav\r\n\r\nRIFF-sound\r\n--line--\r\n",
      part("talk", self.joined["talk"].as_str().unwrap()),
      part("part", &told.to_string()),
    );
    let path = format!("/rooms/{}/live-parts?by={}", self.room, self.account);
    let kind = "multipart/form-data; boundary=line";
    let (status, answer) = asked(&self.on, "POST", &path, kind, body).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
  }

  pub async fn says(&self, id: u64, text: &str) {
    self.posts(id, json!({ "text": text })).await;
  }

  // The prompts of `agent`'s talk session here that hold `words`.
  pub fn carried(&self, agent: &str, words: &str) -> usize {
    let session = format!("{agent}@live-{}", self.room);
    let sent = self.session.carried().into_iter();

    sent.filter(|(to, prompt)| *to == session && prompt.contains(words)).count()
  }

  // A line of this server's `agent`, kept in the room and queued to be heard.
  async fn answers(&self, agent: &str, message: i64, words: &str) {
    self.answers_over(&self.on.receiver, agent, message, words).await;
  }

  // The same, played by `receiver`, which is this server's.
  pub(super) async fn answers_over(&self, receiver: &Receiver, agent: &str, message: i64, words: &str) {
    let line = said_in(self.room, message, words);

    rows::save_message(self.on.receiver.db(), &line, Some(agent), None).await.unwrap();
    turns::queue(receiver, self.room, agent, message, message, words);
  }

  // What `agent` says in the room, sent from the session named, as the send tool sends it.
  pub async fn sends_from(&self, session: &str, agent: &str, words: &str) {
    self.replies_from(session, agent, words, false).await;
  }

  // The same, as a line `agent` speaks aloud in the talk.
  pub async fn says_aloud(&self, agent: &str, words: &str) {
    self.replies_from(&format!("{agent}@live-{}", self.room), agent, words, true).await;
  }

  async fn replies_from(&self, session: &str, agent: &str, words: &str, in_talk: bool) {
    let reply = OutgoingReply {
      agent: Some(agent.to_owned()),
      chat_id: self.room,
      text: words.to_owned(),
      reply_to: None,
      via: None,
      round_started_at: None,
      round: None,
      asked_at: None,
      answers_sender: None,
      spoken: None,
      in_talk,
      speech_key: None,
      send: None,
      unread: Vec::new(),
      ready: None,
      origin: Some(Origin {
        round_lane: session.to_owned(),
        lane: agent.to_owned(),
        round_chat: self.room,
      }),
      let_go: None,
    };

    send_reply(&self.on.receiver, &reply).await.unwrap();
    self.on.delivers().await;
  }

  pub async fn rests(&self) {
    until("the rounds' end", || self.runner.idle() && !self.session.working()).await;
  }

  // The other servers' seats by the names they are shown by.
  fn far(&self) -> Vec<String> {
    let mut names: Vec<String> = self
      .on
      .receiver
      .group_talks()
      .far(self.room)
      .into_iter()
      .map(|far| far.theirs.name)
      .collect();

    names.sort();
    names
  }

  async fn leaves_by_choice(&self) {
    let talk = &self.joined["groupTalk"]["talkId"];
    let path = format!("/rooms/{}/group-talks/{talk}/seats/{}", self.room, self.seat());
    let body = json!({ "account": self.account, "chosen": true }).to_string();
    let (status, answer) = asked(&self.on, "DELETE", &path, "application/json", body).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
  }

  fn talks(&self) -> bool {
    self.on.receiver.group_talks().stands(self.room)
  }

  async fn open_rows(&self) -> i64 {
    let sql = format!(
      r#"SELECT count(*) AS "n" FROM "group_talks" WHERE "chat_id" = {} AND "ended_at" IS NULL"#,
      self.room
    );

    counted(&self.on, sql).await
  }

  pub fn seat(&self) -> u32 {
    u32::try_from(self.joined["seat"].as_u64().unwrap()).unwrap()
  }

  pub fn ear(&self) -> Arc<Listener> {
    sound::listen(&self.on.receiver, self.room, self.seat()).unwrap()
  }

  fn speaks(&self, sample: u8) {
    sound::spread(&self.on.receiver, self.room, self.seat(), 16_000, &[sample; 3200], false);
  }

  // The prompts of either of this server's sessions that hold `words`.
  fn woken_by(&self, words: &str) -> usize {
    self.session.carried().iter().filter(|(_, prompt)| prompt.contains(words)).count()
  }

  pub async fn transcribed(&self, words: &str) -> i64 {
    let sql = format!(
      r#"SELECT count(*) AS "n" FROM "messages"
         WHERE "chat_id" = {} AND ("transcript" = '{words}' OR "text" = '{words}')"#,
      self.room
    );

    counted(&self.on, sql).await
  }
}

// The next sound `ear` is sent: the seat it is from and its first sample.
pub(super) async fn hears(ear: &Listener) -> (u32, u8) {
  loop {
    let next = tokio::time::timeout(Duration::from_secs(10), ear.next()).await.expect("sound");

    if let Some(Out::Sound(frame)) = next {
      return (u32::from_le_bytes(frame[..4].try_into().unwrap()), frame[12]);
    }
  }
}

// Ann's server with two supervisors, Bea's and Cal's with one each, all in one talk of one room.
pub async fn three() -> [Talking; 3] {
  let mut ann = talking(HOSTS, &[(AGENT, "Ari"), (OTHER, "Ben")]).await;
  let mut bea = talking(GUESTS, &[(AGENT, "Cleo")]).await;
  let mut cal = talking(GUESTS, &[(AGENT, "Dune")]).await;

  ann.room = made(&ann.on).await;
  bea.room = joined(&bea.on, &invited(&ann.on, ann.room).await).await;
  cal.room = joined(&cal.on, &invited(&ann.on, ann.room).await).await;

  for _ in 0..2 {
    for server in [&ann, &bea, &cal] {
      server.on.delivers().await;
    }
  }

  ann.supervised(&[AGENT, OTHER]).await;
  bea.supervised(&[AGENT]).await;
  cal.supervised(&[AGENT]).await;
  ann.starts("Dana").await;
  bea.starts("Evan").await;
  cal.starts("Finn").await;

  until("every server connected to every other", || {
    ann.far() == ["Cleo", "Dune", "Evan", "Finn"]
      && bea.far() == ["Ari", "Ben", "Dana", "Dune", "Finn"]
      && cal.far() == ["Ari", "Ben", "Cleo", "Dana", "Evan"]
  })
  .await;

  [ann, bea, cal]
}

// The servers in the order of their names, so the first is the one that decides.
pub(super) fn by_name(mut servers: [Talking; 3]) -> [Talking; 3] {
  servers.sort_by(|one, two| one.on.name.cmp(&two.on.name));
  servers
}

fn supervisors_of(talking: &Talking) -> Vec<(&'static str, &'static str)> {
  match talking.account {
    HOSTS => vec![(AGENT, "Ari"), (OTHER, "Ben")],
    _ => Vec::new(),
  }
}

#[tokio::test]
async fn a_line_is_one_message_on_every_server_and_wakes_the_one_called_once() {
  let [ann, bea, cal] = three().await;
  let words = "Ben, what is left to do";

  bea.says(1, words).await;
  until("the line on every server", || ann.carried(OTHER, words) == 1).await;

  for server in [&ann, &bea, &cal] {
    until("the message", || server.on.receiver.group_talks().stands(server.room)).await;
    server.rests().await;
  }

  tokio::time::sleep(SOON * 3).await;

  for server in [&ann, &bea, &cal] {
    assert_eq!(server.transcribed(words).await, 1);
  }

  assert_eq!(ann.carried(OTHER, words), 1);
  assert_eq!(ann.carried(AGENT, words) + bea.carried(AGENT, words) + cal.carried(AGENT, words), 0);
}

#[tokio::test]
async fn the_talk_goes_on_when_the_deciding_server_drops() {
  let [first, second, third] = by_name(three().await);
  let (second_ear, third_ear) = (second.ear(), third.ear());

  first.speaks(1);
  assert_eq!(hears(&second_ear).await.1, 1);
  assert_eq!(hears(&third_ear).await.1, 1);

  // The first by name stops answering and says no more, as a server that has gone.
  first.on.away.store(true, Ordering::SeqCst);
  first.on.receiver.stop_told();
  // Spoken at once, while its seats are still waited for.
  until("the connections lost", || {
    let cut = |server: &Talking| {
      let far = server.on.receiver.group_talks().far(server.room);

      far.iter().all(|far| far.server != first.on.name || !far.linked)
    };

    cut(&second) && cut(&third)
  })
  .await;

  second.speaks(2);
  assert_eq!(hears(&third_ear).await.1, 2);
  third.speaks(3);
  assert_eq!(hears(&second_ear).await.1, 3);

  let words = "what a long day";

  second.says(1, words).await;

  let woken = |server: &Talking| {
    supervisors_of(server)
      .iter()
      .map(|(agent, _)| server.carried(agent, words))
      .sum::<usize>()
      + if server.account == HOSTS { 0 } else { server.carried(AGENT, words) }
  };

  until("one answers", || woken(&second) + woken(&third) == 1).await;
  second.rests().await;
  third.rests().await;
  tokio::time::sleep(SOON * 5).await;

  assert_eq!(woken(&second) + woken(&third), 1);
  assert_eq!(second.transcribed(words).await, 1);
  assert_eq!(third.transcribed(words).await, 1);

  // With the decider gone the next one gives the floor, and the two voices still take turns.
  let ear = third.ear();

  tokio::join!(
    second.answers(AGENT, 910, "Here is what I found."),
    third.answers(AGENT, 911, "And here is mine."),
  );

  assert!(noted(&ear).await);
  assert!(!noted(&ear).await);
  assert!(noted(&ear).await);
  assert!(!noted(&ear).await);
}

#[tokio::test]
async fn a_server_speaks_of_its_own_seats_alone_and_a_turn_wakes_only_on_a_line_it_has() {
  let [first, second, third] = by_name(three().await);
  let mine = second.on.receiver.group_talks().state(second.room).unwrap().seats;
  let supervisor = mine.iter().find(|seat| seat.agent.is_some()).unwrap();
  let talk = second.joined["groupTalk"]["talkId"].as_i64().unwrap();
  let deafen = Change {
    deafened: Some(true),
    ..Change::default()
  };
  let receiver = &second.on.receiver;

  group_talk::change(receiver, second.room, talk, second.seat(), second.account, deafen)
    .await
    .unwrap();
  until("the deafened seat known on another server", || {
    let far = first.on.receiver.group_talks().far(first.room);

    far.iter().any(|one| one.theirs.deafened)
  })
  .await;

  let forged = Note::State {
    seats: vec![Theirs {
      seat: supervisor.id,
      name: "Mallory".to_owned(),
      account: Some(second.account),
      agent: supervisor.agent.clone(),
      owner: None,
      unable: false,
      called: Vec::new(),
      forwardness: None,
      muted: true,
      deafened: true,
    }],
    hearing: Vec::new(),
    voiced: None,
    words: Vec::new(),
    floor: None,
    wants: false,
    playing: false,
    used: None,
    sounded: None,
    udp: false,
  };

  // A server from before seats were deafened says nothing of it.
  let mut older = serde_json::to_value(&forged).unwrap();

  older["seats"][0].as_object_mut().unwrap().remove("deafened");

  let Note::State { seats, .. } = serde_json::from_value(older).unwrap() else {
    panic!("another note")
  };

  assert!(!seats[0].deafened);

  mesh::noted(&second.on.receiver, second.room, &third.on.name, forged).await;

  let after = second.on.receiver.group_talks().state(second.room).unwrap().seats;
  assert!(after.iter().all(|seat| !seat.muted), "another's word mutes nothing here");

  let turn = |number: i64| Note::Turn {
    line: (first.on.name.clone(), number),
    earlier: Vec::new(),
    to: second.on.name.clone(),
    seat: supervisor.id,
    chance: false,
  };
  let prompts = second.session.carried().len();

  mesh::noted(&second.on.receiver, second.room, &first.on.name, turn(999)).await;
  tokio::time::sleep(SOON * 3).await;
  second.rests().await;

  assert_eq!(second.session.carried().len(), prompts, "no line, no turn");
}

#[tokio::test]
async fn a_server_outside_the_room_a_used_ticket_and_a_private_address_are_refused() {
  let [ann, bea, _cal] = three().await;
  let outside = talking(GUESTS, &[]).await;
  let room = store::room_of(ann.on.receiver.db(), ann.room).await.unwrap().unwrap();
  let path = format!("/federation/v1/talks/{room}/joins");
  let asks = |from: &Talking| {
    let federation = from.on.receiver.federation().unwrap().clone();
    let (to, path) = (ann.on.name.clone(), path.clone());

    async move {
      let secret = federation.keys().unwrap().current();

      federation
        .client
        .send(&to, reqwest::Method::POST, &path, Some(&json!({})), &secret)
        .await
    }
  };

  assert!(asks(&outside).await.is_err());

  let answer: Value = serde_json::from_slice(&asks(&bea).await.unwrap()).unwrap();
  let stream = format!("/federation/v1/talks/{room}/stream/{}", answer["ticket"].as_str().unwrap());
  let client = &bea.on.receiver.federation().unwrap().client;

  assert!(client.upgrade(&ann.on.name, &stream).await.is_ok());
  assert!(client.upgrade(&ann.on.name, &stream).await.is_err(), "a ticket opens once");

  let public_only = bmo_receiver::federation::Federation::new(
    bea.on.name.clone(),
    false,
    bea.on.data.path().join("federation"),
  );
  let refused = talks::dial(&public_only, room, &ann.on.name).await;

  assert!(matches!(refused, Err(bmo_receiver::federation::client::Unreached::Private(_))));
}

// Whether the next line told to `ear` starts or stops.
pub(super) async fn noted(ear: &Listener) -> bool {
  loop {
    if let Out::Note(note) = next(ear).await {
      return serde_json::from_str::<Value>(&note).unwrap()["on"].as_bool().unwrap();
    }
  }
}

#[tokio::test]
async fn how_far_a_line_has_sounded_reaches_the_other_servers_under_their_own_numbers() {
  let [ann, bea, _cal] = three().await;
  let ear = bea.ear();
  let words = "The library opens again on Monday.";

  // Ten seconds of speech, long enough for the state that carries its place to be told.
  ann.on.standing.voice.samples.store(240_000, Ordering::Relaxed);
  let asker = json!({ "room": ann.room, "agentName": AGENT, "session": format!("{AGENT}@live-{}", ann.room),
    "by": format!("chat:{}", ann.room) });
  let body = json!({ "asker": asker, "tool": "speak", "input": { "text": words } });
  let (status, answer) = post(&ann.on, "/sends", body).await;

  assert_eq!((status, &answer["refusal"]), (StatusCode::OK, &Value::Null), "{answer}");
  ann.on.receiver.sends().done().await;
  ann.on.delivers().await;

  let mut notes = until_over(&ear).await;
  let over = notes.pop().unwrap();
  let first = &notes[0];

  assert!(first["atMs"].is_null(), "{first}");
  assert!(notes.iter().any(|note| note["ofMs"] == 10_000), "{notes:?}");
  assert!(notes[1..].iter().all(|note| note["atMs"].as_u64().unwrap() % 1_000 == 0), "{notes:?}");
  assert!(notes.iter().all(|note| note["seat"] == over["seat"]), "{notes:?}");
  assert_eq!((&over["ofMs"], &over["whole"]), (&10_000.into(), &true.into()), "{over}");

  let heard = bea.on.receiver.group_talks().state(bea.room).unwrap().seats;
  let own = heard.iter().any(|seat| u64::from(seat.id) == over["seat"].as_u64().unwrap());

  assert!(!own, "it is another server's seat");
  assert!(over["messageId"].is_i64(), "{over}");
}

#[tokio::test]
async fn a_late_stop_from_one_server_leaves_another_s_line_sounding() {
  let [ann, bea, cal] = three().await;
  let ear = bea.ear();
  let seat_on = |server: &Talking| {
    let seats = server.on.receiver.group_talks().state(server.room).unwrap().seats;

    seats.iter().find(|seat| seat.agent.is_some()).unwrap().id
  };
  // Each server numbers its own lines, so two may carry the same number.
  let sounding = |seat: u32, on: bool| Note::Sounding {
    seat,
    line: 1,
    words: String::new(),
    on,
    made_way: false,
    whole: false,
  };

  mesh::noted(&bea.on.receiver, bea.room, &ann.on.name, sounding(seat_on(&ann), true)).await;
  mesh::noted(&bea.on.receiver, bea.room, &cal.on.name, sounding(seat_on(&cal), true)).await;
  mesh::noted(&bea.on.receiver, bea.room, &ann.on.name, sounding(seat_on(&ann), false)).await;

  let placed = Note::State {
    seats: Vec::new(),
    hearing: Vec::new(),
    voiced: None,
    words: Vec::new(),
    floor: None,
    wants: false,
    playing: true,
    used: None,
    sounded: Some(mesh::Sounded {
      seat: seat_on(&cal),
      line: 1,
      at_ms: 1_000,
      of_ms: None,
    }),
    udp: false,
  };

  mesh::noted(&bea.on.receiver, bea.room, &cal.on.name, placed).await;

  let [_, second, stopped, further] = [
    line_note(&ear).await,
    line_note(&ear).await,
    line_note(&ear).await,
    line_note(&ear).await,
  ];

  assert!(stopped["on"] == false && stopped["atMs"].is_null(), "{stopped}");
  assert_eq!((&further["seat"], &further["atMs"]), (&second["seat"], &1_000.into()), "{further}");
}

#[tokio::test]
async fn supervisors_of_two_servers_are_heard_one_at_a_time_and_their_voice_is_nobody_s_words() {
  let [ann, bea, cal] = three().await;
  let ear = cal.ear();
  let words = "Here is everything I found about the harbour.";

  tokio::join!(
    ann.answers(AGENT, 900, words),
    bea.answers(AGENT, 901, "And here is what I would add to it.")
  );

  // Each starts and stops before the next starts, whichever goes first.
  assert!(noted(&ear).await);
  assert!(!noted(&ear).await);
  assert!(noted(&ear).await);
  assert!(!noted(&ear).await);

  cal.says(1, words).await;
  cal.rests().await;

  assert_eq!(cal.transcribed(words).await, 0, "another server's voice heard back");
}

#[tokio::test]
async fn another_server_gives_no_more_turns_than_it_may_in_a_minute() {
  let [first, second, _third] = by_name(three().await);
  let seats = second.on.receiver.group_talks().state(second.room).unwrap().seats;
  let supervisor = seats.iter().find(|seat| seat.agent.is_some()).unwrap();
  let agent = supervisor.agent.as_deref().unwrap();
  let most = i64::from(CHAT_ROUND.group_lane.remote_turns_per_min);
  let facts = second.on.receiver.roads().room_facts(second.room).await.unwrap();
  let words = |number: i64| format!("turn number {number:03} of them");
  let began = now_ms();

  for number in 1..=most + 2 {
    let message = said_in(second.room, 1000 + number, &words(number));

    rows::save_message(second.on.receiver.db(), &message, None, None).await.unwrap();

    let arrived = mesh::Arrived {
      server: first.on.name.clone(),
      seat: 1,
      number,
      more: false,
      supervisor: true,
      message,
    };

    mesh::heard(&second.on.receiver, second.room, arrived, facts).await;

    let turn = Note::Turn {
      line: (first.on.name.clone(), number),
      earlier: Vec::new(),
      to: second.on.name.clone(),
      seat: supervisor.id,
      chance: false,
    };

    mesh::noted(&second.on.receiver, second.room, &first.on.name, turn).await;

    // One at a time, so that a line is read only as its own turn's and no later turn's note names it.
    if number <= most {
      until("the turn", || second.carried(agent, &words(number)) > 0).await;
      second.rests().await;
    }
  }

  tokio::time::sleep(SOON * 3).await;
  second.rests().await;

  // A minute that turned while the turns came gives the other server its count again.
  if now_ms() / 60_000 == began / 60_000 {
    let over = (most + 1..=most + 2)
      .filter(|number| second.carried(agent, &words(*number)) > 0)
      .count();

    assert_eq!(over, 0);
  }
}

#[tokio::test]
async fn a_server_put_out_of_the_room_is_cut_from_the_talk() {
  let [ann, bea, cal] = three().await;
  let user = cal.on.account(GUESTS).to_string();
  let path = format!("/rooms/{}/federation/kicks?by={HOSTS}", ann.room);
  let body = json!({ "by": HOSTS, "user": user }).to_string();
  let (status, answer) = asked(&ann.on, "POST", &path, "application/json", body).await;

  assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
  ann.on.delivers().await;

  until("the server put out gone from the talk", || {
    ann.far() == ["Cleo", "Evan"] && bea.far() == ["Ari", "Ben", "Dana"]
  })
  .await;
}

#[tokio::test]
async fn a_supervisor_s_spoken_answer_reaches_the_other_servers_as_its_words() {
  let [ann, bea, _cal] = three().await;
  let words = "The ferry leaves at nine.";
  let line = said_in(ann.room, 920, "[voice]");

  rows::save_message(ann.on.receiver.db(), &line, Some(AGENT), None).await.unwrap();

  let send = ChatSend::Voice {
    audio: FileBody::Inline(b"OggS-speech".to_vec()),
    said: words.to_owned(),
    caption: None,
    transcript: None,
  };
  let delivery = Delivery {
    chat_id: ann.room,
    message_id: 920,
    reply_to: None,
    said_by: SaidBy::Agent {
      agent: AGENT.to_owned(),
      ways: Default::default(),
    },
    standing: Vec::new(),
    barred: Vec::new(),
    carried: Carried::Send(send),
    prefix: None,
    quoted_passage: None,
    aloud: false,
  };

  ann.on.receiver.speech().deliver(&delivery).await;
  ann.on.delivers().await;

  assert_eq!(bea.transcribed(words).await, 1);
  tokio::time::sleep(SOON * 3).await;
  bea.rests().await;
  assert_eq!(bea.carried(AGENT, words), 0, "another server's supervisor wakes nobody");
}

#[tokio::test]
async fn a_seated_supervisor_s_message_from_outside_the_talk_wakes_and_counts_as_any_other() {
  let [ann, bea, _cal] = three().await;
  let path = format!("/rooms/{}/federation/settings?by={HOSTS}", ann.room);
  let body =
    json!({ "by": HOSTS, "supervisors_answer_each_other": true, "supervisor_messages_per_10min": 1 });
  let (status, answer) = asked(&ann.on, "PUT", &path, "application/json", body.to_string()).await;

  assert_eq!(status, StatusCode::NO_CONTENT, "{answer}");
  ann.on.delivers().await;

  let spoken = "Cleo, the ferry leaves at nine.";

  ann.sends_from(&format!("{AGENT}@live-{}", ann.room), AGENT, spoken).await;
  assert_eq!(bea.transcribed(spoken).await, 1);
  tokio::time::sleep(SOON * 3).await;
  bea.rests().await;
  assert_eq!(bea.woken_by(spoken), 0, "a line of the talk wakes as the talk judges it");

  // The talk's answer is not counted, so one message still goes.
  let typed = "Cleo, what is left to do?";

  ann.sends_from(AGENT, AGENT, typed).await;
  until("the message waking the one called", || bea.woken_by(typed) > 0).await;

  let past = "Cleo, one more thing.";

  ann.sends_from(AGENT, AGENT, past).await;
  tokio::time::sleep(SOON * 3).await;
  assert_eq!(bea.transcribed(past).await, 0, "past the room's limit");
}

// `words` spoken aloud on `on`, a second of their sound made and the rest still to come.
async fn speaks_slowly(on: &Talking, words: &str) -> (Value, UnboundedSender<Result<Vec<u8>, String>>) {
  let voice = &on.on.standing.voice;
  let (pieces, chunks) = unbounded_channel();

  *voice.state.lock().unwrap() = "speaking".to_owned();
  voice.grows.store(1 << 30, Ordering::SeqCst);
  *voice.coming.lock().unwrap() = Some(chunks);
  pieces.send(Ok(endless_wav(24_000))).unwrap();

  let session = format!("{AGENT}@live-{}", on.room);
  let asker =
    json!({ "room": on.room, "agentName": AGENT, "session": session, "by": format!("chat:{}", on.room) });
  let body = json!({ "asker": asker.clone(), "tool": "speak", "input": { "text": words } });
  let (status, answer) = post(&on.on, "/sends", body).await;

  assert_eq!((status, &answer["refusal"]), (StatusCode::OK, &Value::Null), "{answer}");

  (asker, pieces)
}

#[tokio::test]
async fn a_line_reaches_the_other_servers_before_its_sound_is_whole_and_can_be_cut_there() {
  let [ann, bea, _cal] = three().await;
  let voice = &ann.on.standing.voice;
  let words = "The ferry sails again at noon.";
  let ear = bea.ear();
  let (asker, _pieces) = speaks_slowly(&ann, words).await;

  ann.on.delivers().await;
  sound_of(&ear, 100).await;
  past_the_sound().await;

  let number = format!(
    r#"SELECT COALESCE(MAX("message_id"), 0) AS "n" FROM "messages" WHERE "chat_id" = {} AND
       ("text" = '{words}' OR "transcript" = '{words}')"#,
    bea.room
  );
  let line = counted(&bea.on, number.clone()).await;

  assert_ne!(line, 0, "its words are there while its sound is made");

  let over = "hold on, which day is that";

  bea.on.standing.models.answering(receiver_ports::models::Verdict::Stop);
  bea.says(1, over).await;

  let cut = format!(
    r#"SELECT COUNT(*) AS "n" FROM "messages" WHERE "chat_id" = {} AND "transcript" = '{over}'
       AND ("live"::jsonb #>> '{{cut,messageId}}')::bigint = {line}"#,
    bea.room
  );

  assert_eq!(counted(&bea.on, cut).await, 1);
  until("the making stopped where it was made", || !voice.stopped().is_empty()).await;
  ann.on.receiver.sends().done().await;
  ann.on.delivers().await;
  assert_eq!(bea.transcribed(words).await, 1);

  // A line whose sound is made to its end goes no second time either.
  let whole = "The harbour office opens after lunch.";

  *voice.state.lock().unwrap() = "done".to_owned();

  let body = json!({ "asker": asker, "tool": "speak", "input": { "text": whole } });
  let (status, answer) = post(&ann.on, "/sends", body).await;

  assert_eq!((status, &answer["refusal"]), (StatusCode::OK, &Value::Null), "{answer}");
  ann.on.receiver.sends().done().await;
  ann.on.delivers().await;
  assert_eq!(bea.transcribed(whole).await, 1);
}

#[tokio::test]
async fn a_cut_made_before_the_line_s_words_came_is_marked_once_they_have() {
  let [ann, bea, cal] = three().await;
  let voice = &ann.on.standing.voice;
  let words = "The ferry sails again at noon.";
  let over = "hold on, which day is that";
  let ear = bea.ear();

  bea.on.away.store(true, Ordering::SeqCst);

  let _speaking = speaks_slowly(&ann, words).await;

  ann.on.delivers().await;
  sound_of(&ear, 100).await;
  past_the_sound().await;
  // bea's words reach no other server, so only the stop told over the talk can end the line.
  ann.on.away.store(true, Ordering::SeqCst);
  cal.on.away.store(true, Ordering::SeqCst);
  bea.on.standing.models.answering(receiver_ports::models::Verdict::Stop);
  bea.says(1, over).await;
  until("the making stopped where it was made", || !voice.stopped().is_empty()).await;
  assert_eq!(bea.transcribed(words).await, 0);

  let cut = |line: &str| {
    format!(
      r#"SELECT COUNT(*) AS "n" FROM "messages" WHERE "chat_id" = {} AND "transcript" = '{over}'
         AND ("live"::jsonb #>> '{{cut,messageId}}') {line}"#,
      bea.room
    )
  };

  assert_eq!(counted(&bea.on, cut("IS NOT NULL")).await, 0);
  bea.on.away.store(false, Ordering::SeqCst);
  // Past the moment the refused send is tried again.
  ann.on.sends(now_ms() + 3_600_000).await;

  let line = format!(
    r#"= (SELECT "message_id"::text FROM "messages" WHERE "chat_id" = {} AND
       ("text" = '{words}' OR "transcript" = '{words}'))"#,
    bea.room
  );
  let deadline = tokio::time::Instant::now() + Duration::from_secs(10);

  while counted(&bea.on, cut(&line)).await == 0 {
    assert!(tokio::time::Instant::now() < deadline, "the cut marked on the words that made it");
    tokio::time::sleep(PACE).await;
  }
}

#[tokio::test]
async fn the_last_person_of_every_server_leaving_by_choice_ends_the_talk_on_each() {
  let mut ann = talking_kept(HOSTS, &[(AGENT, "Ari"), (OTHER, "Ben")], Vec::new(), NEVER).await;
  let mut bea = talking_kept(GUESTS, &[(AGENT, "Cleo")], Vec::new(), NEVER).await;

  ann.room = made(&ann.on).await;
  bea.room = joined(&bea.on, &invited(&ann.on, ann.room).await).await;

  for _ in 0..2 {
    ann.on.delivers().await;
    bea.on.delivers().await;
  }

  ann.supervised(&[AGENT, OTHER]).await;
  bea.supervised(&[AGENT]).await;
  ann.starts("Dana").await;
  bea.starts("Evan").await;
  until("the servers connected", || {
    ann.far() == ["Cleo", "Evan"] && bea.far() == ["Ari", "Ben", "Dana"]
  })
  .await;

  ann.leaves_by_choice().await;
  assert!(ann.talks(), "a person of another server still sits");
  until("the leaving told", || bea.far().is_empty()).await;

  bea.leaves_by_choice().await;
  assert!(!bea.talks());
  until("the other server's talk ended", || !ann.talks()).await;

  for server in [&ann, &bea] {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);

    while server.open_rows().await > 0 {
      assert!(tokio::time::Instant::now() < deadline, "the talk's end written down");
      tokio::time::sleep(PACE).await;
    }
  }
}

#[tokio::test]
async fn what_a_person_is_saying_shows_on_the_other_servers_and_is_cleared() {
  let [ann, bea, cal] = three().await;
  let (bea_ear, cal_ear) = (bea.ear(), cal.ear());
  let say = |words: &str| sound::say(&ann.on.receiver, ann.room, ann.seat(), words);
  let far = bea.on.receiver.group_talks().far(bea.room);
  let dana = far.iter().find(|one| one.theirs.name == "Dana").unwrap().seat;
  let words = "the ferry leaves at noon";

  say(words);
  assert_eq!(words_of(&bea_ear).await, (u64::from(dana), words.to_owned()));
  assert_eq!(words_of(&cal_ear).await.1, words);
  say("");
  assert_eq!(words_of(&bea_ear).await, (u64::from(dana), String::new()));
}

#[tokio::test]
async fn another_server_s_words_are_taken_for_its_own_people_alone() {
  let [first, second, third] = by_name(three().await);
  let ear = second.ear();
  let theirs = third.on.receiver.group_talks().state(third.room).unwrap().seats;
  let person = theirs.iter().find(|seat| seat.agent.is_none()).unwrap().id;
  let supervisor = theirs.iter().find(|seat| seat.agent.is_some()).unwrap().id;
  let seats: Vec<Theirs> = theirs
    .iter()
    .map(|seat| Theirs {
      seat: seat.id,
      name: seat.name.clone(),
      account: seat.account,
      agent: seat.agent.clone(),
      owner: None,
      called: Vec::new(),
      forwardness: None,
      muted: false,
      deafened: false,
      unable: false,
    })
    .collect();
  let said = |seat: u32| mesh::Words {
    seat,
    words: format!("said by seat {seat}"),
  };
  let forged = Note::State {
    seats,
    hearing: Vec::new(),
    voiced: None,
    // Another server's seat, a supervisor's and the person's own.
    words: vec![said(first.seat() + 100), said(supervisor), said(person)],
    floor: None,
    wants: false,
    playing: false,
    used: None,
    sounded: None,
    udp: false,
  };

  mesh::noted(&second.on.receiver, second.room, &third.on.name, forged).await;

  assert_eq!(words_of(&ear).await.1, format!("said by seat {person}"));
  assert_eq!(words_of(&ear).await.1, "", "cleared by the server's own next word");

  let without = json!({ "note": "state", "seats": [], "hearing": [], "floor": null, "wants": false,
    "playing": false, "used": null });

  assert!(serde_json::from_value::<Note>(without).is_ok(), "a note with no words is read");
}

// The server's road over UDP, on the loopback address.
async fn udp_road(talking: &Talking) -> SoundUdp {
  let road = SoundUdp::bind(&Sound::default(), Limits::default(), Some(LOOPBACK)).await.unwrap();

  talking.on.receiver.hold_sound_udp(road.clone());
  road
}

// The rate of the next sound `ear` is sent: 16 kHz as a websocket brought it, 24 kHz decoded from packets.
async fn rate(ear: &Listener) -> u32 {
  loop {
    let next = tokio::time::timeout(Duration::from_secs(20), ear.next()).await.expect("sound");

    if let Some(Out::Sound(frame)) = next {
      return u32::from_le_bytes(frame[8..12].try_into().unwrap());
    }
  }
}

// `from` speaking until `ear` hears it at `wanted`.
async fn until_at(from: &Talking, ear: &Listener, wanted: u32) {
  tokio::time::timeout(Duration::from_secs(20), async {
    loop {
      from.speaks(1);

      if let Ok(heard) = tokio::time::timeout(Duration::from_millis(100), rate(ear)).await
        && heard == wanted
      {
        return;
      }
    }
  })
  .await
  .unwrap_or_else(|_| panic!("nothing is heard at {wanted} Hz"));
}

// Everything on its way passed over, until nothing comes for a while.
async fn drained(ear: &Listener) {
  while tokio::time::timeout(Duration::from_millis(300), ear.next()).await.is_ok() {}
}

#[tokio::test]
async fn sound_between_servers_goes_over_udp_and_over_the_websocket_once_that_is_cut() {
  let [first, second, third] = by_name(three().await);
  let (second_ear, third_ear) = (second.ear(), third.ear());
  let road = udp_road(&first).await;

  udp_road(&second).await;
  until_at(&first, &second_ear, 24_000).await;
  // Said once: a seat's first sound over a line not yet told of is not lost.
  let first_ear = first.ear();

  second.speaks(1);
  rate(&first_ear).await;
  until_at(&second, &first_ear, 24_000).await;
  // The server with no road is told nothing of one, stays connected and hears as before.
  drained(&third_ear).await;
  first.speaks(1);
  assert_eq!(rate(&third_ear).await, 16_000);
  assert!(third.on.receiver.group_talks().far(third.room).iter().all(|far| far.linked));

  // Another offer in the same name takes the connection's place, which closes it.
  let talk = first.on.receiver.group_talks().state(first.room).unwrap().id;
  let owner = Owner {
    talk: format!("mesh-{}-{talk}", first.room),
    seat: second.on.name.to_string(),
    server: true,
  };
  let offer = Offering::new(1).await.offer;

  road.accept(owner, Reach::Member, &offer).await.unwrap();
  drained(&second_ear).await;
  until_at(&first, &second_ear, 16_000).await;
}

#[tokio::test]
async fn a_line_over_udp_is_heard_only_as_a_seat_of_the_server_that_sends_it() {
  let [first, second, _third] = by_name(three().await);
  let ear = second.ear();

  udp_road(&first).await;
  udp_road(&second).await;
  until_at(&first, &ear, 24_000).await;
  drained(&ear).await;

  // The line the first server's seat goes on, said to carry a seat that server does not have.
  let step = Step::Line { line: 0, seat: 999 };

  mesh::noted(&second.on.receiver, second.room, &first.on.name, Note::Udp { word: step }).await;
  first.speaks(1);

  assert!(
    tokio::time::timeout(Duration::from_millis(500), rate(&ear)).await.is_err(),
    "it was heard"
  );
}

#[test]
fn a_state_that_says_nothing_of_udp_is_one_of_a_server_without_it() {
  let told = json!({ "note": "state", "seats": [], "hearing": [], "floor": null, "wants": false,
    "playing": false, "used": null });
  let note: Note = serde_json::from_value(told).unwrap();

  assert!(matches!(note, Note::State { udp: false, .. }));
}
