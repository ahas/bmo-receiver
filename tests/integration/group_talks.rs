//! A talk of several in one room (docs/messages.md, 「The talk of several」): who may change a seat, that a line said
//! is kept once and answered by one, and what a supervisor given no turn hears with its next.

use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::{Value, json};
use tower::ServiceExt;

use bmo_receiver::accounts::let_in;
use bmo_receiver::chat::around::Around;
use bmo_receiver::chat::runner::Runner;
use bmo_receiver::chat::{live, restart, talk_lane};
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::group_talk;
use bmo_receiver::group_talk::sound;
use bmo_receiver::now_ms;
use bmo_receiver::receiver::{rows, standings};
use receiver_ports::agency::Said;

use crate::integration::common::Scratch;
use crate::integration::common::helpers::{said_in, timings, until};
use crate::integration::common::queue::{Front, TOKEN, front_of, get, post, put};
use crate::integration::common::session::StandInSession;
use crate::integration::common::units::{
  AGENT, Heard, OWNERS_ACCOUNT, StandInChat, StandInWeb, deployment, registration, unrun, woken,
};

mod unsure;

pub const ROOM: i64 = -700;
pub const OTHER: &str = "agent-b";
pub const GUEST: i64 = 2;
pub const STRANGER: i64 = 3;
// A wait no test sits out, and one it does.
pub const NEVER: Duration = Duration::from_secs(600);
const SOON: Duration = Duration::from_millis(100);

pub struct Talk {
  pub scratch: Scratch,
  pub front: Front,
  pub session: Arc<StandInSession>,
  pub runner: Runner,
  pub chat: Arc<StandInChat>,
  pub web: Arc<StandInWeb>,
  pub heard: Arc<Heard>,
}

// A shared room of two accounts, each with one supervisor answering there and able to talk.
pub async fn talk(ask: Duration) -> Talk {
  talk_idle(ask, NEVER).await
}

// A talk that ends as soon as no one of the room sits in it.
pub async fn talk_ending() -> Talk {
  talk_kept(NEVER, SOON, NEVER).await
}

async fn talk_idle(ask: Duration, idle: Duration) -> Talk {
  talk_kept(ask, NEVER, idle).await
}

async fn talk_kept(ask: Duration, grace: Duration, idle: Duration) -> Talk {
  talk_away(ask, grace, grace, idle).await
}

pub async fn talk_away(ask: Duration, away: Duration, grace: Duration, idle: Duration) -> Talk {
  talk_on(ask, away, grace, idle, NEVER, StandInSession::new(AGENT, "ready")).await
}

// `retry` is the wait between the tries of a failed talk session, `session` the one the talk is carried on.
async fn talk_on(
  ask: Duration,
  away: Duration,
  grace: Duration,
  idle: Duration,
  retry: Duration,
  session: StandInSession,
) -> Talk {
  let scratch = Scratch::new().await;

  crate::integration::common::session::no_stages(scratch.db()).await;

  let data = tempfile::tempdir().unwrap();
  let chat = Arc::new(StandInChat::new("road-a"));
  let mut standing =
    woken(unrun(scratch.db(), DataRoot::new(data.path()), vec![chat.clone()], deployment()));

  standing.receiver = standing
    .receiver
    .keeping_talks_for(grace, idle)
    .keeping_lost_talks_for(away)
    .asking_after(ask)
    .retrying_talks_after(retry);

  let receiver = standing.receiver.clone();
  let session = Arc::new(session);
  let runner = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings(), AGENT);
  let supervisors =
    [(AGENT, "Ari", OWNERS_ACCOUNT), (OTHER, "Ben", GUEST)].map(|(name, label, account)| {
      let mut agent = registration(name, label, vec![], None);

      for (key, value) in
        [("liveOn", json!(true)), ("voice", json!("tester")), ("ownerAccount", json!(account))]
      {
        agent.row.insert(key.to_owned(), value);
      }

      agent
    });

  standing.agency.registering(supervisors.to_vec());
  standing.agency.carrying_on(session.clone());
  *standing.agency.saying.lock().unwrap() = Some(Said::Delivered);
  receiver.hold_runner(Arc::new(runner.clone()));
  rows::allow_chat(scratch.db(), ROOM).await.unwrap();
  rows::save_message(scratch.db(), &said_in(ROOM, 1, "hello"), None, None).await.unwrap();

  for account in [OWNERS_ACCOUNT, GUEST] {
    let_in(scratch.db(), ROOM, account, OWNERS_ACCOUNT).await.unwrap();
  }

  for name in [AGENT, OTHER] {
    scratch
      .run(
        r#"INSERT INTO "room_supervisors" ("chat_id", "supervisor") VALUES ($1, $2)"#,
        vec![ROOM.into(), name.into()],
      )
      .await;
  }

  Talk {
    web: standing.web.clone(),
    heard: standing.heard.clone(),
    front: front_of(data, standing),
    scratch,
    session,
    runner,
    chat,
  }
}

impl Talk {
  pub async fn start(&self, account: i64, name: &str) -> Value {
    let body = json!({ "account": account, "name": name });
    let (status, answer) = post(&self.front, &format!("/rooms/{ROOM}/group-talks"), body).await;

    assert_eq!(status, StatusCode::OK, "{answer}");

    answer
  }

  pub async fn join(&self, talk: &Value, account: i64, name: &str) -> (StatusCode, Value) {
    let path = format!("/rooms/{ROOM}/group-talks/{}/seats", talk["groupTalk"]["talkId"]);

    post(&self.front, &path, json!({ "account": account, "name": name })).await
  }

  pub fn seat_path(&self, talk: &Value, seat: &Value) -> String {
    format!("/rooms/{ROOM}/group-talks/{}/seats/{seat}", talk["groupTalk"]["talkId"])
  }

  pub async fn leave(&self, talk: &Value, account: i64, seat: &Value) -> StatusCode {
    self.unseat(talk, seat, json!({ "account": account })).await
  }

  pub async fn unseat(&self, talk: &Value, seat: &Value, body: Value) -> StatusCode {
    let request = Request::builder()
      .method(Method::DELETE)
      .uri(self.seat_path(talk, seat))
      .header("authorization", format!("Bearer {TOKEN}"))
      .header("content-type", "application/json")
      .body(Body::from(body.to_string()))
      .unwrap();

    self.front.routes.clone().oneshot(request).await.unwrap().status()
  }

  // One part said to its end by the person whose talk is `joined`.
  pub async fn part(&self, joined: &Value, id: u64, text: &str) {
    let heard = json!({ "type": "part", "id": id, "text": text, "from": 0, "to": 33_600, "more": false, "timings": {}, "speaker": null });

    self.posts(joined, heard).await;
  }

  pub async fn posts(&self, joined: &Value, heard: Value) {
    let part = |name: &str, value: &str| {
      format!("--line\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
    };
    let body = format!(
      "{}{}--line\r\ncontent-disposition: form-data; name=\"file\"; filename=\"part.wav\"\r\n\
       content-type: audio/wav\r\n\r\nRIFF-sound\r\n--line--\r\n",
      part("talk", joined["talk"].as_str().unwrap()),
      part("part", &heard.to_string()),
    );
    let request = Request::post(format!("/rooms/{ROOM}/live-parts"))
      .header("authorization", format!("Bearer {TOKEN}"))
      .header("content-type", "multipart/form-data; boundary=line")
      .body(Body::from(body))
      .unwrap();
    let response = self.front.routes.clone().oneshot(request).await.unwrap();

    let status = response.status();
    let answer = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();

    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&answer));
  }

  // The prompts of `agent`'s talk sessions that hold `words`.
  pub(super) fn carried(&self, agent: &str, words: &str) -> Vec<String> {
    let session = format!("{agent}@live-{ROOM}");
    let sent = self.session.carried().into_iter();

    sent
      .filter(|(to, prompt)| *to == session && prompt.contains(words))
      .map(|(_, prompt)| prompt)
      .collect()
  }

  pub async fn rests(&self) {
    until("the rounds' end", || self.runner.idle() && !self.session.working()).await;
  }

  pub async fn lines_saying(&self, words: &str) -> i64 {
    let asked = Statement::from_sql_and_values(
      DbBackend::Postgres,
      r#"SELECT COUNT(*) AS "lines" FROM "messages" WHERE "chat_id" = $1 AND "transcript" = $2"#,
      [ROOM.into(), words.into()],
    );

    self.scratch.db().query_one(asked).await.unwrap().unwrap().try_get("", "lines").unwrap()
  }
}

#[tokio::test]
async fn every_seat_of_a_talk_of_several_and_an_agents_line_in_it_answer_one_talk() {
  let talk = talk(NEVER).await;
  let first = talk.start(OWNERS_ACCOUNT, "One").await;
  let (status, second) = talk.join(&first, GUEST, "Two").await;

  assert_eq!(status, StatusCode::OK, "{second}");
  talk.part(&first, 1, "the kettle is on").await;
  talk.part(&second, 2, "the window is open").await;

  talk.scratch.message(ROOM, 900, -91).await;
  talk
    .scratch
    .run(
      r#"UPDATE "messages" SET "agent_name" = $1, "sent_at" = $2 WHERE "chat_id" = $3 AND "message_id" = 900"#,
      vec![AGENT.into(), now_ms().into(), ROOM.into()],
    )
    .await;
  live::keep_taken_back(talk.scratch.db(), ROOM, &[900]).await.unwrap();

  let spoken = talk
    .scratch
    .texts(&format!(
      r#"SELECT "message_id"::text FROM "messages" WHERE "chat_id" = {ROOM} AND "kind" = 'live'"#
    ))
    .await;
  let name = json!(format!("{ROOM}-g{}", first["groupTalk"]["talkId"]));

  assert_eq!(spoken.len(), 2);

  for message in spoken.iter().map(String::as_str).chain(["900"]) {
    let shape = get(&talk.front, &format!("/rooms/{ROOM}/messages/{message}")).await.1;

    assert_eq!(shape["talk"], name, "{message}");
  }
}

#[tokio::test]
async fn a_seat_is_changed_by_its_own_account_alone_and_one_leaving_leaves_the_rest() {
  let talk = talk(NEVER).await;
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let (status, theirs) = talk.join(&mine, GUEST, "Evan").await;

  assert_eq!(status, StatusCode::OK, "{theirs}");
  assert_eq!(talk.join(&mine, STRANGER, "Finn").await.0, StatusCode::FORBIDDEN);

  let ari = &mine["groupTalk"]["seats"][0];

  assert_eq!(ari["agentName"], AGENT);
  assert_eq!(ari["owner"], "Dana");

  let person = theirs["groupTalk"]["seats"]
    .as_array()
    .unwrap()
    .iter()
    .find(|seat| seat["name"] == "Evan");

  assert_eq!(person.unwrap()["account"], json!(GUEST));

  for change in [json!({ "muted": true }), json!({ "removed": true })] {
    let mut body = change;

    body["account"] = json!(GUEST);

    let (status, answer) = put(&talk.front, &talk.seat_path(&mine, &ari["seat"]), body).await;

    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
  }

  let body = json!({ "account": OWNERS_ACCOUNT, "muted": true });
  let (status, answer) = put(&talk.front, &talk.seat_path(&mine, &ari["seat"]), body).await;

  assert_eq!((status, &answer["groupTalk"]["seats"][0]["muted"]), (StatusCode::OK, &json!(true)));

  assert_eq!(talk.leave(&mine, GUEST, &theirs["seat"]).await, StatusCode::OK);

  let (_, state) = get(&talk.front, &format!("/rooms/{ROOM}/group-talks?account={OWNERS_ACCOUNT}")).await;
  let out: Vec<bool> = state["groupTalk"]["seats"]
    .as_array()
    .unwrap()
    .iter()
    .map(|seat| seat["out"].as_bool().unwrap())
    .collect();

  // Evan leaving takes Ben, which is Evan's, out with him.
  assert_eq!(out, [false, true, false, true], "{state}");

  let lanes = talk.front.receiver().talk_lanes().clone();

  until("the supervisor gone with its owner", || !lanes.answers(ROOM, OTHER)).await;
  assert!(lanes.answers(ROOM, AGENT), "the other stays");

  let body = json!({ "account": OWNERS_ACCOUNT, "removed": true });
  let (status, _) = put(&talk.front, &talk.seat_path(&mine, &ari["seat"]), body).await;

  assert_eq!(status, StatusCode::OK);
  until("the seat given up", || !lanes.answers(ROOM, AGENT)).await;

  // Back again, Evan brings Ben along.
  let (status, _) = talk.join(&mine, GUEST, "Evan").await;

  assert_eq!(status, StatusCode::OK);
  until("the supervisor back with its owner", || lanes.answers(ROOM, OTHER)).await;
  assert_eq!(talk_lane::standing(&talk.front.receiver(), bmo_receiver::now_ms()), 1);
}

#[tokio::test]
async fn a_person_s_seat_alone_is_deafened_by_its_own_account_and_the_others_are_told() {
  let talk = talk(NEVER).await;
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let (status, theirs) = talk.join(&mine, GUEST, "Evan").await;

  assert_eq!(status, StatusCode::OK, "{theirs}");

  let ari = &mine["groupTalk"]["seats"][0];

  let deafened = |account: i64| json!({ "account": account, "deafened": true });

  // A supervisor hears no sound, and another's seat is not the owner's to deafen.
  for seat in [&ari["seat"], &theirs["seat"]] {
    let path = talk.seat_path(&mine, seat);
    let (status, answer) = put(&talk.front, &path, deafened(OWNERS_ACCOUNT)).await;

    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
  }

  let path = talk.seat_path(&mine, &theirs["seat"]);
  let (status, answer) = put(&talk.front, &path, deafened(GUEST)).await;

  assert_eq!(status, StatusCode::OK, "{answer}");

  let (_, state) = get(&talk.front, &format!("/rooms/{ROOM}/group-talks?account={OWNERS_ACCOUNT}")).await;
  let seats = state["groupTalk"]["seats"].as_array().unwrap();
  let evan = seats.iter().find(|seat| seat["seat"] == theirs["seat"]).unwrap();

  assert_eq!((&evan["deafened"], &evan["muted"]), (&json!(true), &json!(false)), "{state}");

  let told = sound::standing(&talk.front.receiver(), ROOM).unwrap();
  let told: Value = serde_json::from_str(&told).unwrap();
  let deaf = json!({ "seat": theirs["seat"], "muted": false, "deafened": true, "unable": false });

  assert!(told["seats"].as_array().unwrap().contains(&deaf), "{told}");
}

#[tokio::test]
async fn a_line_is_kept_once_and_the_one_called_is_given_the_one_turn() {
  let talk = talk(NEVER).await;
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let words = "Ben, what is left to do";

  talk.rests().await;
  talk.part(&mine, 1, words).await;
  until(words, || !talk.carried(OTHER, words).is_empty()).await;
  talk.rests().await;
  talk.part(&mine, 1, words).await;
  talk.rests().await;

  assert_eq!(talk.lines_saying(words).await, 1);
  assert_eq!(talk.carried(OTHER, words).len(), 1);
  assert_eq!(talk.carried(AGENT, words), Vec::<String>::new());
}

#[tokio::test]
async fn a_line_given_no_turn_is_told_once_with_the_next_turn() {
  let talk = talk(NEVER).await;
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let missed = "Dana, shall we eat first";

  talk.rests().await;
  talk.part(&theirs, 1, missed).await;
  talk.rests().await;
  assert_eq!(talk.carried(AGENT, missed), Vec::<String>::new());

  talk.part(&mine, 2, "Ari, note that down").await;
  until("the turn", || !talk.carried(AGENT, "note that down").is_empty()).await;
  talk.rests().await;
  talk.part(&mine, 3, "Ari, and one more thing").await;
  until("the next turn", || !talk.carried(AGENT, "one more thing").is_empty()).await;
  talk.rests().await;

  assert_eq!(talk.carried(AGENT, missed).len(), 1);

  let later = talk.carried(AGENT, "one more thing");

  assert!(
    !later[0].contains("note that down"),
    "a line handed as words is not told again: {}",
    later[0]
  );
}

#[tokio::test]
async fn words_to_nobody_wake_one_supervisor_once_nobody_speaks_on() {
  let talk = talk(SOON).await;
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let words = "what a long day";

  talk.rests().await;
  talk.part(&mine, 1, words).await;
  until(words, || !talk.carried(AGENT, words).is_empty()).await;
  talk.rests().await;

  assert_eq!(talk.carried(AGENT, words).len(), 1, "the speaker's own");
  assert_eq!(talk.carried(OTHER, words), Vec::<String>::new());
}

#[tokio::test]
async fn a_restart_keeps_the_talk_and_wakes_nobody_on_a_line_given_no_turn() {
  let talk = talk(NEVER).await;
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let words = "Evan, are you there";

  talk.join(&mine, GUEST, "Evan").await;
  talk.rests().await;
  talk.part(&mine, 1, words).await;
  talk.rests().await;

  let receiver = talk.front.receiver();
  let unread = r#"INSERT INTO "chat_reads" ("chat_id", "last_read_message_id") VALUES ($1, 0)
       ON CONFLICT ("chat_id") DO UPDATE SET "last_read_message_id" = 0"#;

  talk.scratch.run(unread, vec![ROOM.into()]).await;
  receiver.group_talks().forget(ROOM);
  receiver.talk_lanes().forget(ROOM);
  group_talk::recover(&receiver).await.unwrap();
  talk_lane::recover(&receiver).await.unwrap();

  let after = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings(), AGENT);

  restart::resume_backlog(&receiver, &after).await.unwrap();
  until("nothing left working", || after.idle() && !talk.session.working()).await;

  assert_eq!(talk.carried(AGENT, words), Vec::<String>::new());
  assert_eq!(talk.carried(OTHER, words), Vec::<String>::new());
  assert_eq!(receiver.group_talks().state(ROOM).map(|state| state.seats.len()), Some(4));
  assert!(receiver.talk_lanes().stands(ROOM));
}

#[tokio::test]
async fn a_talk_nothing_is_heard_of_ends_and_leaves_the_room_free() {
  let talk = talk_idle(NEVER, SOON).await;
  let receiver = talk.front.receiver();

  talk.start(OWNERS_ACCOUNT, "Dana").await;
  until("the talk's end", || !receiver.group_talks().stands(ROOM)).await;
  until("the seats given up", || !receiver.talk_lanes().stands(ROOM)).await;
  talk.start(OWNERS_ACCOUNT, "Dana").await;
}

#[tokio::test]
async fn a_row_left_open_with_no_talk_on_it_does_not_hold_the_room() {
  let talk = talk(NEVER).await;
  let stray = r#"INSERT INTO "group_talks" ("chat_id", "state", "opened_at") VALUES ($1, '{}', 1)"#;

  talk.scratch.run(stray, vec![ROOM.into()]).await;
  group_talk::recover(&talk.front.receiver()).await.unwrap();
  talk.start(OWNERS_ACCOUNT, "Dana").await;
}

#[tokio::test]
async fn a_supervisor_taken_out_while_words_wait_is_given_no_turn_and_one_put_back_is_given_one() {
  let talk = talk(Duration::from_millis(500)).await;
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let ari = &mine["groupTalk"]["seats"][0]["seat"];
  let words = "what a long day";
  let take = |removed: bool| json!({ "account": OWNERS_ACCOUNT, "removed": removed });
  let lanes = talk.front.receiver().talk_lanes().clone();

  talk.rests().await;
  talk.part(&mine, 1, words).await;
  put(&talk.front, &talk.seat_path(&mine, ari), take(true)).await;
  until("the seat given up", || !lanes.answers(ROOM, AGENT)).await;
  tokio::time::sleep(Duration::from_millis(800)).await;
  talk.rests().await;

  let sent = talk.session.carried();

  // Neither its talk session nor its working one is handed the words.
  assert!(
    sent
      .iter()
      .all(|(session, prompt)| session == &format!("{OTHER}@live-{ROOM}") || !prompt.contains(words)),
    "{sent:?}"
  );

  put(&talk.front, &talk.seat_path(&mine, ari), take(false)).await;
  put(&talk.front, &talk.seat_path(&mine, ari), take(true)).await;
  put(&talk.front, &talk.seat_path(&mine, ari), take(false)).await;

  let called = "Ari, are you back";

  // The words open a send of their own, or go into the one still working.
  let session = format!("{AGENT}@live-{ROOM}");
  let given = || {
    let pushes = talk.front.standing.agency.pushes.lock().unwrap();
    let pushed = pushes.iter().filter(|(to, words)| *to == session && words.contains(called)).count();

    talk.carried(AGENT, called).len() + pushed
  };

  talk.part(&mine, 2, called).await;
  until(called, || given() > 0).await;
  talk.rests().await;

  assert_eq!(given(), 1);
}

// A supervisor gone from the room leaves the talk under way there: it hears nothing more, and the others go on.
#[tokio::test]
async fn a_supervisor_gone_from_the_room_leaves_the_talk_and_the_others_go_on() {
  let talk = talk(NEVER).await;
  let receiver = talk.front.receiver();
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;

  talk.rests().await;
  standings::left(&receiver, ROOM, AGENT, "road-a", now_ms()).await.unwrap();

  assert!(!receiver.group_talks().seats(ROOM, AGENT));
  assert!(receiver.group_talks().seats(ROOM, OTHER));
  until("the seat given up", || !receiver.talk_lanes().answers(ROOM, AGENT)).await;

  let called = "Ari, are you there";

  talk.part(&mine, 1, called).await;
  tokio::time::sleep(Duration::from_millis(200)).await;
  talk.rests().await;

  assert!(talk.carried(AGENT, called).is_empty(), "{:?}", talk.session.carried());
}

// One whose seat went with its person, gone from the room meanwhile, does not come back with them.
#[tokio::test]
async fn a_supervisor_gone_while_its_person_is_away_does_not_come_back_with_them() {
  let talk = talk(NEVER).await;
  let receiver = talk.front.receiver();
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let joined = talk.join(&mine, GUEST, "Noor").await.1;

  talk.rests().await;
  assert!(receiver.group_talks().seats(ROOM, OTHER));
  assert_eq!(talk.leave(&mine, GUEST, &joined["seat"]).await, StatusCode::OK);
  standings::left(&receiver, ROOM, OTHER, "road-a", now_ms()).await.unwrap();
  talk.join(&mine, GUEST, "Noor").await;

  assert!(!receiver.group_talks().seats(ROOM, OTHER));
}

#[tokio::test]
async fn the_room_s_screens_are_told_once_that_a_talk_opened_and_once_that_it_ended() {
  let talk = talk_ending().await;
  let told = || talk.heard.events("group-talk");
  let event = json!({ "type": "group-talk", "chatId": ROOM, "messageId": null });
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;

  assert_eq!(told(), std::slice::from_ref(&event));
  assert_eq!(talk.leave(&mine, OWNERS_ACCOUNT, &mine["seat"]).await, StatusCode::OK);
  until("the end told", || told().len() > 1).await;
  assert_eq!(told(), [event.clone(), event]);
}

#[tokio::test]
async fn a_new_talk_opens_while_the_ended_one_still_waits_for_its_round() {
  let talk = talk_ending().await;
  let receiver = talk.front.receiver();
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;

  talk.rests().await;
  talk.session.hold_next();
  talk.part(&mine, 1, "Ari, note that down").await;
  until("the round", || talk.session.working()).await;
  assert_eq!(talk.leave(&mine, OWNERS_ACCOUNT, &mine["seat"]).await, StatusCode::OK);
  until("the talk's end", || !receiver.group_talks().stands(ROOM)).await;

  let (_, state) = get(&talk.front, &format!("/rooms/{ROOM}/group-talks?account={OWNERS_ACCOUNT}")).await;

  assert_eq!(state["opens"], true, "{state}");

  let again = talk.start(OWNERS_ACCOUNT, "Dana").await;

  talk.session.let_go();
  talk.rests().await;
  talk.part(&again, 2, "Ari, are you there").await;
  until("the new talk's turn", || !talk.carried(AGENT, "are you there").is_empty()).await;
  talk.rests().await;

  assert!(receiver.talk_lanes().answers(ROOM, AGENT));
}

#[tokio::test]
async fn an_ended_talk_s_wait_for_a_lost_seat_leaves_the_next_talk_alone() {
  let away = Duration::from_secs(1);
  let talk = talk_away(NEVER, away, SOON, NEVER).await;
  let receiver = talk.front.receiver();
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let lost = json!({ "account": OWNERS_ACCOUNT, "lost": true });

  assert_eq!(talk.unseat(&mine, &mine["seat"], lost).await, StatusCode::OK);
  assert_eq!(talk.leave(&mine, OWNERS_ACCOUNT, &mine["seat"]).await, StatusCode::OK);
  until("the talk's end", || !receiver.group_talks().stands(ROOM)).await;

  // Seated twice, the new talk's seat has come and gone as often as the lost one had.
  let again = talk.start(OWNERS_ACCOUNT, "Dana").await;

  assert_eq!(talk.join(&again, OWNERS_ACCOUNT, "Dana").await.0, StatusCode::OK);

  let (_, theirs) = talk.join(&again, GUEST, "Evan").await;
  let lost = json!({ "account": GUEST, "lost": true });
  let out = |seat: &Value| {
    let state = receiver.group_talks().state(ROOM).expect("the new talk stands");

    state.seats.iter().any(|one| json!(one.id) == *seat && one.out)
  };

  assert_eq!(talk.unseat(&again, &theirs["seat"], lost).await, StatusCode::OK);
  // A wait begun after the ended talk's, so that one is over once this one is.
  until("the later wait's end", || out(&theirs["seat"])).await;

  assert!(!out(&again["seat"]));
}

// The account's seat left by its person's own choice.
fn chosen(account: i64) -> Value {
  json!({ "account": account, "chosen": true })
}

#[tokio::test]
async fn a_talk_ends_at_once_when_the_last_person_leaves_by_choice() {
  let talk = talk(NEVER).await;
  let receiver = talk.front.receiver();
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;

  assert_eq!(talk.unseat(&mine, &mine["seat"], chosen(OWNERS_ACCOUNT)).await, StatusCode::OK);
  assert!(receiver.group_talks().stands(ROOM), "another still sits");
  assert_eq!(talk.unseat(&mine, &theirs["seat"], chosen(GUEST)).await, StatusCode::OK);
  assert!(!receiver.group_talks().stands(ROOM));
}

#[tokio::test]
async fn a_supervisor_left_sitting_alone_keeps_no_talk_standing() {
  let talk = talk(NEVER).await;
  let receiver = talk.front.receiver();
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;

  // Ben's owner never joined, so Ben sits on as Dana leaves.
  assert!(receiver.group_talks().seats(ROOM, OTHER));
  assert_eq!(talk.unseat(&mine, &mine["seat"], chosen(OWNERS_ACCOUNT)).await, StatusCode::OK);
  assert!(!receiver.group_talks().stands(ROOM));
}

#[tokio::test]
async fn a_talk_stands_while_one_who_left_without_choosing_may_come_back() {
  for how in [json!({ "account": GUEST }), json!({ "account": GUEST, "lost": true })] {
    let talk = talk(NEVER).await;
    let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
    let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;

    assert_eq!(talk.unseat(&mine, &theirs["seat"], how.clone()).await, StatusCode::OK);
    assert_eq!(talk.unseat(&mine, &mine["seat"], chosen(OWNERS_ACCOUNT)).await, StatusCode::OK);
    assert!(talk.front.receiver().group_talks().stands(ROOM), "{how}");
  }
}

#[tokio::test]
async fn a_lost_seat_already_emptied_is_still_waited_for() {
  let talk = talk_away(NEVER, SOON, NEVER, NEVER).await;
  let receiver = talk.front.receiver();
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let lost = json!({ "account": GUEST, "lost": true });

  assert_eq!(talk.unseat(&mine, &theirs["seat"], lost).await, StatusCode::OK);
  until("the lost seat emptied", || {
    let state = receiver.group_talks().state(ROOM).unwrap();

    state.seats.iter().any(|seat| json!(seat.id) == theirs["seat"] && seat.out)
  })
  .await;
  assert_eq!(talk.unseat(&mine, &mine["seat"], chosen(OWNERS_ACCOUNT)).await, StatusCode::OK);
  assert!(receiver.group_talks().stands(ROOM));
}

// The web sends a leaving twice, by the closing socket and by the button, in either order.
#[tokio::test]
async fn a_leaving_by_choice_told_twice_holds_no_talk_in_either_order() {
  for socket in [json!({ "account": GUEST }), json!({ "account": GUEST, "lost": true })] {
    for socket_first in [true, false] {
      let talk = talk(NEVER).await;
      let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
      let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
      let mut both = [socket.clone(), chosen(GUEST)];

      if !socket_first {
        both.reverse();
      }

      for body in both {
        assert_eq!(talk.unseat(&mine, &theirs["seat"], body).await, StatusCode::OK);
      }

      assert_eq!(talk.unseat(&mine, &mine["seat"], chosen(OWNERS_ACCOUNT)).await, StatusCode::OK);
      assert!(
        !talk.front.receiver().group_talks().stands(ROOM),
        "{socket}, socket first: {socket_first}"
      );
    }
  }
}

#[tokio::test]
async fn one_who_came_back_or_was_waited_for_in_vain_holds_the_talk_no_longer() {
  let came_back = talk(NEVER).await;
  let mine = came_back.start(OWNERS_ACCOUNT, "Dana").await;
  let (_, theirs) = came_back.join(&mine, GUEST, "Evan").await;

  came_back.leave(&mine, GUEST, &theirs["seat"]).await;
  came_back.join(&mine, GUEST, "Evan").await;
  came_back.unseat(&mine, &theirs["seat"], chosen(GUEST)).await;
  came_back.unseat(&mine, &mine["seat"], chosen(OWNERS_ACCOUNT)).await;
  assert!(!came_back.front.receiver().group_talks().stands(ROOM));

  let gave_up = talk_kept(NEVER, SOON, NEVER).await;
  let receiver = gave_up.front.receiver();
  let mine = gave_up.start(OWNERS_ACCOUNT, "Dana").await;
  let (_, theirs) = gave_up.join(&mine, GUEST, "Evan").await;

  gave_up.leave(&mine, GUEST, &theirs["seat"]).await;
  until("the wait given up", || !receiver.group_talks().may_come_back(ROOM)).await;
  gave_up.unseat(&mine, &mine["seat"], chosen(OWNERS_ACCOUNT)).await;
  assert!(!receiver.group_talks().stands(ROOM));
}

const CALLS: [&str; 3] = ["Ari, are you there", "Ari, can you hear me", "Ari, answer me please"];
const TURN: &str = "If put to you or to a supervisor";
const MISSED: &str = "These came while you could not answer";
const OPENING: &str = "A live talk has opened";
const CHANCE: &str = "Not called: add a sentence";

impl Talk {
  // The room left to one supervisor, so every talk send is its.
  async fn of_one_supervisor(self) -> Self {
    let other = r#"DELETE FROM "room_supervisors" WHERE "supervisor" = $1"#;

    self.scratch.run(other, vec![OTHER.into()]).await;
    self
  }

  // What went into `agent`'s talk session by a push into its working send.
  fn pushed(&self, agent: &str) -> String {
    let session = format!("{agent}@live-{ROOM}");
    let pushes = self.front.standing.agency.pushes.lock().unwrap();

    pushes
      .iter()
      .filter(|(to, _)| *to == session)
      .map(|(_, words)| format!("{words}\n"))
      .collect()
  }
}

#[tokio::test]
async fn words_said_while_a_talk_s_session_opens_go_into_its_first_send_under_one_turn_line() {
  let session = StandInSession::new(AGENT, "ready").holding_the_first();
  let talk = talk_on(NEVER, NEVER, NEVER, NEVER, NEVER, session).await.of_one_supervisor().await;
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;

  until("the opening send", || talk.session.working()).await;

  for (number, words) in (1..).zip(CALLS) {
    talk.part(&mine, number, words).await;
    until(words, || talk.pushed(AGENT).contains(words)).await;
  }

  let pushed = talk.pushed(AGENT);

  assert_eq!(pushed.matches(TURN).count(), 1, "{pushed}");
  assert!(!pushed.contains(MISSED), "{pushed}");

  talk.session.let_go();
  talk.rests().await;

  assert_eq!(talk.session.carried().len(), 1, "one send answers them all");
}

#[tokio::test]
async fn a_push_the_opening_send_refused_is_offered_again_under_its_turn_line() {
  let session = StandInSession::new(AGENT, "ready").holding_the_first();
  let talk = talk_on(NEVER, NEVER, NEVER, NEVER, NEVER, session).await.of_one_supervisor().await;
  let saying = |said: Said| *talk.front.standing.agency.saying.lock().unwrap() = Some(said);
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let offered = || talk.pushed(AGENT).matches(CALLS[0]).count();

  until("the opening send", || talk.session.working()).await;
  saying(Said::Refused);
  talk.part(&mine, 1, CALLS[0]).await;
  until("the refused push", || offered() > 0).await;
  saying(Said::Delivered);

  let refused = offered();

  until("the push taken", || offered() > refused).await;
  talk.session.let_go();
  talk.rests().await;

  assert_eq!(talk.pushed(AGENT).matches(TURN).count(), offered(), "{}", talk.pushed(AGENT));
}

#[tokio::test]
async fn words_a_failing_talk_session_could_not_take_are_answered_in_one_send_once_it_starts() {
  let session = StandInSession::new(AGENT, "ready").failing_at("@live-");
  let talk = talk_on(NEVER, NEVER, NEVER, NEVER, Duration::from_secs(1), session)
    .await
    .of_one_supervisor()
    .await;
  let lanes = talk.front.receiver().talk_lanes().clone();
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let tried = || talk.carried(AGENT, "").len();
  let mut agents = talk.front.standing.agency.agents();

  for agent in &mut agents {
    agent.row.insert("liveForwardness".to_owned(), json!("free"));
  }

  talk.front.standing.agency.registering(agents);
  talk.join(&mine, GUEST, "Evan").await;

  until("the two tries made at once", || tried() == 2 && lanes.retrying(ROOM, AGENT)).await;

  for (number, words) in (1..).zip(CALLS) {
    talk.part(&mine, number, words).await;
  }

  // Words to another person leave a forward supervisor only the chance to say something.
  let aside = "Evan, what a long day";

  talk.part(&mine, 4, aside).await;

  let shown = async || {
    let path = format!("/rooms/{ROOM}/group-talks?account={OWNERS_ACCOUNT}");
    let (_, state) = get(&talk.front, &path).await;
    let seats = state["groupTalk"]["seats"].as_array().unwrap();

    seats.iter().find(|seat| seat["agentName"] == AGENT).unwrap()["unable"].clone()
  };

  assert_eq!(shown().await, json!(true));
  until("the third try", || tried() == 3).await;

  let third = talk.carried(AGENT, "").pop().unwrap();

  // A word that started a try of its own would have gone without the words after it.
  assert!(CALLS.iter().all(|words| third.contains(words)), "{third}");
  talk.session.mended();
  until("the try that succeeds", || tried() == 4).await;
  talk.rests().await;

  let answering = talk.carried(AGENT, "").pop().unwrap();

  for words in [OPENING, MISSED, aside].into_iter().chain(CALLS) {
    assert!(answering.contains(words), "{words}: {answering}");
  }

  assert!(!answering.contains(CHANCE), "a call not answered stays a call: {answering}");

  assert_eq!(answering.matches(TURN).count(), 1, "{answering}");
  assert_eq!(tried(), 4);
  assert_eq!(shown().await, json!(false));

  let elsewhere: Vec<_> = talk
    .session
    .carried()
    .into_iter()
    .filter(|(to, prompt)| to == AGENT && CALLS.iter().any(|words| prompt.contains(words)))
    .collect();

  assert_eq!(elsewhere, [], "nothing goes to the working session");
}

#[tokio::test]
async fn a_talk_that_ended_is_not_tried_again() {
  let session = StandInSession::new(AGENT, "ready").failing_at("@live-");
  let retry = Duration::from_millis(300);
  let talk = talk_on(NEVER, NEVER, NEVER, NEVER, retry, session).await.of_one_supervisor().await;
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;
  let lanes = talk.front.receiver().talk_lanes().clone();
  let ari = &mine["groupTalk"]["seats"][0]["seat"];

  until("the try waited for", || {
    lanes.retrying(ROOM, AGENT) && talk.carried(AGENT, "").len() == 2
  })
  .await;

  let removed = json!({ "account": OWNERS_ACCOUNT, "removed": true });

  for (number, words) in (1..).zip(CALLS) {
    talk.part(&mine, number, words).await;
  }

  put(&talk.front, &talk.seat_path(&mine, ari), removed).await;

  until("the seat given up", || lanes.standing_in(ROOM, AGENT).is_none()).await;
  until("its session put to rest", || {
    talk.front.standing.agency.rested() == [format!("{AGENT}@live-{ROOM}")]
  })
  .await;

  let tried = talk.carried(AGENT, "").len();

  tokio::time::sleep(retry * 2).await;
  talk.rests().await;

  assert_eq!(talk.carried(AGENT, "").len(), tried, "no try starts a session");
  assert!(talk.carried(AGENT, "The talk is over").is_empty(), "no summary is asked of it");
}
