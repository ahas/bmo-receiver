//! A live talk answered by a session of its own (docs/messages.md, 「The live talk」): which lane takes its
//! words, what that session is told as it opens, which lane a call of its round reaches, and how it ends.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tower::ServiceExt;

use bmo_receiver::accounts::let_in;
use bmo_receiver::chat::aloud::{Unsaid, worded};
use bmo_receiver::chat::around::Around;
use bmo_receiver::chat::conversation::Saying;
use bmo_receiver::chat::draft::Draft;
use bmo_receiver::chat::instructions::{self, Addressed, Queued};
use bmo_receiver::chat::reply::ready_line_as;
use bmo_receiver::chat::runner::Runner;
use bmo_receiver::chat::shape::{Reading, said_words};
use bmo_receiver::chat::spoken::{Spoken, taken};
use bmo_receiver::chat::talk_floor::{Came, Floor, Spoke};
use bmo_receiver::chat::{live, room_brief, situation, talk_handdown, talk_lane};
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::events::Events;
use bmo_receiver::now_ms;
use bmo_receiver::receiver::wake::rest::lifting_kind;
use bmo_receiver::receiver::{Inbound, Receiver, Room, Runner as _, rows};
use bmo_receiver::roads::{Road, providers};
use bmo_receiver::roads::{archived, brief, program_room};
use receiver_codes::{FixedLine, SendRefusal};
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::fixed_lines::FIXED_LINES;
use receiver_policy::roads::ROADS;
use receiver_ports::agency::{Said, Scope};
use receiver_ports::speech::SpeechEngine;

use crate::integration::common::helpers::{said_in, timings, traces, until};
use crate::integration::common::queue::{Front, TOKEN, front_of, post, put};
use crate::integration::common::session::StandInSession;
use crate::integration::common::units::words;
use crate::integration::common::units::{
  AGENT, OWNER, OWNERS_ACCOUNT, StandInChat, deployment, registration, unrun, woken,
};
use crate::integration::common::{Scratch, kept_private_to};

mod first_words;
mod outside;
mod pauses;
mod speech;
mod unsure;

// The owner's private chat, so everything said in it is for his agent.
pub(super) const ROOM: i64 = OWNER;
pub(super) const WORK: i64 = -601;
pub(super) const LIVE: &str = "agent-a@live-42";
pub(super) const MAIN: &str = AGENT;
const OPENS: &str = "You are the talk's own session";
const SUMMARY_ASK: &str = "The talk is over";
const AGAIN: &str = "is on again";

pub(super) struct Talking {
  pub(super) scratch: Scratch,
  pub(super) front: Front,
  pub(super) session: Arc<StandInSession>,
  pub(super) runner: Runner,
  chat: Arc<StandInChat>,
}

// A front whose `ROOM` is the default answerer's own room, its talks answered as `settings` say and held for
// `grace` and `idle`.
pub(super) async fn talking(
  session: StandInSession,
  settings: Value,
  grace: Duration,
  idle: Duration,
) -> Talking {
  talking_with(session, settings, grace, idle, None).await
}

// A talk answered apart whose screens hear the receiver's news through the stream returned with it.
async fn talking_on_screen(session: StandInSession) -> (Talking, Arc<Events>) {
  let events = Arc::new(Events::new());

  (talking_with(session, apart(), HELD, HELD, Some(events.clone())).await, events)
}

pub(super) async fn talking_with(
  session: StandInSession,
  settings: Value,
  grace: Duration,
  idle: Duration,
  events: Option<Arc<Events>>,
) -> Talking {
  talking_as(session, settings, grace, idle, |receiver| match events {
    Some(events) => receiver.with_news(events),
    None => receiver,
  })
  .await
}

// The same, the receiver set up further by `tuned` before anything holds it.
async fn talking_as(
  session: StandInSession,
  settings: Value,
  grace: Duration,
  idle: Duration,
  tuned: impl FnOnce(Receiver) -> Receiver,
) -> Talking {
  let scratch = Scratch::new().await;

  crate::integration::common::session::no_stages(scratch.db()).await;

  let data = tempfile::tempdir().unwrap();
  let chat = Arc::new(
    StandInChat::new("road-a")
      .owners(OWNER)
      .holding(&[WORK])
      .canning(&[bmo_chat_client::ChatCapability::Voice, bmo_chat_client::ChatCapability::Document]),
  );
  let mut standing =
    woken(unrun(scratch.db(), DataRoot::new(data.path()), vec![chat.clone()], deployment()));

  standing.receiver = standing
    .receiver
    .keeping_talks_for(grace, idle)
    .sounding_alerts_for(vec![AGENT.to_owned()])
    .speaking_within(Duration::from_secs(10))
    .with_situation_updates(true)
    .renewing_notes_after(Duration::from_millis(10));

  standing.receiver = tuned(standing.receiver);

  let receiver = standing.receiver.clone();
  let session = Arc::new(session);
  let runner = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings(), AGENT);
  let mut agent = registration(AGENT, "Agent A", vec![AGENT], None);

  for (name, value) in settings.as_object().unwrap() {
    agent.row.insert(name.clone(), value.clone());
  }

  standing.agency.registering(vec![agent]);
  standing.agency.carrying_on(session.clone());
  // A push into a working send goes in, as the words a talk's session hears mid-round do.
  *standing.agency.saying.lock().unwrap() = Some(Said::Delivered);
  receiver.hold_runner(Arc::new(runner.clone()));

  rows::allow_chat(scratch.db(), WORK).await.unwrap();

  Talking {
    front: front_of(data, standing),
    scratch,
    session,
    runner,
    chat,
  }
}

fn apart() -> Value {
  json!({ "liveAnswer": "separate" })
}

// Spans no test waits out.
pub(super) const HELD: Duration = Duration::from_secs(600);
const SOON: Duration = Duration::from_millis(100);

pub(super) fn answering() -> StandInSession {
  StandInSession::new(MAIN, "Answered.")
}

impl Talking {
  pub(super) async fn open(&self) {
    let body = json!({ "account": OWNERS_ACCOUNT, "name": "Someone", "since": 0 });
    let (status, answer) = post(&self.front, &format!("/rooms/{ROOM}/live-talks"), body).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
  }

  // A talk whose listener tells what has sounded, its opening send under way.
  async fn open_telling(&self) {
    let body = json!({ "account": OWNERS_ACCOUNT, "name": "Someone", "since": 0, "tellsSounded": true });
    let (status, answer) = post(&self.front, &format!("/rooms/{ROOM}/live-talks"), body).await;

    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(answer["betweenLinesMs"].as_u64() > Some(0), "{answer}");
    until("the opening send", || self.session.working()).await;
  }

  pub(super) async fn close(&self) {
    self.let_go(false).await;
  }

  // The talk let go because its connection was lost.
  async fn lose(&self) {
    self.let_go(true).await;
  }

  async fn let_go(&self, lost: bool) {
    let request = Request::builder()
      .method(Method::DELETE)
      .uri(format!("/rooms/{ROOM}/live-talks"))
      .header("authorization", format!("Bearer {TOKEN}"))
      .header("content-type", "application/json")
      .body(Body::from(json!({ "account": OWNERS_ACCOUNT, "since": 0, "lost": lost }).to_string()))
      .unwrap();
    let status = self.front.routes.clone().oneshot(request).await.unwrap().status();

    assert!(status.is_success(), "{status}");
  }

  // One part said in the talk.
  pub(super) async fn part(&self, id: u64, text: &str) {
    self.part_held(id, text, 0).await;
  }

  // One part said in the talk, posted `lag` milliseconds after the hearing told it.
  async fn part_held(&self, id: u64, text: &str, lag: u64) {
    let part = |name: &str, value: &str| {
      format!("--line\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
    };
    let heard = json!({ "type": "part", "id": id, "text": text, "from": 0, "to": 33_600, "more": false, "timings": {}, "speaker": null });
    let body = format!(
      "{}{}{}--line\r\ncontent-disposition: form-data; name=\"file\"; filename=\"part.wav\"\r\n\
       content-type: audio/wav\r\n\r\nRIFF-sound\r\n--line--\r\n",
      part("talk", &format!("{ROOM}-0")),
      part("lag", &lag.to_string()),
      part("part", &heard.to_string()),
    );
    let request = Request::post(format!("/rooms/{ROOM}/live-parts"))
      .header("authorization", format!("Bearer {TOKEN}"))
      .header("content-type", "multipart/form-data; boundary=line")
      .body(Body::from(body))
      .unwrap();
    let status = self.front.routes.clone().oneshot(request).await.unwrap().status();

    assert_eq!(status, StatusCode::OK);
  }

  // A sound of the talk.
  async fn heard(&self, name: &str) {
    let part = |name: &str, value: &str| {
      format!("--line\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
    };
    let sound = json!({ "sounds": [{ "name": name, "code": "dog", "score": 0.5 }] });
    let body = format!(
      "{}{}--line\r\ncontent-disposition: form-data; name=\"file\"; filename=\"sound.wav\"\r\n\
       content-type: audio/wav\r\n\r\nRIFF-sound\r\n--line--\r\n",
      part("talk", &format!("{ROOM}-0")),
      part("sound", &sound.to_string()),
    );
    let request = Request::post(format!("/rooms/{ROOM}/live-sounds"))
      .header("authorization", format!("Bearer {TOKEN}"))
      .header("content-type", "multipart/form-data; boundary=line")
      .body(Body::from(body))
      .unwrap();
    let status = self.front.routes.clone().oneshot(request).await.unwrap().status();

    assert_eq!(status, StatusCode::OK);
  }

  // What was said long enough ago that a sound now is not one he wants heard.
  async fn a_while_passes(&self) {
    let aged =
      r#"UPDATE "messages" SET "sent_at" = "sent_at" - 60000, "live" = ("live"::jsonb - 'endedAt')::text"#;

    self.scratch.run(aged, vec![]).await;
  }

  // A line written in the room.
  pub(super) async fn written(&self, room: i64, message_id: i64, text: &str) {
    let message = said_in(room, message_id, text);
    let road = Room {
      identity: None,
      private_to: None,
      sealed: false,
    };

    self.runner.hand(AGENT, &[], &message, road, false, false).await;
  }

  // The sessions that were handed `words`, in a send or pushed into one, once for each time.
  pub(super) fn handed(&self, words: &str) -> Vec<String> {
    let sent = self.session.carried().into_iter().filter(|(_, prompt)| prompt.contains(words));
    let pushed = self.front.standing.agency.pushes.lock().unwrap().clone();

    sent
      .map(|(session, _)| session)
      .chain(pushed.into_iter().filter(|push| push.1.contains(words)).map(|push| push.0))
      .collect()
  }

  pub(super) async fn reaches(&self, words: &str) {
    until(words, || !self.handed(words).is_empty()).await;
  }

  pub(super) async fn rests(&self) {
    until("the rounds' end", || self.runner.idle() && !self.session.working()).await;
  }

  // One pass over the pending rows, no cold wake held.
  async fn pass(&self) {
    let receiver = self.front.receiver();

    instructions::deliver_pending(&receiver, &self.runner, &mut 0, now_ms(), 0)
      .await
      .unwrap();
  }

  // A line the talk's session says in the room, as its `say` does.
  async fn answers(&self, session: &str, words: &str) {
    let saying = Saying {
      words: words.to_owned(),
      send: None,
      reply_to: None,
      via: None,
      spoken: None,
      unread: vec![],
    };

    self.runner.say(AGENT, Some(session), ROOM, ROOM, saying).await.unwrap();
  }

  // The talk's session handing something over, as its `talk_report` does.
  async fn hands_over(&self, session: &str, kind: &str, content: &str) -> (StatusCode, Value) {
    let asker =
      json!({ "room": ROOM, "agentName": AGENT, "session": session, "by": format!("chat:{ROOM}") });
    let body = json!({ "asker": asker, "kind": kind, "content": content });

    post(&self.front, &format!("/rooms/{ROOM}/talk-reports"), body).await
  }

  // Every row not delivered, handed at the moment given.
  async fn handed_at(&self, at: Option<i64>) {
    let marked = Statement::from_sql_and_values(
      DbBackend::Postgres,
      r#"UPDATE "instructions" SET "handed_at" = $1 WHERE "delivered_at" IS NULL"#,
      [at.into()],
    );

    self.scratch.db().execute(marked).await.unwrap();
  }

  // What the talk's session is answered for a `speak`, taken or refused.
  async fn asks_to_speak(&self, text: &str) -> Value {
    self.asks_to_speak_as(LIVE, text).await
  }

  // The same for the named session.
  async fn asks_to_speak_as(&self, session: &str, text: &str) -> Value {
    let asker =
      json!({ "room": ROOM, "agentName": AGENT, "session": session, "by": format!("chat:{ROOM}") });
    let body = json!({ "asker": asker, "tool": "speak", "input": { "text": text } });
    let (status, answer) = post(&self.front, "/sends", body).await;

    assert_eq!(status, StatusCode::OK, "{answer}");

    answer
  }

  // A `say` or `speak` of the named session into the room, as its send tool asks it.
  async fn sends(&self, session: &str, tool: &str, text: &str) -> Value {
    self.sends_with(session, tool, json!({ "text": text })).await
  }

  async fn sends_with(&self, session: &str, tool: &str, input: Value) -> Value {
    let asker =
      json!({ "room": ROOM, "agentName": AGENT, "session": session, "by": format!("chat:{ROOM}") });
    let body = json!({ "asker": asker, "tool": tool, "input": input });
    let (status, answer) = post(&self.front, "/sends", body).await;

    assert_eq!((status, &answer["refusal"]), (StatusCode::OK, &Value::Null), "{answer}");
    assert_eq!(answer["stopped"], Value::Null, "{answer}");

    answer
  }

  // How often the room holds a line with these words.
  async fn lines_saying(&self, words: &str) -> i64 {
    let asked = Statement::from_sql_and_values(
      DbBackend::Postgres,
      r#"SELECT COUNT(*) AS "lines" FROM "messages" WHERE "chat_id" = $1 AND "text" = $2"#,
      [ROOM.into(), words.into()],
    );

    self.scratch.db().query_one(asked).await.unwrap().unwrap().try_get("", "lines").unwrap()
  }

  // The rows ever queued for either lane in the talk's room.
  async fn ever_queued(&self) -> i64 {
    let asked = Statement::from_sql_and_values(
      DbBackend::Postgres,
      r#"SELECT COUNT(*) AS "rows" FROM "instructions" WHERE "chat_id" = $1"#,
      [ROOM.into()],
    );

    self.scratch.db().query_one(asked).await.unwrap().unwrap().try_get("", "rows").unwrap()
  }

  // The rows the working session is owed that no round of its has taken, each with whether it rides.
  async fn riding(&self) -> Vec<(String, i64)> {
    let asked = Statement::from_sql_and_values(
      DbBackend::Postgres,
      r#"SELECT "text", "rides" FROM "instructions"
         WHERE "chat_id" = $1 AND "delivered_at" IS NULL AND "handed_at" IS NULL ORDER BY "id""#,
      [ROOM.into()],
    );
    let rows = self.scratch.db().query_all(asked).await.unwrap();

    rows
      .iter()
      .map(|row| (row.try_get("", "text").unwrap(), row.try_get("", "rides").unwrap()))
      .collect()
  }

  // The rows queued for the working session in the talk's room.
  async fn rows(&self) -> Vec<String> {
    let asked = Statement::from_sql_and_values(
      DbBackend::Postgres,
      r#"SELECT "text" FROM "instructions" WHERE "chat_id" = $1 ORDER BY "id""#,
      [ROOM.into()],
    );

    let rows = self.scratch.db().query_all(asked).await.unwrap();

    rows.iter().map(|row| row.try_get("", "text").unwrap()).collect()
  }

  // The rounds whose rows of one kind stand in the room's round log, in the order written.
  async fn logged(&self, kind: &str) -> Vec<String> {
    let asked = Statement::from_sql_and_values(
      DbBackend::Postgres,
      r#"SELECT "round" FROM "instruction_rounds" WHERE "chat_id" = $1 AND "kind" = $2 ORDER BY "id""#,
      [ROOM.into(), kind.into()],
    );
    let rows = self.scratch.db().query_all(asked).await.unwrap();

    rows.iter().map(|row| row.try_get("", "round").unwrap()).collect()
  }

  // The room's end rows, once every round that sent has one.
  async fn ended(&self) -> Vec<String> {
    let waited = tokio::time::timeout(Duration::from_secs(20), async {
      loop {
        let ends = self.logged("end").await;

        if ends.len() == self.logged("round").await.len() {
          return ends;
        }

        tokio::time::sleep(Duration::from_millis(5)).await;
      }
    });

    waited.await.expect("the rounds' end rows never came")
  }

  async fn row(&self) -> String {
    let waited = tokio::time::timeout(Duration::from_secs(20), async {
      loop {
        if let Some(row) = self.rows().await.pop() {
          return row;
        }

        tokio::time::sleep(Duration::from_millis(5)).await;
      }
    });

    waited.await.expect("the talk's row never came")
  }
}

#[tokio::test]
async fn the_talk_s_session_is_told_the_talk_before_its_first_word_which_goes_to_it_alone() {
  let talk = talking(answering().holding_the_first(), apart(), HELD, HELD).await;

  situation::write(talk.scratch.db(), ROOM, "the working session is measuring a bench", None)
    .await
    .unwrap();
  talk.written(WORK, 1, "a long piece of work").await;
  until("the main lane's send", || talk.session.working()).await;

  talk.open().await;
  talk.part(1, "a word said aloud").await;
  talk.reaches("a word said aloud").await;
  // The opening note may list the line as well as the push that hands it, both to the talk's session.
  let got = talk.handed("a word said aloud");

  assert!(got.iter().all(|session| session == LIVE), "the working session never gets it: {got:?}");

  let carried = talk.session.carried();
  let opening = carried.iter().position(|(session, _)| session == LIVE).expect("an opening");
  let (_, note) = &carried[opening];

  assert!(note.contains(OPENS), "{note}");
  assert!(
    note.lines().any(|line| line.starts_with(&format!("[chat:{ROOM}][user:"))),
    "the speaker is named before the first word: {note}"
  );
  assert!(
    note.contains("the working session is measuring a bench"),
    "the standing note rides it: {note}"
  );

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_talk_opened_right_after_another_room_s_first_launch_waits_out_no_gap() {
  let talk = talking(answering(), apart(), HELD, HELD).await;
  // Another room's first launch is due a minute from now, so a paced opening would outlast the wait below.
  let other = now_ms() + 60_000;

  {
    let mut launches = talk.front.standing.receiver.launches().lock().await;

    launches.rooms.insert(WORK);
    launches.last = other;
  }

  talk.open().await;
  until("the talk's opening", || {
    talk.session.carried().iter().any(|(session, _)| session == LIVE)
  })
  .await;

  let launches = talk.front.standing.receiver.launches().lock().await;

  assert!(launches.rooms.contains(&ROOM));
  assert!(launches.last > other, "the talk took its turn after the other room's");
}

#[tokio::test]
async fn settings_that_name_the_working_session_or_say_nothing_leave_the_talk_with_it() {
  for settings in [json!({ "liveAnswer": "working" }), json!({})] {
    let talk = talking(answering(), settings, HELD, HELD).await;

    talk.open().await;
    talk.part(1, "a word said aloud").await;
    talk.reaches("a word said aloud").await;

    assert_eq!(talk.handed("a word said aloud"), [MAIN]);
    assert!(talk.handed(OPENS).is_empty());
  }
}

#[tokio::test]
async fn a_talk_s_session_that_fails_twice_leaves_the_words_to_the_working_session_once() {
  let talk = talking(answering().failing_at("@live-"), apart(), HELD, HELD).await;

  talk.open().await;
  talk.part(1, "a word said aloud").await;
  until("the working session's answer", || {
    talk.handed("a word said aloud").contains(&MAIN.to_owned())
  })
  .await;
  talk.rests().await;

  let working: Vec<_> =
    talk.handed("a word said aloud").into_iter().filter(|session| session == MAIN).collect();

  assert_eq!(working.len(), 1);

  // The web's reconnect of the same talk leaves it with the working session.
  talk.open().await;
  talk.part(2, "said after it fell").await;
  talk.reaches("said after it fell").await;
  talk.rests().await;

  assert_eq!(talk.handed("said after it fell"), [MAIN]);

  // A row addressed to the lane of a talk that fell is the working session's.
  let row = Queued {
    lane: Addressed::Live,
    ..Queued::default()
  };

  instructions::queue(talk.scratch.db(), AGENT, ROOM, "a result nobody there takes", &row)
    .await
    .unwrap();
  talk.pass().await;
  talk.reaches("a result nobody there takes").await;

  assert_eq!(talk.handed("a result nobody there takes"), [MAIN]);
}

#[tokio::test]
async fn a_talk_that_failed_while_let_go_answers_again_after_its_reconnect() {
  let session = answering().failing_at("@live-").holding_sends(&[1, 2]);
  let talk = talking(session, apart(), HELD, HELD).await;

  talk.open().await;
  until("the opening send", || talk.session.working()).await;
  talk.close().await;
  talk.session.let_go();
  until("the try made though let go", || talk.handed(OPENS).len() == 2).await;
  talk.session.mended();
  talk.session.let_go();
  talk.rests().await;
  talk.open().await;
  talk.part(1, "said after the reconnect").await;
  talk.reaches("said after the reconnect").await;

  assert_eq!(talk.handed("said after the reconnect"), [LIVE]);
}

#[tokio::test]
async fn a_reconnect_goes_on_the_same_talk_and_a_lost_one_does_not_keep_the_room() {
  let talk = talking(answering(), apart(), HELD, HELD).await;

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  talk.close().await;
  talk.open().await;
  talk.part(1, "said after the reconnect").await;
  talk.reaches("said after the reconnect").await;

  assert_eq!(talk.handed("said after the reconnect"), [LIVE]);
  assert_eq!(talk.handed(OPENS).len(), 1, "no second opening");
  assert!(talk.front.standing.agency.rested().is_empty(), "a talk that goes on is not put to rest");

  // Never closed: once nothing is heard for the idle span, what is written goes on to the working session.
  let talk = talking(answering(), apart(), HELD, SOON).await;

  talk.open().await;
  talk.reaches(OPENS).await;
  let receiver = talk.front.receiver();

  until("the room handed back", || !receiver.talk_lanes().answers(ROOM, AGENT)).await;
  talk.written(ROOM, 900, "written long after").await;
  talk.reaches("written long after").await;

  assert_eq!(talk.handed("written long after"), [MAIN]);
}

#[tokio::test]
async fn a_talk_reconnected_after_a_rest_and_dropped_again_gives_the_room_back() {
  let talk = talking(answering(), apart(), HELD, SOON).await;
  let receiver = talk.front.receiver();

  for _ in 0..2 {
    talk.open().await;
    until("the room handed back", || !receiver.talk_lanes().answers(ROOM, AGENT)).await;
  }

  talk.written(ROOM, 900, "written long after").await;
  talk.reaches("written long after").await;

  assert_eq!(talk.handed("written long after"), [MAIN]);
}

#[tokio::test]
async fn a_talk_s_end_hands_its_summary_over_once_and_leaves_its_session_resting() {
  let talk = talking(answering(), apart(), SOON, HELD).await;

  talk.open().await;
  talk.part(1, "the first thing").await;
  talk.reaches("the first thing").await;
  talk.part(2, "the second thing").await;
  talk.reaches("the second thing").await;
  talk.rests().await;
  talk.close().await;

  let row = talk.row().await;

  assert!(row.contains("Answered."), "{row}");
  assert_eq!(talk.handed(SUMMARY_ASK), [LIVE]);
  assert!(talk.handed(AGAIN).is_empty(), "the ask to sum up opens nothing");
  talk.rests().await;
  assert_eq!(talk.rows().await.len(), 1);
  assert!(talk.front.standing.agency.ended().is_empty(), "the session is kept");
  until("the session put to rest", || talk.front.standing.agency.rested() == [LIVE]).await;

  // The next talk of a session kept is told only what passed since.
  let receiver = talk.front.receiver();

  until("the talk gone", || !receiver.talk_lanes().stands(ROOM)).await;
  talk.open().await;
  talk.reaches(AGAIN).await;
  assert_eq!(talk.handed(OPENS).len(), 1);
}

#[tokio::test]
async fn an_idle_talk_is_put_to_rest_only_once_it_ends() {
  let talk = talking(answering(), apart(), SOON, SOON).await;
  let receiver = talk.front.receiver();

  talk.open().await;
  until("the room handed back", || !receiver.talk_lanes().answers(ROOM, AGENT)).await;
  talk.rests().await;
  assert!(talk.front.standing.agency.rested().is_empty(), "its web still holds the talk");

  talk.close().await;
  until("the session put to rest", || talk.front.standing.agency.rested() == [LIVE]).await;
}

#[tokio::test]
async fn a_talk_that_cannot_answer_is_shown_so_until_the_working_session_answers() {
  let (talk, events) = talking_on_screen(answering().failing_at("@live-")).await;
  let unable = || events.picture()["unable"].clone();

  talk.open().await;
  until("the talk shown unable", || unable() == json!([{ "chatId": ROOM, "agent": AGENT }])).await;
  talk.part(1, "are you there").await;
  talk.reaches("are you there").await;
  until("the mark let go", || unable() == json!([])).await;
}

#[tokio::test]
async fn words_of_a_round_that_failed_after_its_talk_ended_go_to_the_working_session() {
  let session = answering().failing_at("@live-").holding_sends(&[1]);
  let talk = talking(session, apart(), SOON, HELD).await;
  let lanes = talk.front.receiver().talk_lanes().clone();

  talk.open().await;
  until("the opening send", || talk.session.working()).await;
  talk.part(1, "said as it ended").await;
  talk.close().await;
  until("the talk given up", || !lanes.awaited(ROOM)).await;
  talk.session.let_go();
  talk.reaches("said as it ended").await;
  talk.rests().await;

  let carried = talk.session.carried();
  let working = |(to, prompt): &(String, String)| to == MAIN && prompt.contains("said as it ended");

  assert!(carried.iter().any(working), "{carried:?}");
  assert_eq!(talk.handed(OPENS).len(), 1);
}

#[tokio::test]
async fn a_talk_session_that_opens_at_the_next_try_is_shown_able_before_anyone_speaks() {
  let session = answering().failing_at("@live-").holding_sends(&[2]);
  let (talk, events) = talking_on_screen(session).await;
  let unable = || events.picture()["unable"].clone();

  talk.open().await;
  until("the second opening", || talk.handed(OPENS).len() == 2 && talk.session.working()).await;
  assert_eq!(unable(), json!([{ "chatId": ROOM, "agent": AGENT }]));
  talk.session.mended();
  talk.session.let_go();
  until("the mark let go", || unable() == json!([])).await;
}

#[tokio::test]
async fn a_short_talk_holding_news_is_still_summed_up() {
  let talk = talking(answering(), apart(), SOON, HELD).await;

  talk.open().await;
  talk.part(1, "the first thing").await;
  talk.reaches("the first thing").await;
  talk.rests().await;

  let news = Queued {
    lane: Addressed::Live,
    ..Queued::default()
  };

  instructions::queue(talk.scratch.db(), AGENT, ROOM, "the bench is built", &news)
    .await
    .unwrap();
  talk.pass().await;
  talk.reaches("the bench is built").await;
  talk.rests().await;
  talk.close().await;

  // The news' own row stands before the summary's.
  let summed = async {
    while !talk.row().await.contains("Answered.") {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  };

  tokio::time::timeout(Duration::from_secs(20), summed)
    .await
    .expect("the summary never came");
  assert_eq!(talk.handed(SUMMARY_ASK), [LIVE]);
}

#[tokio::test]
async fn a_summary_the_talk_s_session_cannot_write_is_the_talk_s_lines() {
  let talk = talking(answering(), apart(), SOON, HELD).await;

  talk.open().await;
  talk.part(1, "the first thing").await;
  talk.part(2, "the second thing").await;
  talk.reaches("the second thing").await;
  talk.rests().await;
  talk.session.end_as(Some(json!({ "outcome": "failed", "reason": "the program died" })));
  talk.close().await;

  let row = talk.row().await;

  assert!(row.contains("the first thing") && row.contains("the second thing"), "{row}");
}

#[tokio::test]
async fn a_summary_send_a_talk_opened_again_spoke_into_leaves_the_talk_s_lines() {
  let talk = talking(answering(), apart(), SOON, HELD).await;

  talk.open().await;
  talk.part(1, "the first thing").await;
  talk.part(2, "the second thing").await;
  talk.reaches("the second thing").await;
  talk.rests().await;
  talk
    .session
    .end_as(Some(json!({ "outcome": "answered", "answer": "A kettle and a drill." })));
  talk.session.hold_next();
  talk.close().await;
  until("the summary's send", || !talk.handed(SUMMARY_ASK).is_empty()).await;
  talk.open().await;
  talk.part(3, "the third thing").await;
  talk.reaches("the third thing").await;
  talk.session.let_go();

  let row = talk.row().await;

  assert!(row.contains("the first thing") && !row.contains("A kettle and a drill."), "{row}");
}

#[tokio::test]
async fn a_lost_talk_is_not_summed_up_once_the_grace_passes_and_goes_on_where_its_web_comes_back() {
  let talk =
    talking_as(answering(), apart(), SOON, HELD, |receiver| receiver.keeping_lost_talks_for(HELD)).await;

  talk.open().await;
  talk.part(1, "the first thing").await;
  talk.part(2, "the second thing").await;
  talk.reaches("the second thing").await;
  talk.rests().await;
  talk.lose().await;
  tokio::time::sleep(SOON * 3).await;

  assert!(talk.front.receiver().talk_lanes().awaited(ROOM));
  assert!(talk.rows().await.is_empty(), "nothing was handed over");

  talk.open().await;
  talk.part(3, "said after the gap").await;
  talk.reaches("said after the gap").await;

  assert_eq!(talk.handed("said after the gap"), [LIVE]);
  assert_eq!(talk.handed(OPENS).len(), 1, "no second opening");
}

#[tokio::test]
async fn a_lost_talk_whose_web_stays_away_is_summed_up_once() {
  let talk =
    talking_as(answering(), apart(), HELD, HELD, |receiver| receiver.keeping_lost_talks_for(SOON)).await;

  talk.open().await;
  talk.part(1, "the first thing").await;
  talk.part(2, "the second thing").await;
  talk.reaches("the second thing").await;
  talk.rests().await;
  talk.lose().await;
  talk.row().await;

  let receiver = talk.front.receiver();

  until("the talk gone", || !receiver.talk_lanes().stands(ROOM)).await;

  assert_eq!(talk.rows().await.len(), 1);
}

// What a stopped process held of the room's talk, gone, and the next one's start.
async fn restarted(talk: &Talking) {
  let receiver = talk.front.receiver();

  receiver.talk_lanes().forget(ROOM);
  talk_lane::recover(&receiver).await.unwrap();
}

#[tokio::test]
async fn a_talk_left_open_by_a_stopped_process_goes_on_where_its_web_comes_back() {
  let talk = talking(answering(), apart(), HELD, HELD).await;

  talk.open().await;
  talk.part(1, "the first thing").await;
  talk.reaches("the first thing").await;
  talk.rests().await;
  restarted(&talk).await;

  let receiver = talk.front.receiver();

  assert!(receiver.talk_lanes().awaited(ROOM));
  assert_eq!(talk_lane::standing(&receiver, now_ms() + 3_600_000), 1, "a deployment waits on it");

  talk.open().await;
  talk.part(2, "said after the restart").await;
  talk.reaches("said after the restart").await;

  assert_eq!(talk.handed("said after the restart"), [LIVE]);
  assert_eq!(talk.handed(OPENS).len(), 1, "no second opening");
  assert!(talk.rows().await.is_empty(), "nothing was handed over");
}

#[tokio::test]
async fn a_talk_left_open_whose_web_stays_away_is_handed_over_once() {
  let talk = talking(answering(), apart(), SOON, HELD).await;

  talk.open().await;
  talk.part(1, "the first thing").await;
  talk.part(2, "the second thing").await;
  talk.reaches("the second thing").await;
  talk.rests().await;
  restarted(&talk).await;

  let receiver = talk.front.receiver();

  talk_lane::recover(&receiver).await.unwrap();

  talk.row().await;
  until("the talk gone", || !receiver.talk_lanes().stands(ROOM)).await;
  talk_lane::recover(&receiver).await.unwrap();

  assert_eq!(talk.rows().await.len(), 1);
}

#[tokio::test]
async fn a_talk_an_earlier_release_left_open_is_handed_over_at_the_start() {
  let talk = talking(answering(), apart(), HELD, HELD).await;

  talk.open().await;
  talk.part(1, "the first thing").await;
  talk.part(2, "the second thing").await;
  talk.reaches("the second thing").await;
  talk.rests().await;

  let older = r#"UPDATE "settings" SET "value" = ("value"::jsonb - 'since')::text WHERE "key" = $1"#;

  talk.scratch.run(older, vec![format!("live_talk:{ROOM}:{AGENT}").into()]).await;
  restarted(&talk).await;

  let rows = talk.rows().await;

  assert_eq!(rows.len(), 1, "{rows:?}");
  assert!(rows[0].contains("the second thing"));
}

#[tokio::test]
async fn words_left_unread_by_a_restart_are_answered_once_by_the_talk_that_comes_back() {
  let talk = talking(answering(), apart(), HELD, HELD).await;
  let words = "said just before the restart";

  talk.open().await;
  talk.part(1, words).await;
  talk.reaches(words).await;
  talk.rests().await;

  let receiver = talk.front.receiver();
  let unread = r#"UPDATE "chat_reads" SET "last_read_message_id" =
       (SELECT MIN("message_id") - 1 FROM "messages" WHERE "chat_id" = $1 AND "kind" = 'live')
       WHERE "chat_id" = $1"#;

  talk.scratch.run(unread, vec![ROOM.into()]).await;
  restarted(&talk).await;

  // The next process's conversations, which remember no line.
  let after = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings(), AGENT);

  bmo_receiver::chat::restart::resume_backlog(&receiver, &after).await.unwrap();
  assert_eq!(talk.handed(words).len(), 1, "they wait for the talk");

  talk.open().await;
  until("the words again", || talk.handed(words).len() == 2).await;
  until("the round's end", || after.idle() && !talk.session.working()).await;

  assert_eq!(talk.handed(words), [LIVE, LIVE]);
}

#[tokio::test]
async fn with_no_exchange_nothing_passes_either_way() {
  let settings = json!({ "liveAnswer": "separate", "liveExchange": false });
  let talk = talking(answering(), settings, SOON, HELD).await;

  situation::write(talk.scratch.db(), ROOM, "the working session is measuring a bench", None)
    .await
    .unwrap();
  talk.open().await;
  talk.part(1, "the first thing").await;
  talk.part(2, "the second thing").await;
  talk.reaches("the second thing").await;
  talk.written(ROOM, 900, "written during the talk").await;
  talk.reaches("written during the talk").await;
  talk.rests().await;

  assert_eq!(talk.handed("written during the talk"), [MAIN]);
  assert!(!talk.handed("measuring a bench").contains(&LIVE.to_owned()));

  talk.close().await;

  let receiver = talk.front.receiver();

  until("the talk gone", || !receiver.talk_lanes().stands(ROOM)).await;

  assert!(talk.handed(SUMMARY_ASK).is_empty());
  assert!(talk.rows().await.is_empty());
}

#[tokio::test]
async fn two_rounds_in_one_room_s_agent_are_told_apart_by_the_session_each_call_names() {
  let talk = talking(answering().holding_sends(&[1, 2]), apart(), HELD, HELD).await;

  talk.written(WORK, 1, "a long piece of work").await;
  until("the main lane's send", || talk.session.working()).await;
  talk.open().await;
  until("the talk's send", || talk.session.carried().len() == 2).await;

  let asks = |session: Option<&str>, room| talk.runner.asking_round(AGENT, session, room);

  assert!(asks(Some(LIVE), ROOM) && asks(Some(MAIN), WORK));
  assert!(!asks(Some(LIVE), WORK), "a talk's call reaches no other lane's round");
  assert!(!asks(Some(MAIN), ROOM), "the working session's call reaches no talk's round");
  assert!(!asks(Some("agent-b@live-42"), ROOM), "another agent's session is no lane of this one");
  assert_eq!(talk.runner.answering(AGENT).len(), 2);

  let says = |session: &'static str, room| {
    let saying = Saying {
      words: "a line".to_owned(),
      send: None,
      reply_to: None,
      via: None,
      spoken: None,
      unread: vec![],
    };

    talk.runner.say(AGENT, Some(session), room, room, saying)
  };

  assert!(says(LIVE, ROOM).await.is_ok());
  assert!(says(MAIN, WORK).await.is_ok());
  assert!(says(LIVE, WORK).await.is_err());
  assert!(says(MAIN, ROOM).await.is_err());

  talk.session.let_go();
  talk.session.let_go();
}

#[tokio::test]
async fn what_was_answered_gathers_in_one_report_that_wakes_nothing() {
  let talk = talking(answering().holding_sends(&[2, 3, 4]), apart(), HELD, HELD).await;

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;

  for (part, (words, answer)) in
    [("how are you", "quite well"), ("and the weather", "rainy")].into_iter().enumerate()
  {
    talk.part(part as u64 + 1, words).await;
    until("the part's send", || !talk.handed(words).is_empty() && talk.session.working()).await;
    talk.answers(LIVE, answer).await;
    talk.session.let_go();
    talk.rests().await;
  }

  let waited = tokio::time::timeout(Duration::from_secs(20), async {
    while !talk.riding().await.iter().any(|(text, _)| text.contains("rainy")) {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  });

  waited.await.expect("both exchanges never gathered");

  let rows = talk.riding().await;
  let (text, rides) = rows.first().expect("a gathered report");

  assert_eq!((rows.len(), *rides), (1, 2), "{rows:?}");

  for said in ["how are you", "quite well", "and the weather", "rainy"] {
    assert!(text.contains(said), "{said}: {text}");
  }

  talk.pass().await;
  assert!(talk.handed("quite well").iter().all(|session| session == LIVE), "nothing wakes for it");

  // The round it rides hears it, and may set an answer right aloud.
  instructions::deliver_riders(&talk.front.receiver(), &talk.runner, AGENT, ROOM)
    .await
    .unwrap();
  talk.reaches("quite well").await;
  until("the round reading it", || talk.handed("quite well").contains(&MAIN.to_owned())).await;
  assert!(
    !talk.runner.in_quiet_round(AGENT, Some(MAIN), ROOM),
    "its say is not refused as a quiet round's"
  );
  talk.answers(MAIN, "no, sunny").await;
  talk.session.let_go();
}

#[tokio::test]
async fn a_cancel_handed_over_joins_the_round_working_in_another_room_without_cutting_it() {
  let settings = json!({ "liveAnswer": "separate", "sessionScope": "agent" });
  let talk = talking(answering().holding_sends(&[1, 2]), settings, HELD, HELD).await;

  talk.written(WORK, 1, "a long piece of work").await;
  until("the main lane's send", || talk.session.working()).await;
  talk.open().await;
  until("the talk's send", || talk.session.carried().len() == 2).await;

  let (refused, answer) = talk.hands_over(MAIN, "cancel", "drop the bench").await;

  assert_eq!((refused, answer["code"].as_str()), (StatusCode::FORBIDDEN, Some("not-talk-session")));

  talk.part(1, "stop the bench").await;
  until("the talk's words", || !talk.handed("stop the bench").is_empty()).await;

  let (status, answer) = talk.hands_over(LIVE, "cancel", "drop the bench").await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  talk.pass().await;
  talk.reaches("drop the bench").await;

  assert_eq!(talk.handed("drop the bench"), [MAIN]);
  // The last push is the handed work: it cuts nothing, where the talk's own words do.
  assert_eq!(talk.front.standing.agency.pushed_now.lock().unwrap().last(), Some(&false));

  // Who spoke in the talk is among those the round answers, and nothing else is brought into it.
  let rounds = talk.runner.answering(AGENT);
  let working = rounds.iter().find(|round| round.room == WORK).expect("the round in the other room");

  assert!(working.peoples.contains(&OWNER) && !working.brought_in, "{working:?}");

  // Held by that round, it is not taken for one no conversation holds.
  instructions::reconcile(talk.scratch.db(), &talk.runner).await.unwrap();
  talk.pass().await;

  assert_eq!(talk.handed("drop the bench"), [MAIN]);

  talk.session.let_go();
  talk.session.let_go();
}

#[tokio::test]
async fn with_no_exchange_the_talk_hands_nothing_over() {
  let settings = json!({ "liveAnswer": "separate", "liveExchange": false });
  let talk = talking(answering().holding_the_first(), settings, HELD, HELD).await;

  talk.open().await;
  until("the talk's send", || talk.session.working()).await;

  let (status, answer) = talk.hands_over(LIVE, "ask", "the bench").await;

  assert_eq!((status, answer["code"].as_str()), (StatusCode::CONFLICT, Some("exchange-off")));
  assert!(talk.riding().await.is_empty());
  talk.session.let_go();
}

#[tokio::test]
async fn rows_addressed_to_the_two_lanes_reach_each_its_own_and_are_never_let_go_for_failing() {
  let talk = talking(answering(), apart(), SOON, HELD).await;
  let db = talk.scratch.db();
  let row = |lane| Queued {
    publisher: Some("live-talk"),
    lane,
    ..Queued::default()
  };

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  instructions::queue(db, AGENT, ROOM, "a result for the talk", &row(Addressed::Live))
    .await
    .unwrap();

  let id = instructions::queue(db, AGENT, ROOM, "a report for the work", &row(Addressed::Room))
    .await
    .unwrap();

  // Handed, failed past the limit any other row is let go at, and cut off by a restart: still owed.
  talk.handed_at(Some(1)).await;

  for _ in 0..6 {
    let given = instructions::give_back(db, "a-round", &[id], true, "the program died").await.unwrap();

    assert_eq!(given, [id], "it waits again however often it failed");
    talk.handed_at(Some(1)).await;
  }

  instructions::requeue_interrupted(db, &[]).await.unwrap();
  assert_eq!(talk.riding().await.len(), 2, "both wait again");
  talk.pass().await;
  talk.reaches("a result for the talk").await;
  talk.reaches("a report for the work").await;
  talk.rests().await;
  talk.pass().await;

  assert_eq!(talk.handed("a result for the talk"), [LIVE]);
  assert_eq!(talk.handed("a report for the work"), [MAIN]);

  // What still waits for the talk's lane when it ends is the working lane's.
  instructions::queue(db, AGENT, ROOM, "a late result", &row(Addressed::Live))
    .await
    .unwrap();
  talk.close().await;

  let receiver = talk.front.receiver();

  until("the talk gone", || !receiver.talk_lanes().stands(ROOM)).await;
  talk.pass().await;
  talk.reaches("a late result").await;

  assert_eq!(talk.handed("a late result"), [MAIN]);
}

#[tokio::test]
async fn an_instruction_queued_for_the_talk_reaches_its_session_once_and_the_working_one_after_it() {
  let talk = talking(answering(), apart(), SOON, HELD).await;
  let queue = async |order: &str| {
    let body =
      json!({ "agentName": AGENT, "room": ROOM, "live": true, "sort": "work", "said": { "order": order } });
    let (status, answer) = post(&talk.front, "/instructions", body).await;

    assert_eq!(status, StatusCode::CREATED, "{answer}");
  };

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  queue("a result during the talk").await;
  talk.pass().await;
  talk.reaches("a result during the talk").await;
  talk.rests().await;
  talk.close().await;

  let receiver = talk.front.receiver();

  until("the talk gone", || !receiver.talk_lanes().stands(ROOM)).await;
  queue("a result after the talk").await;
  talk.pass().await;
  talk.reaches("a result after the talk").await;
  talk.rests().await;
  talk.pass().await;

  assert_eq!(talk.handed("a result during the talk"), [LIVE]);
  assert_eq!(talk.handed("a result after the talk"), [MAIN]);
}

#[tokio::test]
async fn a_talk_too_short_to_sum_up_is_reported_as_it_ends() {
  let talk = talking(answering(), apart(), SOON, HELD).await;

  talk.open().await;
  talk.part(1, "the only thing").await;
  talk.reaches("the only thing").await;
  talk.rests().await;
  talk.close().await;

  let row = talk.row().await;

  assert!(row.contains("the only thing"), "{row}");
  assert!(talk.handed(SUMMARY_ASK).is_empty());
}

#[tokio::test]
async fn what_is_handed_over_goes_at_once_until_it_has_failed_too_often() {
  let talk = talking(answering(), apart(), SOON, HELD).await;
  let db = talk.scratch.db();
  let receiver = talk.front.receiver();
  let row = Queued {
    publisher: Some("live-talk"),
    ..Queued::default()
  };
  // A pass just after another row woke a cold session.
  let pass = async || {
    let mut woken = now_ms();

    instructions::deliver_pending(&receiver, &talk.runner, &mut woken, now_ms(), 3_600_000)
      .await
      .unwrap();
  };
  let id = instructions::queue(db, AGENT, ROOM, "work to hold back", &row).await.unwrap();

  for _ in 0..6 {
    instructions::give_back(db, "a-round", &[id], true, "the program died").await.unwrap();
  }

  pass().await;
  instructions::queue(db, AGENT, ROOM, "work to do now", &row).await.unwrap();
  pass().await;
  talk.reaches("work to do now").await;

  assert!(talk.handed("work to hold back").is_empty());
}

#[tokio::test]
async fn what_the_working_session_says_into_the_talk_s_room_is_told_there_once_by_the_talk() {
  let talk = talking(answering().holding_sends(&[2]), apart(), HELD, HELD).await;

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;

  let input = json!({ "text": "the bench is done", "about": "the\nbench run", "urgent": true });
  let answer = talk.sends_with(MAIN, "say", input).await;

  assert!(answer["lines"][0].as_str().unwrap().contains("not in the room yet"), "{answer}");
  assert_eq!(talk.lines_saying("the bench is done").await, 0);

  talk.pass().await;
  talk.reaches("the bench is done").await;
  until("the round telling it", || talk.session.working()).await;
  talk.sends(LIVE, "say", "the bench is done").await;

  assert_eq!(talk.lines_saying("the bench is done").await, 1);
  assert_eq!(talk.handed("the bench is done"), [LIVE]);
  assert_eq!(talk.handed("the bench run"), [LIVE]);
  assert_eq!(talk.handed(&CHAT_ROUND.live_lane.handed_urgent), [LIVE]);
  talk.session.let_go();
}

#[tokio::test]
async fn words_for_the_talk_s_session_that_name_no_matter_are_handed_to_it_as_written() {
  let talk = talking(answering(), apart(), HELD, HELD).await;

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;

  for (tool, input, words) in [
    ("say", json!({ "text": "the bench is done" }), "the bench is done"),
    (
      "speak",
      json!({ "text": "the chart is ready", "about": " ", "urgent": true }),
      "the chart is ready",
    ),
  ] {
    let answer = talk.sends_with(MAIN, tool, input).await;

    assert!(answer["lines"][0].as_str().unwrap().contains("not in the room yet"), "{answer}");

    talk.pass().await;
    talk.reaches(words).await;
    talk.rests().await;

    assert_eq!(talk.handed(words), [LIVE]);
    assert_eq!(talk.lines_saying(words).await, 0);
  }

  assert_eq!(talk.handed(&CHAT_ROUND.live_lane.handed_unnamed), [LIVE, LIVE]);
  assert_eq!(talk.handed(&CHAT_ROUND.live_lane.handed_urgent), [LIVE]);
}

#[tokio::test]
async fn once_no_talk_takes_them_words_go_to_the_working_session_and_notices_of_sends_go_nowhere() {
  let talk = talking(answering(), apart(), SOON, HELD).await;
  let receiver = talk.front.receiver();

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  let told = talk_handdown::Told {
    how: "say",
    words: "words nobody told",
    about: "the bench",
    urgent: false,
  };

  talk_handdown::handed_down(&receiver, ROOM, AGENT, told).await.unwrap();
  talk_handdown::sent(&receiver, ROOM, AGENT, "a file", "the chart").await.unwrap();
  talk.close().await;
  until("the talk gone", || !receiver.talk_lanes().stands(ROOM)).await;
  talk.pass().await;
  talk.reaches("words nobody told").await;
  talk.rests().await;
  talk.pass().await;

  assert_eq!(talk.handed("words nobody told"), [MAIN]);
  assert!(talk.handed("the chart").is_empty());
}

#[tokio::test]
async fn a_send_of_the_talk_s_session_carries_the_working_state_where_it_changed() {
  let talk = talking(answering(), apart(), HELD, HELD).await;
  let agency = &talk.front.standing.agency;

  talk.open().await;
  talk.reaches("[work] now: idle").await;
  talk.rests().await;

  for (id, orderer) in [(12, AGENT), (13, "agent-b")] {
    let item = json!({ "id": id, "title": format!("work {id}"), "state": "leased", "account": OWNERS_ACCOUNT,
      "roomId": ROOM, "labels": { "ordered-by": orderer } });
    let job = json!({ "id": id, "itemId": id, "roleName": "coder", "state": "running" });

    talk
      .front
      .standing
      .job
      .items
      .lock()
      .unwrap()
      .push(serde_json::from_value(item).unwrap());
    agency.running.lock().unwrap().push(serde_json::from_value(job).unwrap());
  }
  talk.part(1, "how is it going").await;
  talk.reaches("how is it going").await;
  talk.rests().await;
  talk.part(2, "and now").await;
  talk.reaches("#12 work 12 (in progress as coder)").await;
  talk.rests().await;
  talk.part(3, "and then").await;
  talk.reaches("and then").await;
  talk.rests().await;

  assert_eq!(talk.handed("#12 work 12"), [LIVE], "unchanged, it is not told again");
  assert!(
    talk.handed("[work]").iter().all(|session| session == LIVE),
    "nothing asks the working session"
  );
  assert!(talk.handed("#13").is_empty(), "another agent's item is not told");
}

#[tokio::test]
async fn with_no_exchange_nothing_is_queued_and_the_working_session_s_speech_goes_out_written() {
  let settings = json!({ "liveAnswer": "separate", "liveExchange": false });
  // The working session's round stays open until its `speak` has arrived.
  let talk = talking(answering().holding_sends(&[3]), settings, SOON, HELD).await;

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  talk.part(1, "start the bench").await;
  talk.reaches("start the bench").await;
  talk.rests().await;

  talk.written(ROOM, 2, "typed work").await;
  until("the working session's send", || !talk.handed("typed work").is_empty()).await;
  talk.sends(MAIN, "speak", "the result is in").await;
  talk.session.let_go();
  talk.rests().await;

  assert_eq!(talk.lines_saying("the result is in").await, 1);
  talk.close().await;

  let receiver = talk.front.receiver();

  until("the talk gone", || !receiver.talk_lanes().stands(ROOM)).await;

  assert_eq!(talk.ever_queued().await, 0);
  assert!(talk.handed("[work] asked in this talk").is_empty());
}

// The exchange with the working session is what is off; what was said in another room is still the agent's to know.
#[tokio::test]
async fn with_no_exchange_the_talk_s_session_is_still_told_what_was_said_elsewhere() {
  let settings = json!({ "liveAnswer": "separate", "liveExchange": false });
  let talk = talking(answering(), settings, HELD, HELD).await;
  let receiver = talk.front.receiver();
  let project = -20;

  kept_private_to(&receiver, ROOM, OWNERS_ACCOUNT).await;
  providers::choose(receiver.db(), project, &[Road::Record.key().to_owned()])
    .await
    .unwrap();
  let_in(receiver.db(), project, OWNERS_ACCOUNT, OWNERS_ACCOUNT).await.unwrap();
  let said = Inbound {
    sent_at: now_ms(),
    ..said_in(project, 1, "the green gate")
  };

  rows::save_message(receiver.db(), &said, None, None).await.unwrap();

  talk.open().await;
  talk.reaches("the green gate").await;

  assert_eq!(talk.handed("the green gate"), [LIVE]);
}

#[tokio::test]
async fn work_in_a_room_the_talk_s_room_may_not_see_is_told_only_as_busy() {
  let settings = json!({ "liveAnswer": "separate", "sessionScope": "agent" });
  let talk = talking(answering().holding_sends(&[1]), settings, HELD, HELD).await;

  talk.written(WORK, 1, "a long piece of work").await;
  until("the main lane's send", || talk.session.working()).await;
  talk.open().await;
  talk.reaches("[work] now:").await;

  assert_eq!(talk.handed("[work] now: busy elsewhere"), [LIVE]);
  assert!(talk.handed("in chat -601").is_empty());
  talk.session.let_go();
}

#[tokio::test]
async fn a_talk_in_the_served_person_s_own_room_is_told_what_works_in_a_room_they_are_in() {
  let settings = json!({ "liveAnswer": "separate", "sessionScope": "agent" });
  let talk = talking(answering().holding_sends(&[1]), settings, HELD, HELD).await;

  let receiver = talk.front.receiver();

  providers::choose(receiver.db(), WORK, &[Road::Record.key().to_owned()]).await.unwrap();
  let_in(receiver.db(), WORK, OWNERS_ACCOUNT, OWNERS_ACCOUNT).await.unwrap();
  talk.written(WORK, 1, "a long piece of work").await;
  until("the main lane's send", || talk.session.working()).await;
  talk.open().await;
  talk.reaches("[work] now:").await;

  assert_eq!(talk.handed("in chat -601"), [LIVE]);
  talk.session.let_go();
}

#[tokio::test]
async fn a_voice_note_of_the_working_session_goes_out_at_once_and_the_talk_is_only_told() {
  let talk = talking(answering().holding_sends(&[2]), apart(), HELD, HELD).await;

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  talk.written(WORK, 1, "send the chart").await;
  until("the main lane's send", || talk.session.working()).await;

  let file = tempfile::NamedTempFile::new().unwrap();

  std::fs::write(file.path(), "chart").unwrap();

  let asker = json!({ "room": ROOM, "agentName": AGENT, "session": MAIN, "by": format!("chat:{WORK}") });
  let input = json!({ "path": file.path(), "said": "the chart", "transcript": "the chart" });
  let body = json!({ "asker": asker, "tool": "voice", "input": input });
  let (status, answer) = post(&talk.front, "/sends", body).await;

  assert_eq!((status, &answer["refusal"]), (StatusCode::OK, &Value::Null), "{answer}");
  talk.pass().await;
  talk.reaches("sent a voice note into chat 42").await;

  assert_eq!(talk.handed("sent a voice note into chat 42"), [LIVE]);
  talk.session.let_go();
}

// Talks on, answered apart and told of the working session's work.
fn told() -> Value {
  json!({ "liveAnswer": "separate", "liveOn": true })
}

const NOTE: &str = "Bench stands at two of five runs; ask which model comes next.";
const NOTE_ASK: &str = "situation note, room ";

impl Talking {
  // Something the working session is to do in `room`, which its round says no line of.
  async fn works(&self, room: i64, words: &str) {
    let queued = Queued {
      publisher: Some("job"),
      ..Queued::default()
    };

    instructions::queue(self.scratch.db(), AGENT, room, words, &queued).await.unwrap();
    self.pass().await;
  }

  // Passes over the pending rows until `words` reached a session.
  async fn passes_to(&self, words: &str) {
    let waited = tokio::time::timeout(Duration::from_secs(20), async {
      while self.handed(words).is_empty() {
        self.pass().await;
        tokio::time::sleep(Duration::from_millis(5)).await;
      }
    });

    waited.await.expect("the words never reached a session")
  }

  async fn note(&self) -> Option<String> {
    situation::read(self.scratch.db(), ROOM, &words()).await.unwrap()
  }
}

#[tokio::test]
async fn a_working_round_renews_the_note_a_later_talk_opens_on() {
  let session = answering().showing_situations().answering(&["Done.", NOTE]);
  let talk = talking(session, told(), HELD, HELD).await;

  talk.works(ROOM, "the bench job ended").await;

  let waited = tokio::time::timeout(Duration::from_secs(20), async {
    while talk.note().await.is_none() {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  });

  waited.await.expect("the note was never renewed");
  talk.open().await;
  talk.reaches(NOTE).await;

  assert_eq!(talk.note().await.as_deref(), Some(NOTE));
  assert_eq!(talk.handed(NOTE), [LIVE]);
}

#[tokio::test]
async fn a_working_round_renews_no_note_through_a_session_no_send_has_opened() {
  let talk = talking(answering().showing_situations(), told(), HELD, HELD).await;

  talk.session.unopened(true);

  let started = talk.session.starts.lock().unwrap().len();

  talk.works(ROOM, "the bench job ended").await;

  // The round starts its session once and the renewal once more, to read its state.
  let waited = tokio::time::timeout(Duration::from_secs(20), async {
    while talk.session.starts.lock().unwrap().len() < started + 2 {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  });

  waited.await.expect("the renewal never looked at the session");
  // The next round stands behind the renewal, so whatever that sent has gone in by now.
  talk.works(ROOM, "another job ended").await;
  talk.reaches("another job ended").await;
  talk.rests().await;

  assert!(talk.handed(NOTE_ASK).is_empty());
}

#[tokio::test]
async fn a_note_renewed_during_a_talk_reaches_the_talk_s_session_once() {
  let session = answering().showing_situations().answering(&["ready", "Done.", NOTE]);
  let talk = talking(session, told(), HELD, HELD).await;

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  talk.works(ROOM, "the bench job ended").await;
  talk.passes_to(NOTE).await;
  talk.rests().await;
  talk.pass().await;

  assert_eq!(talk.handed(NOTE), [LIVE]);
}

#[tokio::test]
async fn a_renewal_that_got_no_note_tells_the_talk_nothing_and_the_next_round_s_writes_it() {
  let answers = ["ready", "Done.", "A kettle and a drill.", "Done.", NOTE, NOTE];
  let session = answering().showing_situations().answering(&answers).holding_sends(&[3]);
  let talk = talking(session, told(), HELD, HELD).await;

  let named = Statement::from_sql_and_values(
    DbBackend::Postgres,
    r#"INSERT INTO "room_supervisors" ("chat_id", "supervisor") VALUES ($1, $2)"#,
    [WORK.into(), AGENT.into()],
  );

  talk.scratch.db().execute(named).await.unwrap();
  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  talk.works(ROOM, "the bench job ended").await;
  until("the note's send", || !talk.handed(NOTE_ASK).is_empty()).await;
  talk.written(WORK, 1, "the drill is charging").await;
  talk.reaches("the drill is charging").await;
  talk.session.let_go();
  talk.rests().await;

  assert_eq!(talk.note().await, None);
  assert!(talk.handed("A kettle and a drill.").is_empty());

  // Work in another room, so the talk's room is renewed only for having got no note.
  talk.works(WORK, "another job ended").await;
  talk.passes_to(NOTE).await;
  talk.rests().await;
  talk.pass().await;

  assert_eq!(talk.handed(NOTE), [LIVE]);
}

#[tokio::test]
async fn work_of_the_one_session_in_another_room_renews_the_talk_room_s_note() {
  let mut settings = told();

  settings["sessionScope"] = json!("agent");

  let session = answering().showing_situations().answering(&["ready", "Done.", "", NOTE]);
  let talk = talking(session, settings, HELD, HELD).await;

  let named = Statement::from_sql_and_values(
    DbBackend::Postgres,
    r#"INSERT INTO "room_supervisors" ("chat_id", "supervisor") VALUES ($1, $2)"#,
    [WORK.into(), AGENT.into()],
  );

  talk.scratch.db().execute(named).await.unwrap();
  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  talk.works(WORK, "the bench job ended").await;
  talk.passes_to(NOTE).await;

  assert_eq!(talk.note().await.as_deref(), Some(NOTE));
  assert_eq!(talk.handed(NOTE), [LIVE]);
}

#[tokio::test]
async fn with_no_exchange_a_working_round_writes_no_note_for_the_talk() {
  let mut settings = told();

  settings["liveExchange"] = json!(false);

  let talk = talking(answering().showing_situations(), settings, HELD, HELD).await;

  talk.works(ROOM, "the bench job ended").await;
  talk.reaches("the bench job ended").await;
  talk.rests().await;
  talk.works(ROOM, "another job ended").await;
  talk.reaches("another job ended").await;
  talk.rests().await;

  assert!(talk.handed(NOTE_ASK).is_empty());
}

#[tokio::test]
async fn words_that_come_while_a_note_is_renewed_are_taken_once() {
  let session = answering().showing_situations().holding_sends(&[2]);
  let talk = talking(session, told(), HELD, HELD).await;

  talk.works(ROOM, "the bench job ended").await;
  until("the note's send", || !talk.handed(NOTE_ASK).is_empty()).await;
  talk.written(ROOM, 1, "are you still there").await;
  talk.reaches("are you still there").await;
  talk.session.let_go();
  talk.rests().await;

  assert_eq!(talk.handed("are you still there"), [MAIN]);
}

#[tokio::test]
async fn a_talk_session_opened_anew_is_told_the_room_s_brief_again() {
  let talk = talking(answering(), apart(), HELD, HELD).await;
  let receiver = talk.front.receiver();

  brief::set(talk.scratch.db(), ROOM, Some("keep the answers on the bench"), 1)
    .await
    .unwrap();

  // What a session of this name was told before it was cleared away.
  let (_, owed) = room_brief::line(&receiver, AGENT, false, ROOM, LIVE).await.unwrap().unwrap();

  room_brief::told(&receiver, owed, Some(LIVE)).await;
  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  talk.part(1, "a word said aloud").await;
  talk.reaches("keep the answers on the bench").await;
  talk.rests().await;
  talk.part(2, "and another").await;
  talk.reaches("and another").await;
  talk.rests().await;

  assert_eq!(talk.handed("keep the answers on the bench"), [LIVE]);
}

#[tokio::test]
async fn a_talk_in_a_linked_room_names_the_room_whose_settings_it_reads() {
  let talk = talking(answering(), apart(), HELD, HELD).await;
  let db = talk.scratch.db();
  let named = || {
    let starts = talk.session.settings_rooms.lock().unwrap();

    starts
      .iter()
      .rev()
      .find(|(scope, _)| *scope == Scope::LiveTalk { room: ROOM })
      .unwrap()
      .1
  };
  let say = async |id, words: &str| {
    talk.part(id, words).await;
    talk.reaches(words).await;
    talk.rests().await;
  };

  assert!(program_room::set(db, ROOM, WORK, None, 1).await.unwrap());
  talk.open().await;
  say(1, "while it is linked").await;
  assert_eq!(named(), Some(WORK));

  // The route that takes the link away has the talk's kept session started again.
  let unlink = Request::delete(format!("/rooms/{ROOM}/program-room?programRoom={WORK}"))
    .header("authorization", format!("Bearer {TOKEN}"))
    .body(Body::empty())
    .unwrap();
  let status = talk.front.routes.clone().oneshot(unlink).await.unwrap().status();

  assert_eq!(status, StatusCode::OK);
  say(2, "once it is unlinked").await;
  assert_eq!(named(), None);

  assert!(program_room::set(db, ROOM, WORK, None, 3).await.unwrap());
  archived::set(db, WORK, "90", true, 4).await.unwrap();
  talk.front.receiver().talk_lanes().forget_session(ROOM, AGENT);
  say(3, "while the other room is archived").await;
  assert_eq!(named(), None);
}

#[tokio::test]
async fn a_sound_soon_after_his_words_reaches_the_talk_with_the_exchange_off() {
  let settings = json!({ "liveAnswer": "separate", "liveExchange": false });
  let talk = talking(answering(), settings, HELD, HELD).await;

  talk.open().await;
  talk.part(1, "listen to this").await;
  talk.reaches("listen to this").await;
  talk.rests().await;
  talk.heard("Dog").await;
  talk.reaches("sound: Dog").await;

  assert_eq!(talk.handed("sound: Dog"), [LIVE]);
}

#[tokio::test]
async fn a_sound_nobody_was_woken_for_reaches_the_end_of_the_talk_and_no_backlog() {
  let talk = talking(answering(), apart(), SOON, HELD).await;

  talk.open().await;
  talk.part(1, "the first thing").await;
  talk.part(2, "the second thing").await;
  talk.reaches("the second thing").await;
  talk.rests().await;
  talk.a_while_passes().await;
  talk.heard("Knock").await;

  let receiver = talk.front.receiver();

  bmo_receiver::chat::restart::resume_backlog(&receiver, &talk.runner).await.unwrap();
  talk.rests().await;
  assert!(talk.handed("sound: Knock").is_empty(), "a held sound starts no round");

  talk.close().await;

  let row = talk.row().await;

  assert!(row.contains("Answered."), "{row}");
  assert!(row.contains("sounds: Knock (message "), "{row}");
}

#[tokio::test]
async fn a_sound_of_an_ended_talk_never_comes_with_words_typed_later() {
  let talk = talking(answering(), apart(), SOON, HELD).await;

  talk.open().await;
  talk.part(1, "water the plants").await;
  talk.reaches("water the plants").await;
  talk.rests().await;
  talk.a_while_passes().await;
  talk.heard("Knock").await;
  talk.close().await;
  talk.row().await;
  talk.rests().await;

  let typed = Inbound {
    sent_at: now_ms(),
    ..said_in(ROOM, 900, "the meeting moved")
  };
  let road = Room {
    identity: None,
    private_to: None,
    sealed: false,
  };

  rows::save_message(talk.scratch.db(), &typed, None, None).await.unwrap();
  talk.runner.hand(AGENT, &[], &typed, road, false, false).await;
  talk.reaches("the meeting moved").await;
  talk.rests().await;

  assert!(talk.handed("sound: Knock").is_empty(), "{:?}", talk.handed("sound: Knock"));
}

fn talk_starts(talk: &Talking) -> usize {
  let starts = talk.session.starts.lock().unwrap();

  starts.iter().filter(|scope| matches!(scope, Scope::LiveTalk { .. })).count()
}

#[tokio::test]
async fn a_talk_s_session_is_started_once_and_again_only_where_a_send_is_refused() {
  let talk = talking(answering(), apart(), HELD, HELD).await;

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;

  for (id, words) in [(1, "a first word"), (2, "a second word")] {
    talk.part(id, words).await;
    talk.reaches(words).await;
    talk.rests().await;
  }

  assert_eq!(talk_starts(&talk), 1);

  *talk.session.unready.lock().unwrap() = Some("a third word".to_owned());
  talk.part(3, "a third word").await;
  talk.reaches("a third word").await;
  talk.rests().await;

  assert_eq!(talk_starts(&talk), 2);
  assert_eq!(talk.handed("a third word"), [LIVE]);
}

#[tokio::test]
async fn a_word_waits_on_no_job_list_once_the_talk_has_read_it() {
  let talk = talking(answering(), apart(), HELD, HELD).await;

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  *talk.front.standing.agency.jobs_unanswered.lock().unwrap() = true;
  talk.part(1, "a word said aloud").await;
  talk.reaches("a word said aloud").await;
  talk.rests().await;

  assert!(talk.handed("could not be read").is_empty());
}

#[tokio::test]
async fn a_part_filed_after_a_line_of_a_later_time_still_reaches_the_talk() {
  let talk = talking(answering(), apart(), HELD, HELD).await;

  talk.open().await;
  talk.reaches(OPENS).await;
  talk
    .scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_name", "sent_at", "text")
         VALUES ($1, 1, 'Someone', $2, 'a line written meanwhile')"#,
      vec![ROOM.into(), now_ms().into()],
    )
    .await;
  talk.written(ROOM, 1, "a line written meanwhile").await;
  talk.reaches("a line written meanwhile").await;
  talk.rests().await;
  talk.part_held(1, "words begun before that line", 60_000).await;
  talk.reaches("words begun before that line").await;
  talk.rests().await;

  assert_eq!(talk.handed("words begun before that line"), [LIVE]);
}

#[tokio::test]
async fn a_full_talk_session_is_started_again_before_its_next_send() {
  let talk = talking(answering().full(false), apart(), HELD, HELD).await;

  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  talk.part(1, "a word said aloud").await;
  talk.reaches("a word said aloud").await;
  talk.rests().await;

  assert_eq!(talk_starts(&talk), 2);
}

impl Talking {
  // A part as the hearing told it, posted `lag` milliseconds after, and the message it was kept as.
  async fn says(&self, heard: Value, lag: u64) -> i64 {
    self.answered_to(heard, lag, None).await["messageId"].as_i64().expect("a kept part")
  }

  // The same, `cut` being the line it was said over.
  async fn answered_to(&self, heard: Value, lag: u64, cut: Option<Value>) -> Value {
    let cut: Vec<(&str, String)> = cut.map(|cut| ("cut", cut.to_string())).into_iter().collect();

    self.posted(heard, lag, &cut).await
  }

  // The same with further fields of the form.
  async fn posted(&self, heard: Value, lag: u64, further: &[(&str, String)]) -> Value {
    let part = |name: &str, value: &str| {
      format!("--line\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
    };
    let body = format!(
      "{}{}{}{}--line\r\ncontent-disposition: form-data; name=\"file\"; filename=\"part.wav\"\r\n\
       content-type: audio/wav\r\n\r\nRIFF-sound\r\n--line--\r\n",
      part("talk", &format!("{ROOM}-0")),
      part("lag", &lag.to_string()),
      part("part", &heard.to_string()),
      further.iter().map(|(name, value)| part(name, value)).collect::<String>(),
    );
    let request = Request::post(format!("/rooms/{ROOM}/live-parts"))
      .header("authorization", format!("Bearer {TOKEN}"))
      .header("content-type", "multipart/form-data; boundary=line")
      .body(Body::from(body))
      .unwrap();
    let answer = self.front.routes.clone().oneshot(request).await.unwrap();

    assert_eq!(answer.status(), StatusCode::OK);

    let bytes = axum::body::to_bytes(answer.into_body(), usize::MAX).await.unwrap();

    serde_json::from_slice::<Value>(&bytes).unwrap()
  }

  // Each telling of a line held or held no more, in order.
  fn held_told(&self) -> Vec<(i64, bool)> {
    let told = self.front.standing.heard.events("speech-held").into_iter();

    told
      .map(|event| (event["messageId"].as_i64().unwrap(), event["held"].as_bool().unwrap()))
      .collect()
  }

  // What the talk was told of lines not in the room yet.
  fn drafts_told(&self) -> Vec<(i64, bool)> {
    let told = self.front.standing.heard.events("speech-held").into_iter();

    told
      .filter(|event| event["messageId"].is_null())
      .map(|event| (event["briefingId"].as_i64().unwrap(), event["held"].as_bool().unwrap()))
      .collect()
  }

  // The session's word on its held lines, as `held_line` asks it, from the round of `room`.
  async fn decides(&self, session: &str, room: i64, act: &str) -> (StatusCode, Value) {
    let asker =
      json!({ "room": room, "agentName": AGENT, "session": session, "by": format!("chat:{room}") });

    put(&self.front, &format!("/rooms/{ROOM}/held-lines"), json!({ "asker": asker, "act": act })).await
  }

  async fn choose(&self, road: &str) {
    providers::choose(self.scratch.db(), ROOM, &[road.to_owned()]).await.unwrap();
  }

  // The line with these words comes to stand in the room.
  async fn stands(&self, words: &str) {
    let stood = tokio::time::timeout(Duration::from_secs(20), async {
      while self.aloud(words).await.is_none() {
        tokio::time::sleep(Duration::from_millis(5)).await;
      }
    });

    stood.await.expect("the line never stood in the room");
  }

  async fn kind_of(&self, line: i64) -> String {
    let kinds = self
      .scratch
      .texts(&format!(
        r#"SELECT "kind" FROM "messages" WHERE "chat_id" = {ROOM} AND "message_id" = {line}"#
      ))
      .await;

    kinds.concat()
  }

  // The traces of lines the talk's review is told were taken back.
  async fn taken_back(&self) -> Vec<String> {
    let kept = traces(&self.scratch).await.into_iter();

    kept.filter(|trace| trace.starts_with("taken-back|")).collect()
  }

  async fn decided(&self, act: &str) -> String {
    let (status, answer) = self.decides(LIVE, ROOM, act).await;

    assert_eq!(status, StatusCode::OK, "{answer}");

    answer["lines"][0].as_str().unwrap_or_default().to_owned()
  }

  // A part said, answered with the lines then held.
  async fn says_held(&self, heard: Value) -> Value {
    self.posted(heard, 0, &[]).await["held"].clone()
  }

  // A part its speaker did not sound finished with.
  async fn unfinished(&self, text: &str) -> i64 {
    let id = numbered();
    let heard = json!({ "type": "part", "id": id, "text": text, "from": 0, "to": 33_600, "more": true, "timings": {}, "speaker": null });

    self.says(heard, 0).await
  }

  // The quiet after a part, as the web tells it; whether it woke the talk's session.
  async fn quiet(&self, message: i64) -> bool {
    let body = json!({ "talk": format!("{ROOM}-0"), "messageId": message });
    let (status, answer) = post(&self.front, &format!("/rooms/{ROOM}/live-rests"), body).await;

    assert_eq!(status, StatusCode::OK, "{answer}");

    answer["woke"].as_bool().unwrap()
  }

  // A line the agent said in the room at `sent_at`, in a round of its own.
  async fn said_at(&self, message: i64, sent_at: i64) {
    self
      .scratch
      .run(
        r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "agent_name", "round")
           VALUES ($1, $2, -91, 'Agent A', $3, 'Yes.', $4, 'round-1')"#,
        vec![ROOM.into(), message.into(), sent_at.into(), AGENT.into()],
      )
      .await;
  }

  async fn sounded(&self, message: i64, ago: i64, play: i64) -> Value {
    let body = json!({ "talk": format!("{ROOM}-0"), "agoMs": ago, "playMs": play });
    let path = format!("/rooms/{ROOM}/live-lines/{message}/sounded");
    let (status, answer) = put(&self.front, &path, body).await;

    assert_eq!(status, StatusCode::OK, "{answer}");

    answer
  }
}

#[tokio::test]
async fn the_quiet_after_an_unfinished_part_tells_the_talk_once_read_at_once() {
  let talk = talking(answering().holding_the_first(), apart(), HELD, HELD).await;

  talk.open().await;
  until("the opening send", || talk.session.working()).await;

  let first = talk.unfinished("the thing is").await;
  let second = talk.unfinished("no, mine").await;

  talk.reaches("no, mine").await;

  // Another speaker went on from the first, so only the later one is the last word.
  assert!(!talk.quiet(first).await);
  assert!(talk.quiet(second).await);
  assert!(!talk.quiet(second).await);

  let told = format!("since message {second}");

  talk.reaches(&told).await;
  assert_eq!(talk.handed(&told), [LIVE]);
  assert!(talk.handed(&format!("since message {first}")).is_empty());
  assert_eq!(talk.front.standing.agency.pushed_now.lock().unwrap().last(), Some(&true));

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn an_unfinished_part_the_agent_has_answered_wakes_nothing_more() {
  let talk = talking(answering(), apart(), HELD, HELD).await;

  talk.open().await;

  let part = talk.unfinished("so what about").await;

  talk.reaches("so what about").await;
  talk.said_at(900, now_ms()).await;

  assert!(!talk.quiet(part).await);
  talk.rests().await;
}

#[tokio::test]
async fn a_line_heard_sounding_is_timed_then_and_keeps_where_its_time_went() {
  let talk = talking(answering(), apart(), HELD, HELD).await;

  talk.open().await;

  // Its speaker stopped 21 s ago; the engine told it 1 s later, of which 100 ms turning it into words.
  let heard = json!({
    "type": "part", "id": 1, "text": "what is it", "from": 0, "to": 33_600, "more": false, "speaker": null,
    "timings": { "settledMs": 100 }, "beganMs": 3_000, "quietMs": 1_000,
  });
  let part = talk.says(heard, 20_000).await;

  talk.reaches("what is it").await;
  talk.rests().await;

  let ended = bmo_receiver::chat::live::asked_at(
    talk.scratch.db(),
    &[rows::message(talk.scratch.db(), ROOM, part, "record").await.unwrap().unwrap()],
  )
  .await
  .unwrap();
  *talk.session.logged.lock().unwrap() = vec![
    timed(
      json!({ "messages": [part], "receivedAt": ended + 1_200, "enteredAt": ended + 1_300, "hooks": [] }),
    ),
    timed(json!({ "messages": [part], "hooks": [
      { "hook": "submit", "at": ended + 1_310, "ms": 400, "recallMs": 300 },
      { "hook": "behind", "at": ended + 1_320, "ms": 900, "recallMs": 900 },
      { "hook": "before", "tool": "bmo/speak", "at": ended + 3_000, "ms": 5 },
    ] })),
  ];
  talk.stored_in(part, 200).await;
  talk.said_at(900, ended + 3_500).await;

  // Written after the line, and said before it sounded.
  let meanwhile = json!({
    "type": "part", "id": 2, "text": "and then", "from": 0, "to": 33_600, "more": false, "timings": {},
    "speaker": null, "beganMs": 1_000, "quietMs": 500,
  });
  let meanwhile = talk.says(meanwhile, 10_000).await;
  let answer = talk.sounded(900, 1_000, 200).await;
  let (stages, sounded) = (&answer["stages"], answer["sentAt"].as_i64().unwrap());

  for (stage, expected) in [
    ("quietMs", 900),
    ("hearingMs", 100),
    ("keptMs", 200),
    ("enteredMs", 100),
    ("recallMs", 300),
    ("toolsMs", 0),
    ("thinkingMs", 1_400),
    ("speakMs", 500),
    ("playMs", 200),
    ("restMs", 0),
  ] {
    assert_eq!(stages[stage], expected, "{stage}: {stages}");
  }

  adds_up(stages, sounded - ended);

  // Moved past the words said meanwhile, the line read still leaves them unread.
  let db = talk.scratch.db();

  // Its round writes the line read as it ends, which would write over the position set here.
  tokio::time::timeout(Duration::from_secs(20), async {
    while !rows::is_read(db, ROOM, meanwhile).await.unwrap() {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  })
  .await
  .expect("the line said meanwhile read");
  talk.rests().await;
  rows::set_last_read(db, ROOM, 900).await.unwrap();
  assert!(!rows::is_read(db, ROOM, meanwhile).await.unwrap());

  // Told again it stays; a second line answering the same part keeps no stages.
  assert_eq!(talk.sounded(900, 0, 0).await, answer);
  talk.said_at(901, now_ms()).await;
  assert_eq!(talk.sounded(901, 0, 0).await["stages"], Value::Null);
}

// One `time` line of the talk's run.
fn timed(value: Value) -> serde_json::Map<String, Value> {
  json!({ "kind": "time", "name": "", "text": value.to_string() })
    .as_object()
    .unwrap()
    .clone()
}

fn adds_up(stages: &Value, total: i64) {
  let held: i64 = stages
    .as_object()
    .unwrap()
    .iter()
    .filter(|(stage, _)| *stage != "totalMs")
    .map(|(_, ms)| ms.as_i64().unwrap())
    .sum();

  assert_eq!((&stages["totalMs"], held), (&json!(total), total), "{stages}");
}

impl Talking {
  // The part's storing time set, so its stages do not turn on how long this machine took to store it.
  async fn stored_in(&self, part: i64, kept_ms: i64) {
    let db = self.scratch.db();
    let Some(live::Line::Part(kept)) = live::line_of(db, ROOM, part).await.unwrap() else {
      panic!("message {part} is no part");
    };

    assert!(kept.kept_ms.is_some(), "a part keeps how long storing it took");

    let kept = live::Part {
      kept_ms: Some(kept_ms),
      ..kept
    };

    live::keep_part(db, ROOM, part, &kept).await.unwrap();
  }

  // A part its speaker stopped saying a while ago, with when that was.
  async fn stopped_a_while_ago(&self) -> (i64, i64) {
    let heard = json!({
      "type": "part", "id": 1, "text": "what is it", "from": 0, "to": 33_600, "more": false, "speaker": null,
      "timings": { "settledMs": 100 }, "beganMs": 3_000, "quietMs": 1_000,
    });
    let part = self.says(heard, 20_000).await;

    self.reaches("what is it").await;

    let kept = rows::message(self.scratch.db(), ROOM, part, "record").await.unwrap().unwrap();

    (part, bmo_receiver::chat::live::asked_at(self.scratch.db(), &[kept]).await.unwrap())
  }
}

#[tokio::test]
async fn an_answer_after_a_sound_and_lookups_counts_the_lookups_once_and_from_its_own_words() {
  let talk = talking(answering(), apart(), HELD, HELD).await;

  talk.open().await;

  let (part, ended) = talk.stopped_a_while_ago().await;

  talk.rests().await;

  let hook =
    |hook: &str, tool: &str, at: i64| json!({ "hook": hook, "tool": tool, "at": ended + at, "ms": 1 });
  let mut refused = hook("before", "Read", 2_700);

  refused["refused"] = json!(true);
  *talk.session.logged.lock().unwrap() = vec![
    timed(
      json!({ "messages": [part], "receivedAt": ended + 1_200, "enteredAt": ended + 1_300, "hooks": [] }),
    ),
    // A sound's words, in after the part's.
    timed(
      json!({ "messages": [part + 1000], "receivedAt": ended + 1_350, "enteredAt": ended + 1_400, "hooks": [
        // An earlier line's `speak`, which had returned.
        hook("before", "bmo/speak", 1_410), hook("call", "bmo/speak", 1_500),
        hook("before", "Bash", 1_600), hook("before", "Read", 2_000),
        hook("call", "Bash", 2_400), hook("call", "Read", 2_600),
        refused, hook("before", "bmo/speak", 3_000),
        // A call of an earlier answer that never told its end.
        hook("before", "Bash", -9_000),
      ] }),
    ),
  ];
  talk.stored_in(part, 200).await;
  talk.said_at(900, ended + 3_500).await;

  let answer = talk.sounded(900, 0, 0).await;
  let stages = &answer["stages"];

  for (stage, expected) in [
    ("keptMs", 200),
    ("enteredMs", 100),
    ("toolsMs", 1_000),
    ("thinkingMs", 700),
    ("speakMs", 500),
  ] {
    assert_eq!(stages[stage], expected, "{stage}: {stages}");
  }

  adds_up(stages, answer["sentAt"].as_i64().unwrap() - ended);
}

#[tokio::test]
async fn an_answer_with_no_time_lines_is_timed_from_the_call_received_and_still_adds_up() {
  let talk = talking_on_record().await;

  talk.open().await;
  until("the opening send", || talk.session.working()).await;

  let (_, ended) = talk.stopped_a_while_ago().await;

  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the spoken line");
  let answer = talk.sounded(line, 0, 0).await;
  let stages = &answer["stages"];

  assert!(stages["speakMs"].is_i64() && stages.get("enteredMs").is_none(), "{stages}");
  adds_up(stages, answer["sentAt"].as_i64().unwrap() - ended);

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_part_said_to_its_end_asks_for_a_short_answer_last_in_a_round_and_in_a_working_send() {
  let asked = &CHAT_ROUND.live_lane.answer_first;
  let idle = talking(answering(), apart(), HELD, HELD).await;

  idle.open().await;
  idle.reaches(OPENS).await;
  idle.rests().await;
  idle.part(1, "a new round").await;
  idle.reaches("a new round").await;
  idle.rests().await;

  let carried = idle.session.carried();
  let (_, prompt) = carried.iter().find(|(_, prompt)| prompt.contains("a new round")).unwrap();

  assert!(prompt.ends_with(asked.as_str()), "{prompt}");

  let busy = talking(answering().holding_the_first(), apart(), HELD, HELD).await;

  busy.open().await;
  until("the opening send", || busy.session.working()).await;
  busy.unfinished("the thing is").await;
  busy.reaches("the thing is").await;
  busy.heard("Dog").await;
  busy.reaches("Dog").await;
  busy.part(2, "while working").await;
  busy.reaches("while working").await;

  let pushes = busy.front.standing.agency.pushes.lock().unwrap().clone();
  let pushed_now = busy.front.standing.agency.pushed_now.lock().unwrap().clone();
  let pushed = |words: &str| {
    let at = pushes.iter().position(|(_, text)| text.contains(words)).unwrap();

    (pushes[at].1.ends_with(asked.as_str()), pushed_now[at])
  };

  // What is asked first, and whether the send is to read it at once.
  assert_eq!(pushed("the thing is"), (false, true));
  assert_eq!(pushed("Dog"), (false, false));
  assert_eq!(pushed("while working"), (true, true));

  busy.session.let_go();
  busy.rests().await;
}

#[tokio::test]
async fn words_said_while_the_session_starts_are_handed_as_words_and_not_told_as_the_room_s_lines() {
  let talk = talking(answering().holding_the_first(), apart(), HELD, HELD).await;
  let gate = Arc::new(Notify::new());
  let agency = &talk.front.standing.agency;

  *agency.held_forgets.lock().unwrap() = Some(gate.clone());
  talk.open().await;
  until("the talk's session being opened", || {
    agency.loads_forgotten.lock().unwrap().iter().any(|session| session == LIVE)
  })
  .await;
  talk.part(1, "so soon").await;
  gate.notify_one();
  talk.reaches("so soon").await;

  let carried = talk.session.carried();
  let (_, opening) = &carried[0];

  assert!(opening.contains(OPENS) && !opening.contains("so soon"), "{opening}");

  let pushes = talk.front.standing.agency.pushes.lock().unwrap().clone();

  assert!(pushes[0].1.ends_with(CHAT_ROUND.live_lane.answer_first.as_str()), "{pushes:?}");

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn words_still_on_their_way_as_the_talk_s_session_opens_are_left_out_of_its_opening() {
  let talk = talking(answering().holding_the_first(), apart(), HELD, HELD).await;
  let gate = Arc::new(Notify::new());
  let agency = &talk.front.standing.agency;

  *agency.held_forgets.lock().unwrap() = Some(gate.clone());
  talk.open().await;
  until("the talk's session being opened", || {
    agency.loads_forgotten.lock().unwrap().iter().any(|session| session == LIVE)
  })
  .await;

  let lane = talk.runner.of(LIVE);
  let on_their_way = lane.hold_deliveries().await;

  talk.part(1, "so soon").await;
  until("the words out of their queue", || lane.gathering(ROOM).is_empty()).await;
  gate.notify_one();
  until("the opening send", || !talk.session.carried().is_empty()).await;

  let (_, opening) = &talk.session.carried()[0];

  assert!(opening.contains(OPENS) && !opening.contains("so soon"), "{opening}");

  drop(on_their_way);
  talk.reaches("so soon").await;
  talk.session.let_go();
  talk.rests().await;

  assert_eq!(talk.handed("so soon"), [LIVE]);
}

#[tokio::test]
async fn a_talk_s_next_words_do_not_wait_on_the_account_of_what_a_round_read_and_the_ends_stay_in_order() {
  let talk = talking(answering(), apart(), HELD, HELD).await;

  talk.open().await;
  talk.part(1, "the first thing").await;
  talk.reaches("the first thing").await;
  talk.rests().await;

  let before = talk.ended().await.len();
  let gate = Arc::new(Notify::new());

  *talk.front.standing.gate.held_index.lock().unwrap() = Some(gate.clone());
  talk.part(2, "the second thing").await;
  talk.reaches("the second thing").await;
  talk.rests().await;
  talk.part(3, "the third thing").await;
  talk.reaches("the third thing").await;
  talk.rests().await;

  assert_eq!(talk.logged("end").await.len(), before, "both ends wait on the held account");

  *talk.front.standing.gate.held_index.lock().unwrap() = None;
  gate.notify_one();

  assert_eq!(talk.ended().await, talk.logged("round").await);
}

#[tokio::test]
async fn an_answer_in_the_talk_s_opening_round_is_voiced_once() {
  let talk = talking_on_record().await;

  talk.open().await;
  until("the opening send", || talk.session.working()).await;
  talk.part(1, "a word said aloud").await;
  talk.reaches("a word said aloud").await;
  talk.sends(LIVE, "speak", "the bench is free").await;
  talk.session.let_go();
  talk.rests().await;

  let voiced: Vec<String> = talk.front.standing.voice.briefed().into_iter().map(|one| one.kind).collect();

  assert_eq!(voiced, ["speech"]);
}

// A line handed to the floor as its send does, and a part of the talk said to its end.
fn line(floor: &Floor, message: i64) {
  floor.said(Spoke {
    briefing: message,
    message: Some(message),
    words: "a line",
    called: None,
    parts: floor.parts(),
    unread: &[],
  });
}

fn came(message: i64) -> Came<'static> {
  Came {
    message,
    words: "some words",
    more: false,
    holds: true,
    cut: None,
    at: 0,
  }
}

fn numbers(floor: &Floor) -> Vec<i64> {
  floor.held().iter().filter_map(|line| line.message).collect()
}

#[test]
fn words_hold_only_what_has_not_sounded_and_hold_it_however_often_they_come() {
  let floor = Floor::new(true);

  line(&floor, 1);
  floor.sounded(1);
  line(&floor, 2);
  floor.came(Came {
    cut: Some(2),
    ..came(10)
  });
  assert!(floor.held().is_empty(), "a line sounded and one spoken over were heard");

  line(&floor, 3);

  for part in 11..15 {
    floor.came(came(part));
    assert_eq!(numbers(&floor), [3]);
  }

  line(&floor, 4);
  floor.came(Came {
    holds: false,
    ..came(15)
  });
  assert_eq!(numbers(&floor), [3], "bare agreement holds nothing");

  // A listener that tells no sounding leaves every line standing.
  let untold = Floor::new(false);

  line(&untold, 5);
  untold.came(came(16));
  assert!(untold.held().is_empty());
}

#[test]
fn a_held_line_is_released_once_the_latest_words_are_read_and_all_said() {
  let floor = Floor::new(true);

  line(&floor, 1);
  floor.came(came(10));
  floor.came(Came {
    more: true,
    ..came(11)
  });
  floor.read(&[10]);
  assert!(floor.release(0, None).lines.is_empty(), "the latest words are unread");

  floor.read(&[11]);
  assert!(floor.release(0, None).lines.is_empty(), "more is to come");

  assert!(!floor.rested(10), "another part is the last");
  assert!(floor.rested(11));
  assert_eq!(floor.release(0, None).lines.len(), 1);
  assert!(floor.held().is_empty());
}

#[test]
fn a_held_line_adds_no_time_to_the_talk_until_it_is_let_go() {
  let sounding = Duration::from_nanos(1);

  for dropped in [true, false] {
    let floor = Floor::new(true);

    line(&floor, 1);
    floor.came(came(10));
    floor.read(&[10]);

    if dropped {
      let held = floor.held();

      floor.give_up(&held);
    } else {
      assert_eq!(floor.release(0, None).lines.len(), 1);
    }

    std::thread::sleep(Duration::from_millis(2));
    assert_eq!(floor.quiet_for(sounding), dropped, "dropped: {dropped}");
  }
}

fn speaking() -> Value {
  json!({ "liveAnswer": "separate", "voice": "tester" })
}

impl Talking {
  // The standing line said aloud with these words, kept as a voice note of them.
  async fn aloud(&self, words: &str) -> Option<i64> {
    let asked = Statement::from_sql_and_values(
      DbBackend::Postgres,
      r#"SELECT "message_id" FROM "messages"
         WHERE "chat_id" = $1 AND "text" LIKE '%' || $2 AND "deleted_at" IS NULL"#,
      [ROOM.into(), words.into()],
    );
    let row = self.scratch.db().query_one(asked).await.unwrap();

    row.map(|row| row.try_get("", "message_id").unwrap())
  }
}

// A talk whose session is held at its opening, in an agent's own voice that is made at once.
async fn talking_aloud() -> Talking {
  let talk = talking(answering().holding_the_first(), speaking(), HELD, HELD).await;

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();

  talk
}

// The same talk in a room the record answers, where a line is kept ahead of its sound.
async fn talking_on_record() -> Talking {
  let talk = talking_aloud().await;

  providers::choose(talk.scratch.db(), ROOM, &["record".to_owned(), "road-a".to_owned()])
    .await
    .unwrap();

  talk
}

const SAID_FIRST: &str = "The bench is free for the whole afternoon today.";
const ASKED: &str = "Shall I book it for you?";

impl Talking {
  // The talk's session says both sentences aloud, a serious problem marked at the opening and a question before
  // the second.
  async fn speaks_marked(&self) {
    let input = json!({
      "text": format!("{SAID_FIRST} {ASKED}"),
      "alerts": [{ "sound": "trouble" }, { "sound": "question", "before": "Shall I" }],
    });

    self.sends_with(LIVE, "speak", input).await;
  }

  // The sounds each speech was asked with, by name and place.
  fn sounds_asked(&self) -> Vec<Vec<(String, usize)>> {
    let speeches = self.front.standing.voice.briefed().into_iter().filter(|one| one.kind == "speech");

    speeches
      .map(|one| one.alerts.into_iter().map(|alert| (alert.sound, alert.at)).collect())
      .collect()
  }

  // The line kept of those two sentences, its speech asked with the question's sound alone.
  async fn marked_line(&self) -> i64 {
    self.speaks_marked().await;
    assert_eq!(self.sounds_asked(), [question_alone()]);

    self.aloud(&format!("{SAID_FIRST} {ASKED}")).await.expect("the spoken line")
  }
}

fn question_alone() -> Vec<(String, usize)> {
  vec![("question".to_owned(), SAID_FIRST.len() + 1)]
}

// A talk on the record whose listener tells what has sounded, its session held at its opening.
async fn talking_and_telling() -> Talking {
  let talk = talking_on_record().await;

  talk.open_telling().await;
  talk
}

// The hearing numbers no two parts alike; these stand apart from the numbers the tests give.
fn numbered() -> u64 {
  static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1_000);

  NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn no_wait() -> Value {
  json!({ "type": "part", "id": numbered(), "text": "no wait", "from": 0, "to": 33_600, "more": false, "timings": {}, "speaker": null })
}

#[tokio::test]
async fn a_talk_s_session_is_heard_with_no_opening_sound_in_the_talk_or_while_a_reconnect_is_awaited() {
  for talk in [talking_on_record().await, talking_aloud().await] {
    talk.open().await;
    until("the opening send", || talk.session.working()).await;
    talk.speaks_marked().await;
    talk.close().await;
    talk.speaks_marked().await;

    assert_eq!(talk.sounds_asked(), [question_alone(), question_alone()]);

    talk.session.let_go();
    talk.rests().await;
  }
}

#[tokio::test]
async fn once_no_reconnect_came_an_answer_goes_out_written_though_the_talk_is_still_winding_down() {
  let talk = talking(answering().holding_the_first(), speaking(), SOON, HELD).await;
  let receiver = talk.front.receiver();

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();
  talk.open().await;
  until("the opening send", || talk.session.working()).await;
  talk.close().await;
  until("the reconnect given up", || receiver.talk_lanes().beside(ROOM, AGENT).is_none()).await;
  talk.speaks_marked().await;

  assert!(receiver.talk_lanes().stands(ROOM), "the talk's end waits for its round");
  assert_eq!(talk.lines_saying(&format!("{SAID_FIRST} {ASKED}")).await, 1);
  assert!(talk.sounds_asked().is_empty());

  talk.session.let_go();
  talk.rests().await;
}

impl Talking {
  // What a send asked by no chat's round is answered.
  async fn asks_outside_a_round(&self, session: &str, tool: &str, text: &str) -> Value {
    let asker = json!({ "room": ROOM, "agentName": AGENT, "session": session });
    let body = json!({ "asker": asker, "tool": tool, "input": { "text": text } });
    let (status, answer) = post(&self.front, "/sends", body).await;

    assert_eq!(status, StatusCode::OK, "{answer}");

    answer
  }
}

#[tokio::test]
async fn a_talk_s_session_is_heard_in_its_own_room_between_its_rounds() {
  let talk = talking(answering(), speaking(), HELD, HELD).await;

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();
  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  let queued = talk.ever_queued().await;

  let named = talk.sends(LIVE, "speak", "the kettle is on").await;
  let unnamed = talk.asks_outside_a_round(LIVE, "speak", "the tea is poured").await;

  for answer in [&named, &unnamed] {
    assert_eq!((&answer["refusal"], &answer["handed"]), (&Value::Null, &Value::Null), "{answer}");
  }

  let speeches = talk.front.standing.voice.briefed().into_iter().filter(|one| one.kind == "speech");

  assert_eq!(speeches.count(), 2);
  assert!(talk.aloud("the kettle is on").await.is_some());
  assert!(talk.aloud("the tea is poured").await.is_some());
  assert_eq!(talk.ever_queued().await, queued);

  // Another room's talk session speaking here is handed over as any send from outside a round.
  let other = format!("{AGENT}@live-{WORK}");
  let elsewhere = talk.asks_outside_a_round(&other, "speak", "lunch is ready").await;

  assert!(elsewhere["handed"].is_i64(), "{elsewhere}");
  talk.rests().await;
}

#[tokio::test]
async fn a_talk_s_session_writes_its_words_in_its_own_room_once_the_talk_is_over() {
  let talk = talking(answering(), speaking(), SOON, HELD).await;
  let receiver = talk.front.receiver();

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();
  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;
  talk.close().await;
  until("the talk gone", || !receiver.talk_lanes().stands(ROOM)).await;
  talk.rests().await;
  let queued = talk.ever_queued().await;

  for (tool, words) in [("speak", "the bus has left"), ("say", "the train is late")] {
    let answer = talk.asks_outside_a_round(LIVE, tool, words).await;

    assert_eq!((&answer["refusal"], &answer["handed"]), (&Value::Null, &Value::Null), "{answer}");
    assert_eq!(talk.lines_saying(words).await, 1, "{answer}");
  }

  let refused = SendRefusal::NoRound {
    agent: AGENT.to_owned(),
    room: ROOM,
  };
  let asker = json!({ "room": ROOM, "agentName": AGENT, "session": LIVE });
  let body = json!({ "asker": asker, "tool": "voice", "input": { "path": "note.ogg" } });
  let (_, answer) = post(&talk.front, "/sends", body).await;

  assert_eq!((&answer["stopped"], &answer["refusal"]), (&json!("no-round"), &Value::Null), "{answer}");
  assert_eq!(answer["lines"], json!([refused.to_string()]), "{answer}");

  let speeches = talk.front.standing.voice.briefed().into_iter().filter(|one| one.kind == "speech");

  assert_eq!(speeches.count(), 0);
  assert_eq!(talk.ever_queued().await, queued);
}

#[tokio::test]
async fn a_line_with_a_sound_in_it_is_held_by_newer_words() {
  let talk = talking_and_telling().await;
  let line = talk.marked_line().await;

  assert_eq!(talk.answered_to(no_wait(), 0, None).await["held"], json!([{ "messageId": line }]));
  assert!(!rows::is_deleted(talk.scratch.db(), ROOM, line).await.unwrap());

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_line_with_a_sound_in_it_is_timed_as_it_sounds_and_then_stays() {
  let talk = talking_and_telling().await;
  let line = talk.marked_line().await;
  let sent_at = talk.sounded(line, 0, 200).await["sentAt"].as_i64().unwrap();

  assert_eq!(talk.answered_to(no_wait(), 0, None).await["held"], json!([]));

  let kept = rows::message(talk.scratch.db(), ROOM, line, "record").await.unwrap().unwrap();

  assert_eq!(kept.sent_at, sent_at);
  assert!(!rows::is_deleted(talk.scratch.db(), ROOM, line).await.unwrap());

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn words_said_over_a_line_with_a_sound_in_it_name_that_line_and_leave_it() {
  let talk = talking_and_telling().await;
  let line = talk.marked_line().await;
  let cut = json!({ "messageId": line, "seconds": 1.5 });
  let answer = talk.answered_to(no_wait(), 0, Some(cut)).await;
  let part = answer["messageId"].as_i64().expect("a kept part");

  assert_eq!(answer["held"], json!([]));

  let Some(live::Line::Part(kept)) = live::line_of(talk.scratch.db(), ROOM, part).await.unwrap() else {
    panic!("no part was kept");
  };
  let expected = live::Cut {
    message_id: line,
    seconds: 1.5,
    // The line's speech is over by then, so it was heard to its end.
    at: Some(said_of(&talk, line).await.encode_utf16().count() as u64),
  };

  assert_eq!(kept.cut, Some(expected));

  talk.session.let_go();
  talk.rests().await;
}

// The words said of a kept line, without its voice mark.
async fn said_of(talk: &Talking, line: i64) -> String {
  let kept = rows::message(talk.scratch.db(), ROOM, line, "record").await.unwrap().unwrap();

  said_words(&kept.text).to_owned()
}

#[tokio::test]
async fn a_finished_line_cut_halfway_is_marked_at_a_word_in_its_middle_and_one_of_unknown_length_is_not() {
  // A speech still being made, and one whose sound the engine never hands over, have no length.
  for (state, held, known) in [("done", false, true), ("waiting", false, false), ("done", true, false)] {
    let talk = talking_and_telling().await;

    *talk.front.standing.voice.state.lock().unwrap() = state.to_owned();
    // Four seconds of speech.
    talk.front.standing.voice.samples.store(96_000, std::sync::atomic::Ordering::Relaxed);

    let line = talk.marked_line().await;
    let (_unsent, chunks) = tokio::sync::mpsc::unbounded_channel();

    if held {
      *talk.front.standing.voice.coming.lock().unwrap() = Some(chunks);
    }

    let cut = json!({ "messageId": line, "seconds": 2.0, "at": 1 });
    let answer = talk.answered_to(no_wait(), 0, Some(cut)).await;
    let part = answer["messageId"].as_i64().expect("a kept part");
    let Some(live::Line::Part(kept)) = live::line_of(talk.scratch.db(), ROOM, part).await.unwrap() else {
      panic!("no part was kept");
    };
    let kept = kept.cut.expect("the cut kept");
    let words = said_of(&talk, line).await;
    let length = words.encode_utf16().count() as u64;

    assert_eq!((kept.message_id, kept.seconds), (line, 2.0));
    assert_eq!(kept.at.is_some(), known, "{state}");

    if let Some(at) = kept.at {
      assert!(at > length / 4 && at < length * 3 / 4, "{at} of {words}");
      assert!(words[..usize::try_from(at).unwrap()].ends_with(' '), "{at} of {words}");
    }

    let kept = rows::message(talk.scratch.db(), ROOM, part, "record").await.unwrap().unwrap();
    let receiver = talk.front.receiver();
    let told = Reading {
      receiver: &receiver,
    }
    .lines(&[kept])
    .await
    .unwrap()
    .concat();

    assert_eq!(told.contains("heard up to about"), known, "{told}");
    assert!(!told.contains(&ROADS.marks.voice), "{told}");

    talk.session.let_go();
    talk.rests().await;
  }
}

#[tokio::test]
async fn an_answer_newer_words_reach_before_it_sounds_is_held_until_the_talk_says_nothing_of_them() {
  let talk = talking_and_telling().await;

  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the spoken line");

  // A bare sound holds nothing.
  talk.heard("Dog").await;
  assert!(talk.held_told().is_empty());

  assert_eq!(talk.answered_to(no_wait(), 0, None).await["held"], json!([{ "messageId": line }]));
  assert_eq!(talk.held_told(), [(line, true)]);

  let item = format!("message {line}: the bench is free");

  talk.reaches(&item).await;
  assert_eq!(talk.handed(&item), [LIVE]);
  assert!(!rows::is_deleted(talk.scratch.db(), ROOM, line).await.unwrap());
  assert!(talk.chat.sent().is_empty(), "no other provider is told a line that may be given up");

  talk.session.let_go();
  talk.rests().await;
  until("the line let go", || talk.held_told() == [(line, true), (line, false)]).await;
  talk.sounded(line, 0, 0).await;
  talk.carried_on().await;
  assert!(!rows::is_deleted(talk.scratch.db(), ROOM, line).await.unwrap());
  assert!(talk.chat.sent().is_empty(), "{:?}", talk.chat.sent());
  assert_eq!(talk.taken_back().await, Vec::<String>::new());
}

#[tokio::test]
async fn a_held_line_is_not_among_the_last_lines_the_hearing_is_told_until_it_is_kept() {
  let talk = talking_and_telling().await;

  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the spoken line");
  let held = talk.answered_to(no_wait(), 0, None).await;

  assert_eq!((&held["held"], &held["lines"]), (&json!([{ "messageId": line }]), &json!([])));

  talk.session.let_go();
  talk.rests().await;
  until("the line let go", || talk.held_told() == [(line, true), (line, false)]).await;

  assert_eq!(talk.sounded(line, 0, 0).await["lines"], json!(["the bench is free"]));
}

#[tokio::test]
async fn the_packs_words_hold_no_line_and_over_the_agents_voice_are_not_kept() {
  let talk = talking_and_telling().await;

  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the spoken line");
  let heard = || json!({ "type": "part", "id": numbered(), "text": "Mhm, yeah.", "from": 0, "to": 33_600, "more": false, "timings": {}, "speaker": null });
  let agreed = talk.posted(heard(), 0, &[]).await;

  assert!(agreed["messageId"].is_i64(), "{agreed}");
  assert_eq!(agreed["held"], json!([]));
  assert_eq!(talk.answered_to(no_wait(), 0, None).await["held"], json!([{ "messageId": line }]));

  let cut = json!({ "messageId": line, "seconds": 1.5 }).to_string();
  let over = talk.posted(heard(), 0, &[("cut", cut)]).await;

  assert_eq!(over["messageId"], Value::Null, "{over}");

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn bare_agreement_and_passing_words_leave_the_held_lines_as_they_are() {
  let talk = talking_and_telling().await;

  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the spoken line");
  let heard = |text: &str| json!({ "type": "part", "id": numbered(), "text": text, "from": 0, "to": 33_600, "more": false, "timings": {}, "speaker": null });
  let agreed = talk.posted(heard("yes right"), 0, &[("agreements", "yes,right".to_owned())]).await;

  assert!(agreed["messageId"].is_i64());
  assert_eq!(agreed["held"], json!([]));
  assert_eq!(talk.answered_to(no_wait(), 0, None).await["held"], json!([{ "messageId": line }]));

  let passed = talk.posted(heard("mm"), 0, &[("passing", "mm".to_owned())]).await;

  assert_eq!((&passed["messageId"], &passed["held"]), (&Value::Null, &json!([{ "messageId": line }])));

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_new_speak_takes_the_place_of_the_held_lines_and_of_no_other() {
  let talk = talking_and_telling().await;

  talk.sends(LIVE, "speak", "the bench is free").await;
  talk.sends(LIVE, "speak", "until noon").await;

  let first = talk.aloud("the bench is free").await.expect("a line followed by another stays");
  let second = talk.aloud("until noon").await.expect("the second line");

  talk.part(1, "and tomorrow").await;
  until("the line in the round", || !talk.front.standing.heard.events("round-moved").is_empty()).await;
  *talk.front.standing.agency.unread_words.lock().unwrap() = Some(vec![]);
  talk.sends(LIVE, "speak", "tomorrow it is taken").await;

  for held in [first, second] {
    assert!(rows::is_deleted(talk.scratch.db(), ROOM, held).await.unwrap());
    assert_eq!(talk.kind_of(held).await, live::TAKEN_BACK);
  }

  let replaced = [first, second].map(|held| format!("taken-back|outdated|{held}|{{}}"));

  assert_eq!(talk.taken_back().await, replaced);

  assert!(talk.aloud("tomorrow it is taken").await.is_some());

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_part_after_a_line_that_sounded_asks_for_what_is_new_alone() {
  let talk = talking_and_telling().await;

  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the spoken line");

  talk.sounded(line, 0, 0).await;
  talk.part(1, "so it is free").await;
  talk.reaches("so it is free").await;

  let asked = &CHAT_ROUND.live_lane.answer_new;
  let pushes = talk.front.standing.agency.pushes.lock().unwrap().clone();

  assert!(pushes.iter().any(|(_, text)| text.ends_with(asked.as_str())), "{pushes:?}");

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn an_unfinished_part_keeps_a_line_held_past_its_round_until_the_quiet_after_it() {
  let talk = talking_and_telling().await;
  let voice = talk.front.standing.voice.clone();
  let taking = voice.taking.write().await;
  let ((), part) = tokio::join!(
    async {
      talk.sends(LIVE, "speak", "the bench is free").await;
    },
    async {
      until("the speech handed over", || voice.handed.load(Ordering::SeqCst) == 1).await;

      let part = talk.unfinished("but the other").await;

      drop(taking);
      part
    }
  );
  let line = talk.aloud("the bench is free").await.expect("the spoken line");

  talk.session.let_go();
  talk.rests().await;
  assert_eq!(talk.held_told(), [(line, true)]);

  // The held line stands after the part and is no answer to it.
  assert!(talk.quiet(part).await);
  until("the line let go", || talk.held_told() == [(line, true), (line, false)]).await;
  talk.rests().await;
}

#[tokio::test]
async fn a_talk_s_session_that_fails_leaves_a_held_line_to_the_round_that_reads_the_words() {
  let talk = talking(answering().holding_the_first().failing_at("@live-"), speaking(), HELD, HELD).await;

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();
  providers::choose(talk.scratch.db(), ROOM, &["record".to_owned()]).await.unwrap();

  let body = json!({ "account": OWNERS_ACCOUNT, "name": "Someone", "since": 0, "tellsSounded": true });

  post(&talk.front, &format!("/rooms/{ROOM}/live-talks"), body).await;
  until("the opening send", || talk.session.working()).await;
  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the spoken line");

  talk.part(1, "no wait").await;
  talk.session.let_go();
  until("the line let go", || talk.held_told() == [(line, true), (line, false)]).await;
  assert!(talk.handed("no wait").contains(&MAIN.to_owned()));
  talk.rests().await;
}

#[tokio::test]
async fn a_speak_refused_before_it_is_said_is_traced_by_its_code() {
  let talk = talking_aloud().await;

  talk.open().await;
  until("the opening send", || talk.session.working()).await;

  let asker = json!({ "room": ROOM, "agentName": AGENT, "session": LIVE, "by": format!("chat:{ROOM}") });
  let input = json!({ "text": "the bench is free", "emotion": "no such one" });
  let (_, answer) =
    post(&talk.front, "/sends", json!({ "asker": asker, "tool": "speak", "input": input })).await;

  assert!(answer["refusal"].is_string(), "{answer}");
  assert_eq!(traces(&talk.scratch).await, ["refused|speak-emotion||{}"]);

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_line_of_a_registered_voice_that_is_not_said_leaves_its_voice_and_the_code() {
  let settings = json!({ "liveAnswer": "separate", "voice": "tester", "liveVoice": 7 });
  let talk = talking(answering().holding_the_first(), settings, HELD, HELD).await;

  *talk.front.standing.voice.state.lock().unwrap() = "failed".to_owned();
  providers::choose(talk.scratch.db(), ROOM, &["record".to_owned(), "road-a".to_owned()])
    .await
    .unwrap();
  talk.open().await;
  until("the opening send", || talk.session.working()).await;
  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the line left written");

  tokio::time::timeout(Duration::from_secs(20), async {
    while traces(&talk.scratch).await.len() < 2 {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  })
  .await
  .expect("the unsaid line was never traced");

  let kept = traces(&talk.scratch).await;
  let ordered: Vec<_> = talk.front.standing.voice.briefed().into_iter().map(|one| one.talk).collect();

  assert_eq!(ordered, [None], "a registered service's line is ordered by no talk of the engine's");
  assert_eq!(kept[0], format!("voice|service|{line}|{{\"service\":7}}"));
  assert!(
    kept[1].starts_with("unsaid|") && kept[1].ends_with(&format!("|{line}|{{}}")),
    "{kept:?}"
  );

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_speech_in_a_held_talk_names_the_talk_s_account_and_one_outside_names_none() {
  let talk = talking_aloud().await;

  let voice = talk.front.standing.voice.clone();
  let speeches = || voice.briefed().into_iter().filter(|one| one.kind == "speech");

  taken(&talk.front.receiver(), AGENT, ROOM, "the bench is free", &Spoken::default(), None, &[])
    .await
    .unwrap();
  talk.open().await;
  until("the opening send", || talk.session.working()).await;
  talk.sends(LIVE, "speak", "until noon").await;
  until("the speech in the talk", || speeches().count() == 2).await;

  let named: Vec<Option<Value>> = speeches()
    .map(|one| serde_json::to_value(one).unwrap().get("talkAccount").cloned())
    .collect();

  assert_eq!(named, [None, Some(json!(OWNERS_ACCOUNT))]);
  assert_eq!(speeches().map(|one| one.talk).collect::<Vec<_>>(), [None, Some(format!("{ROOM}-0"))]);

  talk.session.let_go();
  talk.rests().await;
}

// A line the federation's road carries cannot be held once sent, so words still being heard are waited for first.
#[tokio::test]
async fn a_speak_the_federation_carries_waits_for_words_still_being_heard() {
  let talk = talking_aloud().await;

  talk.choose("federation").await;
  talk.open_telling().await;

  let path = format!("/rooms/{ROOM}/live-hearing");
  let name = format!("{ROOM}-0");
  let (status, answer) = put(&talk.front, &path, json!({ "talk": name, "on": true })).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  let sending = talk.asks_to_speak("right away");

  tokio::pin!(sending);
  assert!(
    tokio::time::timeout(Duration::from_millis(300), &mut sending).await.is_err(),
    "it waits"
  );
  assert_eq!(talk.aloud("right away").await, None);

  put(&talk.front, &path, json!({ "talk": name, "on": false })).await;
  sending.await;
  assert!(talk.aloud("right away").await.is_some());

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_speak_kept_in_the_room_waits_for_no_words_being_heard_and_they_hold_it() {
  let talk = talking_and_telling().await;
  let path = format!("/rooms/{ROOM}/live-hearing");

  put(&talk.front, &path, json!({ "talk": format!("{ROOM}-0"), "on": true })).await;

  let sending = talk.sends(LIVE, "speak", "right away");

  tokio::time::timeout(Duration::from_secs(2), sending).await.expect("it goes in at once");

  let line = talk.aloud("right away").await.expect("the line stands");

  talk.part(1, "hold on").await;
  until("the line held", || talk.held_told() == [(line, true)]).await;

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_speak_right_after_the_line_it_answers_went_in_is_not_held_by_it() {
  let talk = talking_aloud().await;

  talk.open().await;
  until("the opening send", || talk.session.working()).await;
  talk.part(1, "what time is it").await;
  // The one line this talk takes into a working round.
  until("the line in the round", || !talk.front.standing.heard.events("round-moved").is_empty()).await;
  // The program has read it: nothing stands queued.
  *talk.front.standing.agency.unread_words.lock().unwrap() = Some(vec![]);
  talk.sends(LIVE, "speak", "nearly nine").await;

  assert!(talk.aloud("nearly nine").await.is_some());

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn words_that_come_while_a_kept_line_s_voice_is_taken_in_hold_it_and_the_call_says_so() {
  let talk = talking_and_telling().await;
  let voice = talk.front.standing.voice.clone();
  let taking = voice.taking.write().await;

  let (answer, ()) = tokio::join!(talk.sends(LIVE, "speak", "the bench is free"), async {
    until("the speech handed over", || voice.handed.load(Ordering::SeqCst) == 1).await;
    talk.part(1, "no, the other one").await;
    drop(taking);
  });

  let line = talk.aloud("the bench is free").await.expect("the line stands");
  let told = answer["lines"][0].as_str().unwrap_or_default();

  assert_eq!(talk.held_told(), [(line, true)]);
  assert!(told.contains(&format!("message {line}: the bench is free")), "{answer}");
  assert!(told.contains("no, the other one"), "{answer}");

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn words_that_come_while_an_answer_s_voice_is_made_keep_it_from_being_sent() {
  let talk = talking_aloud().await;

  talk.choose("federation").await;
  talk.open().await;
  until("the opening send", || talk.session.working()).await;

  let voice = talk.front.standing.voice.clone();
  let taking = voice.taking.write().await;
  let (answer, ()) = tokio::join!(talk.asks_to_speak("the bench is free"), async {
    until("the speech handed over", || voice.handed.load(Ordering::SeqCst) == 1).await;
    talk.part(1, "no, the other one").await;
    drop(taking);
  });

  assert_eq!(answer["stopped"], "new-words", "{answer}");
  assert!(answer["lines"].to_string().contains("no, the other one"), "{answer}");
  assert_eq!(talk.aloud("the bench is free").await, None);
  assert_eq!(traces(&talk.scratch).await, ["refused|new-words||{}"]);

  // The same call made again goes, the words it was stopped for now shown.
  let again = talk.asks_to_speak("the bench is free").await;

  assert_eq!(again["stopped"], Value::Null, "{again}");
  assert!(talk.aloud("the bench is free").await.is_some());

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_speak_waiting_on_words_being_heard_is_held_with_them() {
  let talk = talking_aloud().await;

  talk.choose("federation").await;
  talk.open_telling().await;

  let path = format!("/rooms/{ROOM}/live-hearing");

  put(&talk.front, &path, json!({ "talk": format!("{ROOM}-0"), "on": true })).await;

  let sending = talk.asks_to_speak("right away");

  tokio::pin!(sending);
  assert!(
    tokio::time::timeout(Duration::from_millis(300), &mut sending).await.is_err(),
    "it waits"
  );
  talk.part(1, "hold on").await;

  let answer = sending.await;

  assert!(answer["lines"][0].as_str().unwrap_or_default().contains("hold on"), "{answer}");
  assert_eq!(talk.aloud("right away").await, None);
  assert_eq!(traces(&talk.scratch).await, Vec::<String>::new());

  talk.session.let_go();
  talk.rests().await;
}

// The line of a usage limit's lifting is no answer of the talk: newer words hold only the unsounded answer beside it.
#[tokio::test]
async fn newer_words_hold_no_line_of_a_usage_limit() {
  let talk = talking_on_record().await;
  let receiver = talk.front.receiver();
  let body = json!({ "account": OWNERS_ACCOUNT, "name": "Someone", "since": 0, "tellsSounded": true });

  post(&talk.front, &format!("/rooms/{ROOM}/live-talks"), body).await;
  until("the opening send", || talk.session.working()).await;

  let ready = async || {
    ready_line_as(&receiver.strictly(), AGENT, ROOM, &FixedLine::RestEnds)
      .await
      .unwrap()
      .unwrap()
  };
  let (before, after) = (ready().await, ready().await);

  talk.sends(LIVE, "speak", "the bench is free").await;
  before.say(&receiver).await.unwrap();
  assert!(talk.aloud("the bench is free").await.is_some());
  talk.part(1, "no wait").await;
  after.say(&receiver).await.unwrap();

  let lifting = FIXED_LINES.sentence("en", "rest-ends").unwrap();

  let line = talk.aloud("the bench is free").await.expect("the held answer");

  assert_eq!(talk.held_told(), [(line, true)]);
  assert_eq!(
    talk
      .scratch
      .count(
        r#"SELECT COUNT(*) FROM "messages" WHERE "text" = $1 AND "deleted_at" IS NULL"#,
        vec![lifting.into()]
      )
      .await,
    2,
    "the line said before the words and the one said after them both stand"
  );

  talk.session.let_go();
  talk.rests().await;
}

// The lifting an agent voices is an answer like any other: held back for newer words, it is refused to the agent, whose
// round goes on, and its row is settled once by that round, so it is said once.
#[tokio::test]
async fn a_voiced_lifting_held_back_for_newer_words_is_said_once_by_its_round() {
  let settings = json!({ "liveAnswer": "working", "voice": "tester" });
  let talk = talking(answering().holding_the_first(), settings, HELD, HELD).await;
  let kind = lifting_kind(AGENT);
  let row = Queued {
    kind: Some(&kind),
    sort: Some("notice"),
    ..Queued::default()
  };

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();
  talk.choose("federation").await;
  talk.open().await;
  instructions::queue(talk.scratch.db(), AGENT, ROOM, "the limit has lifted", &row)
    .await
    .unwrap();
  talk.pass().await;
  until("the lifting's round", || talk.session.working()).await;

  let voice = talk.front.standing.voice.clone();
  let taking = voice.taking.write().await;
  let (answer, ()) = tokio::join!(talk.asks_to_speak_as(MAIN, "I am back"), async {
    until("the speech handed over", || voice.handed.load(Ordering::SeqCst) == 1).await;
    talk.part(1, "are you there").await;
    drop(taking);
  });

  assert_eq!(answer["stopped"], "new-words", "{answer}");
  assert!(answer["lines"].to_string().contains("are you there"), "{answer}");
  assert_eq!(talk.aloud("I am back").await, None);

  *talk.front.standing.agency.unread_words.lock().unwrap() = Some(vec![]);
  let again = talk.asks_to_speak_as(MAIN, "I am back").await;

  assert_eq!(again["stopped"], Value::Null, "{again}");
  talk.session.let_go();
  talk.rests().await;
  talk.pass().await;
  talk.rests().await;

  // Kept as a voice note, its mark before its words.
  assert_eq!(
    talk
      .scratch
      .count(r#"SELECT COUNT(*) FROM "messages" WHERE "text" LIKE '%I am back'"#, vec![])
      .await,
    1
  );
  assert_eq!(talk.handed("the limit has lifted"), [MAIN]);
  assert!(talk.riding().await.is_empty());
}

// What each round of the talk's room in a picture says of thinking.
pub(super) fn thinking(picture: &Value) -> Vec<Option<bool>> {
  let rounds = picture["rounds"].as_array().unwrap().iter();

  rounds
    .filter(|round| round["chatId"] == ROOM)
    .map(|round| round["thinking"].as_bool())
    .collect()
}

#[tokio::test]
async fn a_talk_s_round_says_it_thinks_only_over_finished_words_not_yet_answered() {
  let (talk, events) = talking_on_screen(answering().holding_sends(&[1, 2, 3, 4, 5])).await;
  let shown = || thinking(&events.picture());
  let over = || async {
    talk.session.let_go();
    talk.rests().await;
    until("the send's end in the picture", || shown().is_empty()).await;
  };

  talk.open().await;
  until("the opening send", || talk.session.working()).await;
  assert_eq!(shown(), [Some(false)]);
  over().await;

  let unfinished = talk.unfinished("the thing is").await;

  until("the unfinished part's send", || talk.session.working()).await;
  assert_eq!(shown(), [Some(false)]);
  over().await;

  assert!(talk.quiet(unfinished).await);
  until("the send after the quiet", || talk.session.working()).await;
  assert_eq!(shown(), [Some(true)]);

  talk.unfinished("and also").await;
  assert_eq!(shown(), [Some(false)]);
  talk.part(2, "that was all").await;
  assert_eq!(shown(), [Some(true)]);
  talk.reaches("that was all").await;
  over().await;

  // The round that said nothing answered them.
  let lane = talk.runner.lane(LIVE).unwrap();

  lane.instruct(ROOM, "a job came to its end".to_owned(), None, None, Vec::new()).await;
  until("the instruction's send", || talk.session.working()).await;
  assert_eq!(shown(), [Some(false)]);
  over().await;

  talk.part(3, "a finished question").await;
  until("the finished part's send", || talk.session.working()).await;
  assert_eq!(shown(), [Some(true)]);
  over().await;
}

#[tokio::test]
async fn a_failed_talk_round_stops_thinking_before_it_leaves_the_picture() {
  let (talk, events) = talking_on_screen(answering().failing("a word said aloud")).await;

  talk.open().await;
  talk.rests().await;
  talk.part(1, "a word said aloud").await;
  until("the working session's try", || {
    talk.handed("a word said aloud").contains(&MAIN.to_owned())
  })
  .await;
  talk.rests().await;
  until("the sends' end in the picture", || thinking(&events.picture()).is_empty()).await;

  let mut seen: Vec<Vec<Option<bool>>> = events
    .held()
    .iter()
    .filter(|event| event["type"] == "live")
    .map(|event| thinking(&event["live"]))
    .collect();

  seen.dedup();

  assert!(seen.contains(&vec![Some(true)]), "{seen:?}");
  assert!(!seen.windows(2).any(|pair| pair[0] == [Some(true)] && pair[1].is_empty()), "{seen:?}");
}

#[tokio::test]
async fn a_working_round_beside_a_talk_answered_apart_says_nothing_of_thinking_and_leaves_it() {
  let (talk, events) = talking_on_screen(answering().holding_sends(&[1, 2])).await;

  let shown = || thinking(&events.picture());
  let working = talk.runner.lane(MAIN).unwrap();

  working.instruct(ROOM, "a job came to its end".to_owned(), None, None, Vec::new()).await;
  until("the working session's send", || talk.session.working()).await;
  talk.open().await;
  until("the talk's send", || talk.session.carried().len() == 2).await;
  talk.part(1, "a finished question").await;
  assert_eq!(shown(), [None, Some(true)]);

  // The working session's send was held first, so it ends first.
  talk.session.let_go();
  until("the working round's end", || shown().len() == 1).await;
  assert_eq!(shown(), [Some(true)]);

  talk.session.let_go();
  talk.rests().await;
}

// The talk's session is in a round that has not read what was just said.
async fn unread_in_round() -> (Talking, i64, Value) {
  let talk = talking_and_telling().await;

  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the spoken line");

  // The first words are read by the round, the ones after them not.
  talk.says(no_wait(), 0).await;

  let part = talk.says(no_wait_saying(2, "one more thing"), 0).await;

  *talk.front.standing.agency.unread_words.lock().unwrap() = Some(vec![part]);

  let answer = talk.sends(LIVE, "speak", "it is taken after all").await;

  (talk, line, answer)
}

#[tokio::test]
async fn a_speak_meeting_unread_words_is_held_in_place_of_the_one_before_and_kept() {
  let (talk, first, answer) = unread_in_round().await;
  let second = talk.aloud("it is taken after all").await.expect("the held line stands in the room");
  let told = answer["lines"][0].as_str().unwrap_or_default();

  assert!(told.contains(&format!("message {second}: it is taken after all")), "{answer}");
  assert!(told.contains("one more thing"), "{answer}");
  // The line held before the call, by words the call had read, gives way to it.
  assert!(rows::is_deleted(talk.scratch.db(), ROOM, first).await.unwrap());
  assert_eq!(talk.held_told(), [(first, true), (second, true)]);
  assert!(talk.chat.sent().is_empty(), "a line given up reaches no other provider");

  // The words the call's answer told do not stop the keep.
  assert_eq!(talk.decided("keep").await, CHAT_ROUND.live_lane.held_kept);
  assert_eq!(talk.held_told().last(), Some(&(second, false)));

  // How the kept line's time went: it answers the words that held it, and the talk was broken into.
  talk.sounded(second, 0, 0).await;

  let kept = talk
    .scratch
    .count(
      r#"SELECT COUNT(*) FROM "messages" WHERE "message_id" = $1 AND "live" LIKE '%"interrupted":true%'"#,
      vec![second.into()],
    )
    .await;

  assert_eq!(kept, 1);
  talk.carried_on().await;
  assert_eq!(talk.aloud("it is taken after all").await, Some(second));
  assert!(talk.chat.sent().is_empty(), "{:?}", talk.chat.sent());
  assert_eq!(talk.decided("drop").await, CHAT_ROUND.live_lane.held_none);

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_speak_leaves_the_line_held_by_words_it_has_not_read() {
  let talk = talking_and_telling().await;

  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the spoken line");
  let part = talk.says(no_wait(), 0).await;

  *talk.front.standing.agency.unread_words.lock().unwrap() = Some(vec![part]);

  let answer = talk.sends(LIVE, "speak", "until noon").await;

  assert!(!rows::is_deleted(talk.scratch.db(), ROOM, line).await.unwrap());
  assert!(
    answer["lines"][0].as_str().unwrap_or_default().contains("the bench is free"),
    "{answer}"
  );

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn words_the_session_was_not_told_stop_a_keep_and_a_drop_takes_the_line_back() {
  let (talk, first, _) = unread_in_round().await;
  let held = talk.aloud("it is taken after all").await.expect("the held line");
  let later = talk.says(no_wait_saying(3, "and another thing"), 0).await;

  *talk.front.standing.agency.unread_words.lock().unwrap() = Some(vec![later]);

  assert!(talk.decided("keep").await.contains("and another thing"));
  assert_eq!(talk.held_told().last(), Some(&(held, true)));

  // Another room's round and the working session decide nothing of a talk answered apart.
  for (session, room) in [(MAIN, WORK), (MAIN, ROOM), (LIVE, WORK)] {
    let (status, answer) = talk.decides(session, room, "drop").await;

    assert_eq!((status, answer["code"].as_str()), (StatusCode::FORBIDDEN, Some("not-talk-round")));
  }

  assert_eq!(talk.decided("drop").await, CHAT_ROUND.live_lane.held_dropped);
  assert!(rows::is_deleted(talk.scratch.db(), ROOM, held).await.unwrap());
  assert_eq!(talk.kind_of(held).await, live::TAKEN_BACK);

  // The line the second `speak` replaced, then the one dropped.
  let gone = [first, held].map(|line| format!("taken-back|outdated|{line}|{{}}"));

  assert_eq!(talk.taken_back().await, gone);

  talk.session.let_go();
  talk.rests().await;
  assert!(talk.chat.sent().is_empty(), "a line taken back reaches no other provider");
}

fn no_wait_saying(id: u64, text: &str) -> Value {
  let mut heard = no_wait();

  heard["id"] = json!(id);
  heard["text"] = json!(text);
  heard
}

#[tokio::test]
async fn a_talk_opened_again_keeps_the_line_held_and_an_ended_one_leaves_it_written() {
  let talk = talking(answering().holding_the_first(), speaking(), HELD, HELD).await;

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();
  providers::choose(talk.scratch.db(), ROOM, &["record".to_owned()]).await.unwrap();

  let body = json!({ "account": OWNERS_ACCOUNT, "name": "Someone", "since": 0, "tellsSounded": true });

  post(&talk.front, &format!("/rooms/{ROOM}/live-talks"), body.clone()).await;
  until("the opening send", || talk.session.working()).await;
  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the spoken line");

  talk.part(1, "no wait").await;
  talk.close().await;

  let (_, answer) = post(&talk.front, &format!("/rooms/{ROOM}/live-talks"), body).await;

  assert!(answer["talk"].is_string(), "{answer}");
  assert_eq!(talk.says_held(no_wait_saying(2, "still me")).await, json!([{ "messageId": line }]));

  // A round that reads the words while the web is away still lets the line go.
  talk.close().await;
  talk.session.let_go();
  until("the line let go", || talk.held_told().last() == Some(&(line, false))).await;
  talk.rests().await;
  assert!(!rows::is_deleted(talk.scratch.db(), ROOM, line).await.unwrap());
}

// A talk in the agent's own voice on a room of the federation's road, its listener telling what sounds.
async fn talking_on_federation(grace: Duration) -> Talking {
  let talk = talking(answering().holding_the_first(), speaking(), grace, HELD).await;

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();
  talk.choose("federation").await;

  let body = json!({ "account": OWNERS_ACCOUNT, "name": "Someone", "since": 0, "tellsSounded": true });
  let (status, answer) = post(&talk.front, &format!("/rooms/{ROOM}/live-talks"), body).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  until("the opening send", || talk.session.working()).await;

  talk
}

// Words said while the voice of an answer is made, which keeps it a draft.
async fn drafted(talk: &Talking) -> Value {
  let voice = talk.front.standing.voice.clone();
  let taking = voice.taking.write().await;
  let (answer, ()) = tokio::join!(talk.sends(LIVE, "speak", "the bench is free"), async {
    until("the speech handed over", || voice.handed.load(Ordering::SeqCst) == 1).await;
    talk.part(1, "no, the other one").await;
    drop(taking);
  });

  assert_eq!(talk.aloud("the bench is free").await, None);
  assert!(talk.chat.sent().is_empty(), "a draft is sent nowhere");

  answer
}

#[tokio::test]
async fn a_draft_kept_is_sent_in_the_voice_it_was_made_in() {
  let talk = talking_on_federation(HELD).await;
  let answer = drafted(&talk).await;

  assert!(
    answer["lines"][0].as_str().unwrap_or_default().contains("not in the room yet"),
    "{answer}"
  );
  assert_eq!(talk.decided("keep").await, CHAT_ROUND.live_lane.held_kept);
  talk.stands("the bench is free").await;

  let briefing = talk.drafts_told()[0].0;

  assert_eq!(talk.drafts_told(), [(briefing, true), (briefing, false)]);
  assert_eq!(talk.front.standing.voice.handed.load(Ordering::SeqCst), 1, "not voiced again");

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_draft_dropped_is_recorded_as_taken_back_and_sent_nowhere() {
  let talk = talking_on_federation(HELD).await;

  drafted(&talk).await;
  assert_eq!(talk.decided("drop").await, CHAT_ROUND.live_lane.held_dropped);

  let withdrawn = talk
    .scratch
    .count(
      r#"SELECT COUNT(*) FROM "messages" WHERE "text" = 'the bench is free' AND "deleted_at" IS NOT NULL"#,
      vec![],
    )
    .await;

  assert_eq!(withdrawn, 1);

  let number: i64 = talk
    .scratch
    .count(r#"SELECT "message_id" FROM "messages" WHERE "text" = 'the bench is free'"#, vec![])
    .await;

  assert_eq!(talk.kind_of(number).await, live::TAKEN_BACK);
  assert_eq!(talk.taken_back().await, [format!("taken-back|outdated|{number}|{{}}")]);
  talk.session.let_go();
  talk.rests().await;
  assert!(talk.chat.sent().is_empty());
}

#[tokio::test]
async fn a_draft_left_as_the_talk_ends_goes_out_written() {
  let talk = talking_on_federation(SOON).await;

  drafted(&talk).await;
  talk.close().await;

  talk.stands("the bench is free").await;
  assert_eq!(talk.drafts_told().len(), 1, "nothing tells a late line to sound");

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_speak_after_the_answer_that_told_the_words_goes_out_unheld() {
  let (talk, _, _) = unread_in_round().await;
  let held = talk.aloud("it is taken after all").await.expect("the held line");

  // The words stand unread still; the call was made knowing them.
  let answer = talk.sends(LIVE, "speak", "then tomorrow").await;
  let next = talk.aloud("then tomorrow").await.expect("the new line");

  assert!(
    answer["lines"][0].as_str().unwrap_or_default().contains(&format!("message {next}.")),
    "{answer}"
  );
  assert!(rows::is_deleted(talk.scratch.db(), ROOM, held).await.unwrap());
  assert!(!talk.held_told().contains(&(next, true)));

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_draft_is_kept_at_once_past_the_words_its_call_was_told() {
  let talk = talking_on_federation(HELD).await;
  let voice = talk.front.standing.voice.clone();
  let taking = voice.taking.write().await;
  let (_, ()) = tokio::join!(talk.sends(LIVE, "speak", "the bench is free"), async {
    until("the speech handed over", || voice.handed.load(Ordering::SeqCst) == 1).await;

    let part = talk.says(no_wait(), 0).await;

    *talk.front.standing.agency.unread_words.lock().unwrap() = Some(vec![part]);
    drop(taking);
  });

  assert_eq!(talk.decided("keep").await, CHAT_ROUND.live_lane.held_kept);
  talk.stands("the bench is free").await;

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_line_kept_by_a_later_round_s_silence_is_timed_from_the_words_that_held_it() {
  let talk = talking_and_telling().await;
  let voice = talk.front.standing.voice.clone();
  let taking = voice.taking.write().await;
  let (_, part) = tokio::join!(talk.sends(LIVE, "speak", "the bench is free"), async {
    until("the speech handed over", || voice.handed.load(Ordering::SeqCst) == 1).await;

    let part = talk.unfinished("but the other").await;

    drop(taking);
    part
  });
  let line = talk.aloud("the bench is free").await.expect("the spoken line");

  talk.session.let_go();
  talk.rests().await;
  assert!(talk.quiet(part).await);
  until("the line let go", || talk.held_told() == [(line, true), (line, false)]).await;
  talk.rests().await;

  let answered = talk.sounded(line, 0, 0).await;
  let stages = &answered["stages"];

  adds_up(stages, stages["totalMs"].as_i64().expect("the stages"));

  let kept = talk
    .scratch
    .count(
      r#"SELECT COUNT(*) FROM "messages" WHERE "message_id" = $1 AND "live" LIKE '%"answers":' || $2 || ',%'"#,
      vec![line.into(), part.to_string().into()],
    )
    .await;

  assert_eq!(kept, 1, "it answers the words that held it, written after it");
}

#[tokio::test]
async fn the_working_session_answering_a_talk_decides_on_its_held_lines() {
  let settings = json!({ "liveAnswer": "working", "voice": "tester" });
  let talk = talking(answering().holding_the_first(), settings, HELD, HELD).await;

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();

  let body = json!({ "account": OWNERS_ACCOUNT, "name": "Someone", "since": 0, "tellsSounded": true });

  post(&talk.front, &format!("/rooms/{ROOM}/live-talks"), body).await;
  talk.written(ROOM, 900, "read this to me").await;
  until("the working session's round", || talk.session.working()).await;

  let voice = talk.front.standing.voice.clone();
  let taking = voice.taking.write().await;
  let (_, ()) = tokio::join!(talk.sends(MAIN, "speak", "the bench is free"), async {
    until("the speech handed over", || voice.handed.load(Ordering::SeqCst) == 1).await;
    talk.part(1, "no, the other one").await;
    drop(taking);
  });
  let (status, answer) = talk.decides(MAIN, ROOM, "drop").await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  assert_eq!(answer["lines"][0].as_str(), Some(CHAT_ROUND.live_lane.held_dropped.as_str()));

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_line_held_as_its_talk_ends_stays_written_and_is_told_no_release() {
  let talk = talking(answering().holding_the_first(), speaking(), SOON, HELD).await;

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();
  providers::choose(talk.scratch.db(), ROOM, &["record".to_owned(), "road-a".to_owned()])
    .await
    .unwrap();

  let body = json!({ "account": OWNERS_ACCOUNT, "name": "Someone", "since": 0, "tellsSounded": true });

  post(&talk.front, &format!("/rooms/{ROOM}/live-talks"), body).await;
  until("the opening send", || talk.session.working()).await;
  talk.sends(LIVE, "speak", "the bench is free").await;

  let line = talk.aloud("the bench is free").await.expect("the spoken line");

  talk.part(1, "no wait").await;
  talk.close().await;
  // The line is carried on only once the talk's end lets it.
  talk.carried_on().await;
  assert!(talk.chat.sent().is_empty(), "{:?}", talk.chat.sent());

  assert_eq!(talk.held_told(), [(line, true)]);
  assert!(!rows::is_deleted(talk.scratch.db(), ROOM, line).await.unwrap());

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn an_answer_goes_out_in_the_language_last_surely_heard_in_its_talk() {
  let talk = talking(answering(), speaking(), HELD, HELD).await;

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();
  talk.open().await;
  talk.reaches(OPENS).await;
  talk.rests().await;

  let heard = |text: &str, language: &str, sure: bool| json!({ "type": "part", "id": numbered(), "text": text, "from": 0, "to": 33_600, "more": false, "timings": {}, "speaker": null, "language": language, "languageSure": sure });
  let spoken_in = |words: &str| {
    let briefed = talk.front.standing.voice.briefed().into_iter();

    briefed.rev().find(|one| one.text == words).expect("a speech").language
  };

  talk.says(heard("Wie ist der Stand heute", "de", true), 0).await;
  talk.says(heard("mumble mumble from afar", "fr", false), 0).await;

  // Words that may be another language's move the talk's no more than unsure ones.
  let mut unclear = heard("la porte du jardin", "fr", true);

  unclear["languageClear"] = json!(false);
  talk.says(unclear, 0).await;
  talk.rests().await;
  talk.sends(LIVE, "speak", "Alles ist fertig.").await;
  let korean: toml::Table =
    include_str!("../fixtures/line-languages.toml").parse().expect("the fixture is TOML");
  let finished = korean["finished"].as_str().expect("words");

  talk.sends(LIVE, "speak", finished).await;

  // The check of words before they are narrated hears the same talk.
  let engine: &dyn SpeechEngine = talk.front.standing.voice.as_ref();
  let unsaid = Unsaid {
    agent: AGENT,
    chat_id: Some(ROOM),
    text: "Die Sicherung ist fertig.",
    language: None,
    said: None,
    spoken: true,
    voice: "voice-a",
  };
  worded(&talk.front.standing.receiver, engine, unsaid, &Draft::default()).await;
  let checked = talk.front.standing.voice.converted();
  assert_eq!(checked.last().expect("a check").language.as_deref(), Some("de"));

  assert_eq!(spoken_in("Alles ist fertig.").as_deref(), Some("de"));
  // Neither the German heard nor the rooms' English is written in Hangul.
  assert_eq!(spoken_in(finished), None);

  // A guess the voice cannot sound is left out, the line going out all the same.
  *talk.front.standing.voice.unsounded.lock().unwrap() = Some("de".to_owned());
  talk.sends(LIVE, "speak", "Bis morgen.").await;

  assert_eq!(spoken_in("Bis morgen."), None);
  talk.rests().await;
}
