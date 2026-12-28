//! What was said elsewhere: the `[elsewhere]` lines a session is told and the search of the same rooms, which hold
//! to the served person's own words and the agent's words to them.

use std::sync::Arc;

use axum::http::StatusCode;
use bmo_receiver::accounts::let_in;
use bmo_receiver::chat::elsewhere::{self, Into};
use bmo_receiver::chat::lane::Lane;
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::now_ms;
use bmo_receiver::receiver::{Inbound, rows};
use bmo_receiver::roads::{Road, own_program, providers};
use bmo_receiver::routes::routes;
use receiver_ports::agency::Said;
use room_calls::sends::Asker;
use serde_json::json;

use crate::integration::common::helpers::{said_in, timings, until};
use crate::integration::common::queue::{TOKEN, as_console, posted_to};
use crate::integration::common::session::StandInSession;
use crate::integration::common::units::{
  AGENT, OWNER, OWNERS_ACCOUNT, StandInChat, Standing, deployment, registration, unrun, woken,
};
use crate::integration::common::{Scratch, kept_private_to};
use crate::integration::room_round::{ANSWER, FIRST, Round, SESSION};

// The served person's own project room, which keeps a program and so a session of its own, another room of theirs
// on the main lane, and a room they share with another person.
pub(super) const PROJECT: i64 = -20;
pub(super) const SIDE: i64 = -40;
pub(super) const SHARED: i64 = -30;
const OTHER: i64 = 77;

pub(super) struct Rooms {
  pub(super) scratch: Scratch,
  _data: tempfile::TempDir,
  pub(super) standing: Standing,
}

pub(super) async fn rooms() -> Rooms {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let chat = Arc::new(StandInChat::new("road-a").owners(OWNER));
  let standing = woken(unrun(scratch.db(), DataRoot::new(data.path()), vec![chat], deployment()));

  standing.agency.registering(vec![registration(AGENT, "Agent A", vec![AGENT], None)]);
  standing.agency.carrying_on(Arc::new(StandInSession::new(SESSION, ANSWER)));
  kept_private_to(&standing.receiver, OWNER, OWNERS_ACCOUNT).await;

  own_program::set(scratch.db(), PROJECT, true, 1).await.unwrap();

  for (room, accounts) in [
    (PROJECT, vec![OWNERS_ACCOUNT]),
    (SIDE, vec![OWNERS_ACCOUNT]),
    (SHARED, vec![OWNERS_ACCOUNT, 2]),
  ] {
    providers::choose(scratch.db(), room, &[Road::Record.key().to_owned()]).await.unwrap();

    for account in accounts {
      let_in(scratch.db(), room, account, OWNERS_ACCOUNT).await.unwrap();
    }
  }

  Rooms {
    scratch,
    _data: data,
    standing,
  }
}

// One row of a room's record.
struct Row<'a> {
  room: i64,
  id: i64,
  sender: i64,
  agent: Option<&'a str>,
  text: &'a str,
  reply_to: Option<i64>,
  answered: Option<i64>,
  at: i64,
}

fn row(room: i64, id: i64, sender: i64, text: &str) -> Row<'_> {
  Row {
    room,
    id,
    sender,
    agent: None,
    text,
    reply_to: None,
    answered: None,
    at: now_ms() + id,
  }
}

fn own(room: i64, id: i64, text: &str) -> Row<'_> {
  Row {
    agent: Some(AGENT),
    ..row(room, id, 0, text)
  }
}

impl Rooms {
  async fn kept(&self, row: Row<'_>) {
    self
      .scratch
      .run(
        r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text",
             "agent_name", "reply_to_message_id", "answered_sender")
           VALUES ($1, $2, $3, 'someone', $4, $5, $6, $7, $8)"#,
        vec![
          row.room.into(),
          row.id.into(),
          row.sender.into(),
          row.at.into(),
          row.text.into(),
          row.agent.map(str::to_owned).into(),
          row.reply_to.into(),
          row.answered.into(),
        ],
      )
      .await;
  }

  // The lines a send into `room` on its lane carries, recorded as told where it is taken.
  async fn told(&self, room: i64, unified: bool, taken: bool) -> String {
    let receiver = &self.standing.receiver;
    let lane = match room {
      PROJECT => Lane::own(AGENT, PROJECT),
      _ => Lane::main(AGENT),
    };
    let lane = lane.key();
    let into = Into {
      lane: &lane,
      unified,
      session: SESSION,
      rooms: &[room],
      carried: None,
    };
    let Some((lines, owed)) = elsewhere::lines(receiver, &into).await else {
      return String::new();
    };

    if taken {
      elsewhere::told(receiver, owed, Some(SESSION)).await;
    }

    lines
  }

  async fn found(&self, room: i64, query: &str) -> Vec<String> {
    elsewhere::search(&self.standing.receiver, AGENT, room, query, 30)
      .await
      .unwrap()
      .into_iter()
      .map(|hit| hit.text)
      .collect()
  }
}

// Rows of a shared room of every kind, each text naming whether the served person may hear it.
async fn shared(rooms: &Rooms) {
  let long_ago = 1_000;

  rooms
    .kept(Row {
      at: now_ms() - 60_000,
      ..row(SHARED, 1, OWNER, "item before joining")
    })
    .await;
  rooms
    .scratch
    .run(
      r#"UPDATE "room_accounts" SET "added_at" = $1 WHERE "chat_id" = $2"#,
      vec![(now_ms() - long_ago).into(), SHARED.into()],
    )
    .await;
  rooms.kept(row(SHARED, 2, OWNER, "item mine")).await;
  rooms.kept(row(SHARED, 3, OTHER, "item theirs")).await;
  rooms
    .kept(Row {
      answered: Some(OTHER),
      ..own(SHARED, 4, "item answered them")
    })
    .await;
  rooms.kept(own(SHARED, 5, "item answered a mixed round")).await;
  rooms
    .kept(Row {
      reply_to: Some(3),
      ..own(SHARED, 6, "item replied to them")
    })
    .await;
  rooms
    .kept(Row {
      answered: Some(OWNER),
      ..own(SHARED, 7, "item answered me")
    })
    .await;
  rooms
    .kept(Row {
      reply_to: Some(2),
      ..own(SHARED, 8, "item replied to me")
    })
    .await;
}

#[tokio::test]
async fn a_private_room_s_words_reach_another_room_s_send_once_and_again_where_it_was_not_taken() {
  let rooms = rooms().await;

  rooms.kept(row(OWNER, 1, OWNER, "the blue door")).await;
  rooms.kept(own(OWNER, 2, "I will paint it")).await;

  let lines = rooms.told(PROJECT, true, false).await;

  assert!(lines.starts_with("[elsewhere]"), "{lines}");
  assert!(lines.contains("the blue door") && lines.contains("I will paint it"), "{lines}");
  assert_eq!(
    rooms.told(PROJECT, true, true).await.lines().count(),
    lines.lines().count(),
    "not taken"
  );
  assert_eq!(rooms.told(PROJECT, true, true).await, "");
}

#[tokio::test]
async fn of_a_shared_room_only_the_served_person_s_words_and_the_answers_to_them_are_told_or_found() {
  let rooms = rooms().await;

  shared(&rooms).await;

  let lines = rooms.told(PROJECT, true, false).await;
  let heard = ["item mine", "item answered me", "item replied to me"];

  for (text, may) in heard.map(|text| (text, true)).into_iter().chain(
    [
      "item before joining",
      "item theirs",
      "item answered them",
      "item answered a mixed round",
      "item replied to them",
    ]
    .map(|text| (text, false)),
  ) {
    assert_eq!(lines.contains(text), may, "{text}: {lines}");
  }

  assert_eq!(rooms.found(PROJECT, "item").await, heard);
  assert_eq!(rooms.found(SHARED, "item").await, heard);
}

#[tokio::test]
async fn a_room_with_others_in_it_is_told_nothing_and_searched_by_itself_alone() {
  let rooms = rooms().await;

  rooms.kept(row(OWNER, 1, OWNER, "item of the private room")).await;
  rooms.kept(row(SHARED, 1, OWNER, "item of the shared room")).await;

  assert_eq!(rooms.told(SHARED, true, true).await, "");
  assert_eq!(rooms.found(SHARED, "item").await, ["item of the shared room"]);
  assert_eq!(rooms.found(PROJECT, "item").await.len(), 2);
}

// Without one session across rooms each room has its own, which holds no other room's words.
#[tokio::test]
async fn a_session_of_one_room_is_told_the_other_rooms_of_the_same_lane() {
  let rooms = rooms().await;

  rooms.kept(row(SIDE, 1, OWNER, "the green gate")).await;

  assert_eq!(rooms.told(OWNER, true, false).await, "");
  assert!(rooms.told(OWNER, false, false).await.contains("the green gate"));
}

#[tokio::test]
async fn lines_past_the_bounds_are_counted_by_room_with_the_person_s_words_kept_first() {
  let rooms = rooms().await;

  for id in 1..=10 {
    rooms.kept(row(OWNER, id, OWNER, "a person's word")).await;
    rooms.kept(own(OWNER, 100 + id, "an answer")).await;
  }

  let lines = rooms.told(PROJECT, true, false).await;

  assert_eq!(lines.matches("a person's word").count(), 10, "{lines}");
  assert_eq!(lines.matches("an answer").count(), 2, "{lines}");
  assert!(lines.contains(&format!("8 more in chat {OWNER}")), "{lines}");
}

// A round of the private chat ready to be heard, with words waiting in the project room.
async fn round_beside_the_project(session: StandInSession) -> Round {
  let round = Round::stood(timings(), session, None).await;
  let db = round.standing.receiver.db();

  *round.standing.agency.saying.lock().unwrap() = Some(Said::Delivered);
  kept_private_to(&round.standing.receiver, OWNER, OWNERS_ACCOUNT).await;
  providers::choose(db, PROJECT, &[Road::Record.key().to_owned()]).await.unwrap();
  own_program::set(db, PROJECT, true, 1).await.unwrap();
  let_in(db, PROJECT, OWNERS_ACCOUNT, OWNERS_ACCOUNT).await.unwrap();
  said_in_project(&round, 1, "the first note").await;

  round
}

// The same round, its send held working.
async fn working_round(session: StandInSession) -> Round {
  let round = round_beside_the_project(session).await;

  round.hear(1, FIRST).await;
  until("the round's send", || round.session.working()).await;

  round
}

async fn said_in_project(round: &Round, id: i64, text: &str) {
  let message = Inbound {
    sent_at: now_ms(),
    ..said_in(PROJECT, id, text)
  };

  rows::save_message(round.standing.receiver.db(), &message, None, None).await.unwrap();
}

async fn ended(round: &Round) {
  round.session.let_go();
  until("the round's end", || round.runner.idle() && !round.session.working()).await;
}

#[tokio::test]
async fn a_push_carries_only_what_came_since_the_round_s_prompt_and_the_answer_names_whom_it_answered() {
  let round = working_round(StandInSession::new(SESSION, ANSWER)).await;
  let pushed = || round.standing.agency.pushes.lock().unwrap().clone();

  assert!(round.session.prompts()[0].contains("the first note"), "{:?}", round.session.prompts());
  said_in_project(&round, 2, "the second note").await;
  round.hear(2, "more words").await;
  until("the push", || !pushed().is_empty()).await;

  let (_, words) = pushed().remove(0);
  round.standing.receiver.hold_runner(Arc::new(round.runner.clone()));

  let port = routes(round.standing.receiver.clone(), as_console(TOKEN));
  let asker = Asker {
    room: Some(OWNER),
    agent_name: Some(AGENT.to_owned()),
    by: Some(format!("chat:{OWNER}")),
    ..Asker::default()
  };
  let search = json!({ "asker": asker, "query": "the first note" });
  let (status, found) = posted_to(port.clone(), "/room-searches", search.clone()).await;

  assert_eq!(
    (status, &found["items"][0]["text"]),
    (StatusCode::OK, &json!("the first note")),
    "{found}"
  );

  assert!(words.contains("the second note") && !words.contains("the first note"), "{words}");
  round.say(ANSWER).await;
  ended(&round).await;

  let (status, refusal) = posted_to(port, "/room-searches", search).await;

  assert_eq!(
    (status, &refusal["code"]),
    (StatusCode::FORBIDDEN, &json!("not-own-round")),
    "{refusal}"
  );

  let answered = r#"SELECT "answered_sender"::text FROM "messages" WHERE "answered_sender" IS NOT NULL"#;

  assert_eq!(round.scratch.texts(answered).await, [OWNER.to_string()]);

  round.hear(3, "and again").await;
  until("the next send", || round.session.prompts().len() > 1).await;
  assert!(!round.session.prompts()[1].contains("[elsewhere]"), "{:?}", round.session.prompts());
}

#[tokio::test]
async fn a_session_compacted_inside_the_send_is_told_the_lines_again() {
  let session = StandInSession::new(SESSION, ANSWER).ending_with(json!({
    "outcome": "answered",
    "answer": ANSWER,
    "compacted": true,
  }));
  let round = working_round(session).await;

  ended(&round).await;
  round.hear(2, "more words").await;
  until("the next send", || round.session.prompts().len() > 1).await;
  assert!(round.session.prompts()[1].contains("the first note"), "{:?}", round.session.prompts());
}

#[tokio::test]
async fn a_send_that_fails_leaves_the_lines_to_be_told_again() {
  let round =
    round_beside_the_project(StandInSession::new(SESSION, ANSWER).failing("the first note")).await;
  let prompts = || round.session.prompts();

  round.hear(1, FIRST).await;
  until("the round's send", || round.session.working()).await;
  ended(&round).await;

  let failed = prompts().len();

  round.hear(2, "more words").await;
  until("the next send", || prompts().len() > failed).await;
  assert!(prompts()[failed].contains("the first note"), "{:?}", prompts());
}
