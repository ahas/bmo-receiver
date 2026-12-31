//! A handoff asked for ahead of a fresh session (docs/api.md, 「Handoffs」; docs/unified-bmo.md, 「Replacing the
//! session」): the route has the agent's standing session write its handoff file and keeps it, a second asking while
//! one runs waits in line for it unless it comes from inside that handoff's send waiting on the agency, an agent with no opened session writes nothing, and the next fresh session's first send
//! opens on the file, then the room's words, then the brain, and a supervisor no handoff was asked for keeps its
//! session. The asking never waits for a round that itself waits on the agency and never outlasts the service's stop, words said meanwhile and words a
//! failed round gave back are the fresh session's first send's new messages, and a round refused because the session is in
//! another send waits for it and fails nothing.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::http::StatusCode;
use bmo_receiver::chat::around::Around;
use bmo_receiver::chat::cache::{
  Route, force_key, force_reset, owe_replacement, owed_replacement, set_active_route,
};
use bmo_receiver::chat::conversation::{Asking as RoundAsking, Held, Timings, Touching};
use bmo_receiver::chat::generation;
use bmo_receiver::chat::handoff::{self, Asking, Note, carried_key, clean_key, lost_key, pending_key};
use bmo_receiver::chat::runner::Runner;
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::receiver::{Context, Inbound, Receiver};
use bmo_receiver::routes::routes;
use bmo_receiver::store::settings;
use receiver_codes::{SendRefusal, SessionReason};
use receiver_ports::agency::SendAsk;
use room_calls::sends::{Act, Asked, Asker, SayInput};
use sea_orm::{ConnectionTrait, TransactionTrait};
use serde_json::json;

use crate::integration::common::Scratch;
use crate::integration::common::helpers::{
  owner_said, owners_room, timings, until_sends, waiting_on_lock, worded,
};
use crate::integration::common::queue::{TOKEN, post, posted_to, stood};
use crate::integration::common::served_agency::ServedAgency;
use crate::integration::common::session::{StandInSession, handoff_path, writing_handoff};
use crate::integration::common::units::{
  ADDRESS, AGENT, Node, OWNER, OWNERS_ACCOUNT, StandInChat, deployment, owned_by, registration, unrun,
  woken,
};

// The line a new session opens on, naming the handoff file it reads.
const NEW: &str = "]: new session, handoff ";
const NOTE: &str = "what the closing session was in the middle of";

#[tokio::test]
async fn the_route_has_the_standing_session_write_its_handoff_keeps_it_and_queues_a_second_asking() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  let session = Arc::new(
    StandInSession::new("agent-a@agent", "unused")
      .at_generation(3)
      .acting(writing_handoff(NOTE)),
  );
  let mut agent = registration(AGENT, "Agent A", vec![ADDRESS], None);

  agent.row.insert("sessionScope".to_owned(), json!("agent"));
  front.standing.agency.registering(vec![agent]);
  front.standing.agency.carrying_on(session.clone());

  let (status, body) = post(&front, "/handoffs/agent-a", json!({ "reason": "the agency restarted" })).await;

  assert_eq!(status, StatusCode::OK, "{body}");
  assert_eq!(body["bytes"], NOTE.len());

  let path = body["path"].as_str().unwrap().to_owned();

  assert_eq!(std::fs::read_to_string(&path).unwrap(), NOTE);
  assert_eq!(settings::get(scratch.db(), &pending_key(AGENT)).await.unwrap(), Some(path));
  // The handoff send answers the owner's private chat where the asking names no room, carrying its block.
  assert_eq!(session.rooms(), [Some(OWNER)]);

  // A handoff of the same agent under way holds the second asking in line until it ends, which is then answered
  // by the handoff kept.
  let under_way = Asking::begin(&front.standing.receiver, AGENT).await.expect("the line is free");
  let again = post(&front, "/handoffs/agent-a", json!({ "reason": "again" }));

  tokio::pin!(again);
  assert!(
    tokio::time::timeout(Duration::from_millis(200), &mut again).await.is_err(),
    "it waits in line"
  );
  drop(under_way);

  let (status, body) = again.await;

  assert_eq!(status, StatusCode::OK, "{body}");
  assert_eq!(body["bytes"], NOTE.len());

  // An asking made while the handoff under way waits on the agency comes from inside that handoff's own send, so
  // it is answered at once instead of waiting in line behind the very asking it answers.
  let under_way = Asking::begin(&front.standing.receiver, AGENT).await.expect("the line is free");
  let at_agency = front.standing.receiver.handoff_waits_on_agency(AGENT);
  let (status, body) = tokio::time::timeout(
    Duration::from_secs(5),
    post(&front, "/handoffs/agent-a", json!({ "reason": "from inside" })),
  )
  .await
  .expect("an asking from inside the handoff under way is answered at once");

  assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
  drop((at_agency, under_way));

  let (status, _) = post(&front, "/handoffs/agent-a", json!({ "reason": "" })).await;

  assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_standing_session_the_agency_names_no_generation_for_is_still_asked() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  // The agency lets its record of the session go before it asks, so its state names no generation while the
  // program still stands and can write the handoff.
  let session = Arc::new(StandInSession::new("agent-c@agent", "unused").acting(writing_handoff(NOTE)));
  let mut agent = owned_by(registration("agent-c", "Agent X", vec![ADDRESS], None), OWNERS_ACCOUNT);

  agent.row.insert("sessionScope".to_owned(), json!("agent"));
  front.standing.agency.registering(vec![agent]);
  front.standing.agency.carrying_on(session.clone());

  let (status, body) = post(&front, "/handoffs/agent-c", json!({ "reason": "a program stood anew" })).await;

  assert_eq!(status, StatusCode::OK, "{body}");
  assert_eq!(body["bytes"], NOTE.len());
  assert_eq!(std::fs::read_to_string(body["path"].as_str().unwrap()).unwrap(), NOTE);
  assert_eq!(session.rooms(), [Some(OWNER)], "the standing session was asked");
  assert_eq!(
    settings::get(scratch.db(), &pending_key("agent-c")).await.unwrap(),
    Some(body["path"].as_str().unwrap().to_owned())
  );
}

#[tokio::test]
async fn a_session_whose_send_cannot_be_carried_hands_nothing_over() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  let session = Arc::new(
    StandInSession::new("agent-c@agent", "unused")
      .acting(writing_handoff(NOTE))
      .refusing("handoff to "),
  );
  let mut agent = owned_by(registration("agent-c", "Agent X", vec![ADDRESS], None), OWNERS_ACCOUNT);

  agent.row.insert("sessionScope".to_owned(), json!("agent"));
  front.standing.agency.registering(vec![agent]);
  front.standing.agency.carrying_on(session.clone());

  // What the receiver keeps of the session's answers stands in for the handoff it could not write.
  let transcript = "agent-c (room 1): the answer it gave";

  bmo_receiver::chat::cache::set_active_route(
    scratch.db(),
    "agent-c",
    &bmo_receiver::chat::cache::Route {
      transcript: Some(transcript.to_owned()),
      ..bmo_receiver::chat::cache::Route::default()
    },
  )
  .await
  .unwrap();

  let (status, _) = post(&front, "/handoffs/agent-c", json!({ "reason": "a program stood anew" })).await;

  assert_eq!(status, StatusCode::NO_CONTENT);
  assert!(session.prompts().is_empty(), "no handoff was written");
  assert_eq!(
    settings::get(scratch.db(), &bmo_receiver::chat::handoff::carried_key("agent-c"))
      .await
      .unwrap()
      .as_deref(),
    Some(transcript),
    "the fresh session's first send opens on the transcript instead"
  );
}

#[tokio::test]
async fn a_handoff_send_that_meets_the_session_in_a_send_waits_for_it_to_end() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  let session = Arc::new(
    StandInSession::new("agent-a@agent", "unused")
      .at_generation(3)
      .acting(writing_handoff(NOTE))
      .holding_the_first()
      .busy(),
  );
  let mut agent = registration(AGENT, "Agent A", vec![ADDRESS], None);

  agent.row.insert("sessionScope".to_owned(), json!("agent"));
  front.standing.agency.registering(vec![agent]);
  front.standing.agency.carrying_on(session.clone());

  // A send already stands working on the session, as the agency's own does while it asks for the handoff.
  let working = {
    let session = session.clone();

    tokio::spawn(async move {
      session
        .send(&SendAsk {
          session: "agent-a@agent".to_owned(),
          prompt: "a send already working".to_owned(),
          room: None,
          via: None,
          answers: vec![],
          began: None,
          round: None,
          files: vec![],
          key: None,
          handoff: false,
        })
        .await
    })
  };

  while !session.working() {
    tokio::time::sleep(Duration::from_millis(5)).await;
  }

  let asked = post(
    &front,
    "/handoffs/agent-a",
    json!({ "reason": "a fresh session replaces the one the agent had" }),
  );

  tokio::pin!(asked);
  assert!(
    tokio::time::timeout(Duration::from_millis(200), &mut asked).await.is_err(),
    "the asking waits for the send to end"
  );

  session.let_go();

  let (status, body) = asked.await;

  assert_eq!(status, StatusCode::OK, "{body}");
  assert_eq!(body["bytes"], NOTE.len());
  assert_eq!(std::fs::read_to_string(body["path"].as_str().unwrap()).unwrap(), NOTE);
  working.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_handoff_asked_again_within_the_span_does_not_reach_the_session_and_answers_the_one_kept() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  let session = Arc::new(
    StandInSession::new("agent-b@agent", "unused")
      .at_generation(3)
      .acting(writing_handoff(NOTE)),
  );
  let mut agent = owned_by(registration("agent-b", "Agent X", vec![ADDRESS], None), OWNERS_ACCOUNT);

  agent.row.insert("sessionScope".to_owned(), json!("agent"));
  front.standing.agency.registering(vec![agent]);
  front.standing.agency.carrying_on(session.clone());

  let (status, first) = post(&front, "/handoffs/agent-b", json!({ "reason": "a fresh session" })).await;

  assert_eq!(status, StatusCode::OK, "{first}");

  let asked = session.prompts().len();

  // The road's program exits after each answer and the agency asks again, and again: the session is asked once.
  for _ in 0..3 {
    let (status, again) = post(&front, "/handoffs/agent-b", json!({ "reason": "a fresh session" })).await;

    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again["path"], first["path"], "the one kept answers");
  }

  assert_eq!(session.prompts().len(), asked, "the standing session was asked once");
}

#[tokio::test]
async fn the_next_fresh_sessions_first_send_opens_on_the_kept_handoff_then_the_rooms_words() {
  const MISSED: &str = "words said while the handoff was under way";

  let scratch = Scratch::new().await;

  crate::integration::common::session::no_stages(scratch.db()).await;

  let data = tempfile::tempdir().unwrap();
  let chat = Arc::new(StandInChat::new("road-a").owners(OWNER));

  let standing = woken(unrun(scratch.db(), DataRoot::new(data.path()), vec![chat], deployment()));
  // The fresh session the agency opened: its state says it was never opened.
  let session = Arc::new(StandInSession::new("agent-a@agent", "Here."));
  let receiver = standing.receiver.clone();
  let timings = Timings {
    queue: Duration::from_millis(1),
    window: Some(Duration::from_secs(60)),
    look: Duration::from_millis(5),
    ..Timings::of_policy()
  };
  let runner = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings, AGENT);
  let mut agent = registration(AGENT, "Agent A", vec![ADDRESS], None);
  let kept = data.path().join("kept-handoff.md");

  agent.row.insert("sessionScope".to_owned(), json!("agent"));
  standing.agency.registering(vec![agent]);
  standing.agency.carrying_on(session.clone());
  receiver.hold_runner(Arc::new(runner.clone()));
  std::fs::write(&kept, NOTE).unwrap();
  settings::set(scratch.db(), &pending_key(AGENT), &kept.to_string_lossy()).await.unwrap();
  scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via")
         VALUES ($1, 5, $1, 'tester', 1760000000000, $2, 'road-a')"#,
      vec![OWNER.into(), MISSED.into()],
    )
    .await;

  let message = Inbound {
    chat_id: OWNER,
    message_id: 6,
    sender_id: Some(OWNER),
    sender_name: "tester".into(),
    sent_at: 1_760_000_000_100,
    text: "what is new".into(),
    image_path: None,
    image_state: None,
    transcript: None,
    voice_seconds: None,
    voice_state: None,
    reply_to_message_id: None,
    quoted_passage: None,
    via: "road-a".into(),
    mode: Some("bot-account".into()),
    via_reader: None,
    agents_own: None,
    reader_account: None,
    album: None,
  };

  receiver.message(&message, &Context::default(), owners_room()).await.unwrap();

  let waited = tokio::time::timeout(Duration::from_secs(20), async {
    while session.prompts().is_empty() || !runner.idle() || session.working() {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  })
  .await;

  assert!(waited.is_ok(), "the round never ended");

  let prompt = &session.prompts()[0];
  let note = prompt.find(NEW).unwrap_or_else(|| panic!("the handoff is not carried: {prompt}"));
  let missed = prompt
    .find(MISSED)
    .unwrap_or_else(|| panic!("the words said meanwhile are not carried: {prompt}"));

  assert!(note < missed, "the handoff, then the words: {prompt}");
  assert_eq!(
    settings::get(scratch.db(), &pending_key(AGENT)).await.unwrap(),
    None,
    "the handoff is taken once"
  );
}

// The first prompt of a fresh session with a note kept for it, its agency placing files as `node` says when the
// owner's words come and `then` once it has been asked; with it, the note's file and whether it is still kept.
async fn kept_note_opened(
  node: Node,
  then: Option<Node>,
  generation: i64,
) -> (String, String, Scratch, tempfile::TempDir) {
  let session = Arc::new(StandInSession::new("agent-a@agent", "Here.").at_generation(generation));
  let (scratch, data, standing, runner) = stood_handing(session.clone()).await;

  // A session past its first generation was answered on the one before.
  if generation > 0 {
    let answered = Some(generation as u64 - 1);

    generation::keep(scratch.db(), AGENT, "agent-a@agent", answered).await.unwrap();
  }

  let kept = data.path().join("kept-handoff.md");

  std::fs::write(&kept, NOTE).unwrap();
  settings::set(scratch.db(), &pending_key(AGENT), &kept.to_string_lossy()).await.unwrap();
  *standing.agency.node.lock().unwrap() = node;
  standing
    .receiver
    .message(&owner_said(1, "what is new"), &Context::default(), owners_room())
    .await
    .unwrap();

  if let Some(then) = then {
    until_that("the place is asked", || standing.agency.places_asked.load(Ordering::SeqCst) > 0).await;
    assert!(session.prompts().is_empty(), "no send goes out while the agency does not answer");
    *standing.agency.node.lock().unwrap() = then;
    standing
      .receiver
      .message(&owner_said(2, "and now"), &Context::default(), owners_room())
      .await
      .unwrap();
  }

  until_that("the round's end", || {
    !session.prompts().is_empty() && runner.idle() && !session.working()
  })
  .await;

  let first = session.prompts()[0].clone();

  (first, kept.display().to_string(), scratch, data)
}

#[tokio::test]
async fn a_kept_handoff_is_named_where_the_session_opens_it_or_not_at_all() {
  let node = tempfile::tempdir().unwrap();
  let there = node.path().join("handoffs").join("kept-handoff.md");

  let (first, kept, _scratch, _data) = kept_note_opened(Node::At(node.path().to_owned()), None, 0).await;

  assert!(first.contains(&format!("{NEW}{}", there.display())), "{first}");
  assert!(!first.contains(&kept), "{first}");
  assert_eq!(std::fs::read_to_string(&there).unwrap(), NOTE);

  for refusing in [Node::Refusing, Node::Failing] {
    let (first, kept, _scratch, _data) = kept_note_opened(refusing, None, 0).await;

    assert!(first.contains("]: new session, nothing recovered"), "{first}");
    assert!(!first.contains(&kept), "{first}");
  }

  // An agency that does not answer fails the round, and the note is kept for the next, of a session never opened
  // and of one in a generation the agency opened alike.
  for generation in [0, 2] {
    let (first, kept, scratch, _data) = kept_note_opened(Node::Down, Some(Node::Here), generation).await;

    assert!(first.contains(&format!("{NEW}{kept}")), "{generation}: {first}");
    assert_eq!(settings::get(scratch.db(), &pending_key(AGENT)).await.unwrap(), None);
  }
}

// A receiver whose default answerer keeps one session across its rooms, stood with documents, a chat service
// holding the owner's chat, the agent registered, the session given, and a runner ready for its rounds and
// taking the handoffs asked of it, as the service holds it. No round updates the room's situation note first, so
// a round's own send is the first it sends, and no stage follows it.
async fn stood_handing(
  session: Arc<StandInSession>,
) -> (Scratch, tempfile::TempDir, crate::integration::common::units::Standing, Runner) {
  let scratch = Scratch::new().await;

  crate::integration::common::session::no_stages(scratch.db()).await;

  let data = tempfile::tempdir().unwrap();
  let chat = Arc::new(StandInChat::new("road-a").owners(OWNER));

  let mut standing = woken(unrun(scratch.db(), DataRoot::new(data.path()), vec![chat], deployment()));

  standing.receiver = standing
    .receiver
    .with_situation_updates(false)
    .re_attaching_every(Duration::from_millis(1));

  let receiver = standing.receiver.clone();
  let runner = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings(), AGENT);
  let mut agent = registration(AGENT, "Agent A", vec![ADDRESS], None);

  agent.row.insert("sessionScope".to_owned(), json!("agent"));
  standing.agency.registering(vec![agent]);
  standing.agency.carrying_on(session.clone());
  receiver.hold_runner(Arc::new(runner.clone()));
  receiver.clone().hold_touching(Arc::new(runner.clone()));

  (scratch, data, standing, runner)
}

// Waits, bounded, until `holds` says so.
async fn until_that(what: &str, holds: impl Fn() -> bool) {
  let waited = tokio::time::timeout(Duration::from_secs(20), async {
    while !holds() {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  })
  .await;

  assert!(waited.is_ok(), "{what} never came");
}

// The agency's asking for the agent's handoff, sent to the receiver's routes apart from the test.
fn asked_handoff(
  standing: &crate::integration::common::units::Standing,
) -> tokio::task::JoinHandle<(StatusCode, serde_json::Value)> {
  let routes = routes(standing.receiver.clone(), TOKEN);

  tokio::spawn(async move {
    posted_to(
      routes,
      "/handoffs/agent-a",
      json!({ "reason": "a fresh session replaces the one the agent had" }),
    )
    .await
  })
}

#[tokio::test]
async fn a_handoff_asked_while_the_round_waits_on_the_agency_is_asked_without_waiting_for_the_round() {
  let session = Arc::new(
    StandInSession::new("agent-a@agent", "the answer")
      .holding_the_first()
      .acting(writing_handoff(NOTE)),
  );
  let (_scratch, _data, standing, runner) = stood_handing(session.clone()).await;

  standing
    .receiver
    .message(&worded(1, "what is new"), &Context::default(), owners_room())
    .await
    .unwrap();
  until_that("the round's send", || session.prompts().len() == 1 && session.working()).await;

  // The agency asks from the round's own send, which it holds until the asking is answered: the send stands
  // working for as long as the test holds it, so an asking that waited for the round would never be answered.
  let asked = tokio::time::timeout(Duration::from_secs(20), asked_handoff(&standing)).await;
  let (status, body) = asked.expect("the handoff waited for the round whose send waits on it").unwrap();

  assert_eq!(status, StatusCode::OK, "{body}");

  let prompts = session.prompts();

  assert_eq!(prompts.len(), 2, "the handoff was asked while the round's send stood: {prompts:#?}");
  assert!(
    handoff_path(&prompts[1]).is_some(),
    "the second send asked for the handoff: {prompts:#?}"
  );
  assert_eq!(body["bytes"], json!(NOTE.len()), "{body}");

  session.let_go();
  until_sends(&runner, &session, 2).await;
}

// A quiet round's asking in the owner's room, as a handoff's note asks one.
fn quiet_asking() -> (RoundAsking, Held) {
  let asking = RoundAsking {
    chat_id: OWNER,
    session: String::new(),
    prompt: "a note".to_owned(),
    via: None,
    answers: vec![],
    began: 0,
    context: vec![],
    standing: true,
    once: false,
    handoff: false,
    going: None,
  };
  let held = Held {
    lane: AGENT.to_owned(),
    chat_id: OWNER,
    session: None,
    account: None,
    context_tokens: None,
    replaced: vec![],
    last_consumed_id: None,
  };

  (asking, held)
}

fn carried_quietly(runner: &Runner) -> tokio::task::JoinHandle<()> {
  let conversations = runner.of(AGENT);

  tokio::spawn(async move {
    let (asking, held) = quiet_asking();

    conversations.carry_quietly(&asking, &held).await.unwrap();
  })
}

#[tokio::test]
async fn a_quiet_round_opened_as_a_round_ends_leaves_no_round_standing_behind_it() {
  let session = Arc::new(StandInSession::new("agent-a@agent", "the answer").holding_send(2));
  let (scratch, _data, standing, runner) = stood_handing(session.clone()).await;
  let held_back = scratch.db().begin().await.unwrap();

  held_back
    .execute_unprepared(r#"LOCK TABLE "instruction_rounds" IN EXCLUSIVE MODE"#)
    .await
    .unwrap();
  standing
    .receiver
    .message(&worded(1, "what is new"), &Context::default(), owners_room())
    .await
    .unwrap();
  waiting_on_lock(&scratch, "instruction_rounds").await;

  let quiet = carried_quietly(&runner);

  until_that("the quiet round's send", || session.prompts().len() == 2 && session.working()).await;
  assert!(runner.of(AGENT).in_quiet_round(OWNER));
  held_back.rollback().await.unwrap();
  until_that("the first round's end", || runner.of(AGENT).answering().is_none()).await;
  session.let_go();
  quiet.await.unwrap();

  assert!(!runner.of(AGENT).in_round(OWNER), "a round stands with nothing working");

  standing
    .receiver
    .message(&worded(2, "and now"), &Context::default(), owners_room())
    .await
    .unwrap();
  until_sends(&runner, &session, 3).await;
}

#[tokio::test]
async fn words_after_an_abandoned_quiet_round_open_a_round() {
  let session = Arc::new(StandInSession::new("agent-a@agent", "the answer").holding_send(1));
  let (_scratch, _data, standing, runner) = stood_handing(session.clone()).await;
  let quiet = carried_quietly(&runner);

  until_that("the quiet round's send", || session.working()).await;
  quiet.abort();
  assert!(quiet.await.unwrap_err().is_cancelled());

  standing
    .receiver
    .message(&worded(1, "what is new"), &Context::default(), owners_room())
    .await
    .unwrap();
  until_that("the message's send", || session.prompts().len() == 2).await;
}

#[tokio::test]
async fn an_asking_still_waiting_as_the_service_is_told_to_stop_is_answered_stopping() {
  let session = Arc::new(
    StandInSession::new("agent-a@agent", "unscripted")
      .holding_the_first()
      .acting(writing_handoff(NOTE)),
  );
  let (_scratch, _data, standing, _runner) = stood_handing(session.clone()).await;
  let asked = asked_handoff(&standing);

  // The handoff send stands working for as long as the test holds it, so the asking waits on it.
  until_that("the handoff send", || session.working()).await;
  standing.receiver.stop_told();

  let answered = tokio::time::timeout(Duration::from_secs(20), asked).await;
  let (status, body) = answered.expect("the asking outlasted the stop").unwrap();

  assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
  assert_eq!(body["code"], json!("stopping"), "{body}");
  session.let_go();
}

#[tokio::test]
async fn words_said_while_a_session_is_handed_off_are_the_fresh_sessions_first_sends_new_messages() {
  const MEANWHILE: &str = "words said while the handoff was asked";

  let session = Arc::new(
    StandInSession::new("agent-a@agent", "Here.")
      .holding_the_first()
      .busy()
      .acting(writing_handoff(NOTE)),
  );
  let (_scratch, _data, standing, runner) = stood_handing(session.clone()).await;
  let asked = asked_handoff(&standing);

  until_that("the handoff's send", || session.working()).await;
  standing
    .receiver
    .message(&worded(1, MEANWHILE), &Context::default(), owners_room())
    .await
    .unwrap();
  until_that("the words waiting for the agent's send", || {
    runner.of(AGENT).is_active(OWNER) && !runner.idle()
  })
  .await;
  session.let_go();

  let (status, body) = asked.await.unwrap();

  assert_eq!(status, StatusCode::OK, "{body}");
  until_sends(&runner, &session, 2).await;

  let first = &session.prompts()[1];
  let note = first.find(NEW).unwrap_or_else(|| panic!("the handoff is not carried: {first}"));
  let words = first.find(MEANWHILE).unwrap_or_else(|| panic!("the words are not carried: {first}"));

  assert!(note < words, "the handoff, then the words: {first}");
  assert!(first.contains("[message:1]"), "the send stands under the words: {first}");
  assert_eq!(session.refused(), 0, "the round waited behind the handoff");
}

#[tokio::test]
async fn words_a_failed_round_gave_back_go_to_the_fresh_sessions_first_send_once_the_handoff_ends() {
  const WAITING: &str = "words the old session never answered";

  let session = Arc::new(StandInSession::new("agent-a@agent", "Here.").acting(writing_handoff(NOTE)));
  let (_scratch, _data, standing, runner) = stood_handing(session.clone()).await;

  // The program dies under the round the words open, so the round fails and gives them back.
  session.end_as(Some(json!({ "outcome": "failed", "reason": "the program died" })));
  standing
    .receiver
    .message(&worded(1, WAITING), &Context::default(), owners_room())
    .await
    .unwrap();
  until_that("the failed round's end", || {
    session.prompts().len() == 1 && !runner.of(AGENT).is_active(OWNER) && runner.idle()
  })
  .await;
  session.end_as(None);

  let (status, body) = asked_handoff(&standing).await.unwrap();

  assert_eq!(status, StatusCode::OK, "{body}");
  until_sends(&runner, &session, 3).await;

  let first = &session.prompts()[2];
  let note = first.find(NEW).unwrap_or_else(|| panic!("the handoff is not carried: {first}"));
  let words = first.find(WAITING).unwrap_or_else(|| panic!("the words are not carried: {first}"));

  assert!(note < words, "the handoff, then the words: {first}");
  assert!(first.contains("[message:1]"), "the send stands under the words: {first}");
}

#[tokio::test]
async fn a_round_refused_because_the_session_is_in_another_send_waits_for_it_and_counts_no_failure() {
  const WORDS: &str = "words that meet the session working";

  let session = Arc::new(StandInSession::new("agent-a@agent", "Here.").holding_the_first().busy());
  let (_scratch, _data, standing, runner) = stood_handing(session.clone()).await;

  // A send the receiver did not send holds the session, as the agency's own does.
  let working = {
    let session = session.clone();

    tokio::spawn(async move {
      session
        .send(&SendAsk {
          session: "agent-a@agent".to_owned(),
          prompt: "a send of the agency's own".to_owned(),
          room: None,
          via: None,
          answers: vec![],
          began: None,
          round: None,
          files: vec![],
          key: None,
          handoff: false,
        })
        .await
    })
  };

  until_that("the other send", || session.working()).await;
  standing
    .receiver
    .message(&worded(1, WORDS), &Context::default(), owners_room())
    .await
    .unwrap();
  until_that("the round's send refused", || session.refused() > 0).await;
  session.let_go();
  working.await.unwrap().unwrap();
  until_sends(&runner, &session, 2).await;

  let sent = &session.prompts()[1];

  assert!(sent.contains(WORDS), "the round sent again once the other send ended: {sent}");
  assert!(sent.contains("[message:1]"), "{sent}");
}

#[tokio::test]
async fn a_supervisor_no_handoff_was_asked_for_keeps_the_session_its_next_send_resumes() {
  let session = Arc::new(StandInSession::new("agent-a@standing", "Here."));
  let (scratch, _data, standing, runner) = stood_handing(session.clone()).await;
  let receiver = standing.receiver.clone();

  receiver
    .message(&worded(1, "the first words"), &Context::default(), owners_room())
    .await
    .unwrap();
  until_sends(&runner, &session, 1).await;
  receiver
    .message(&worded(2, "the next words"), &Context::default(), owners_room())
    .await
    .unwrap();
  until_sends(&runner, &session, 2).await;

  assert_eq!(standing.agency.ended(), Vec::<String>::new(), "the session was not replaced");
  assert!(
    session.sends.lock().unwrap().iter().all(|send| send.session == "agent-a@standing"),
    "every send went on the standing session"
  );
  assert_eq!(
    settings::get(scratch.db(), &pending_key(AGENT)).await.unwrap(),
    None,
    "no handoff was asked for or kept"
  );
}

// A replacement of the agent's one session owed, with the owner's word to start it afresh.
async fn owing(scratch: &Scratch) {
  owe_replacement(scratch.db(), AGENT, SessionReason::Prefix).await.unwrap();
  force_reset(scratch.db(), AGENT, SessionReason::Asked).await.unwrap();
}

// How many lines of a session handed over the owner's room keeps.
async fn handover_lines(scratch: &Scratch) -> usize {
  let sql = format!(r#"SELECT "line" FROM "messages" WHERE "chat_id" = {OWNER} AND "kind" = 'fixed-line'"#);

  scratch
    .texts(&sql)
    .await
    .iter()
    .filter(|line| line.contains("session-handed-over"))
    .count()
}

async fn assert_nothing_owed(scratch: &Scratch) {
  assert_eq!(owed_replacement(scratch.db(), AGENT).await.unwrap(), None);
  assert_eq!(settings::get(scratch.db(), &force_key(AGENT)).await.unwrap(), None);
}

#[tokio::test]
async fn the_agencys_asking_stands_in_for_the_replacement_the_receiver_owes() {
  let session = Arc::new(StandInSession::new("agent-a@agent", "unused").acting(writing_handoff(NOTE)));
  let (scratch, _data, standing, runner) = stood_handing(session.clone()).await;
  let route = Route {
    session: Some("agent-a@agent".to_owned()),
    ..Route::default()
  };

  set_active_route(scratch.db(), AGENT, &route).await.unwrap();
  owing(&scratch).await;

  let (status, body) = asked_handoff(&standing).await.unwrap();

  assert_eq!(status, StatusCode::OK, "{body}");
  assert!(!runner.settle_owed(&standing.receiver, AGENT).await, "nothing is left to replace");
  assert_eq!(session.prompts().len(), 1, "one handoff: {:#?}", session.prompts());
  assert_eq!(handover_lines(&scratch).await, 1, "one line in the room");
  assert_nothing_owed(&scratch).await;
}

#[tokio::test]
async fn a_handover_the_agency_only_tells_settles_the_replacement_owed() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  front
    .standing
    .agency
    .registering(vec![registration(AGENT, "Agent A", vec![ADDRESS], None)]);
  owing(&scratch).await;

  let (status, body) =
    post(&front, "/handoffs/agent-a", json!({ "reason": "a fresh session", "ask": false })).await;

  assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
  assert_nothing_owed(&scratch).await;
}

#[tokio::test]
async fn a_fresh_session_holding_its_handoff_is_sent_nothing_and_its_next_words_open_on_it() {
  let session = Arc::new(StandInSession::new("agent-a@agent", "the answer").acting(writing_handoff(NOTE)));
  let (scratch, _data, standing, runner) = stood_handing(session.clone()).await;
  let asked = |body: serde_json::Value| {
    posted_to(routes(standing.receiver.clone(), TOKEN), "/handoffs/agent-a", body)
  };
  let (status, first) = asked(json!({ "reason": "a fresh session" })).await;

  assert_eq!(status, StatusCode::OK, "{first}");

  // Past the span of the first asking, an asking answered by what is kept starts no span of its own.
  let last = format!("{AGENT}_last_handoff");

  settings::set(scratch.db(), &last, r#"{"at":0,"times":1}"#).await.unwrap();

  let (status, again) = asked(json!({ "reason": "the road moved", "cause": "road" })).await;

  assert_eq!(status, StatusCode::OK, "{again}");
  assert_eq!(again["path"], first["path"]);
  assert_eq!(handover_lines(&scratch).await, 1, "no line for a replacement nobody asked for");
  assert_eq!(
    settings::get(scratch.db(), &last).await.unwrap().as_deref(),
    Some(r#"{"at":0,"times":1}"#)
  );

  let (status, _) = asked(json!({ "reason": "a reset", "cause": "reset" })).await;

  assert_eq!(status, StatusCode::OK);
  assert_eq!(handover_lines(&scratch).await, 2, "a person's asking is told");
  assert_eq!(
    session.prompts().len(),
    1,
    "only the first asking sent anything: {:#?}",
    session.prompts()
  );

  standing
    .receiver
    .message(&worded(1, "what is new"), &Context::default(), owners_room())
    .await
    .unwrap();
  until_sends(&runner, &session, 2).await;

  let prompts = session.prompts();

  assert!(prompts[1].contains(NEW), "the next words open on the handoff: {}", prompts[1]);
}

#[tokio::test]
async fn a_replacement_owed_by_a_session_whose_handoff_is_kept_ends_and_asks_nothing() {
  let session = Arc::new(StandInSession::new("agent-a@agent", "unused").acting(writing_handoff(NOTE)));
  let (scratch, data, standing, runner) = stood_handing(session.clone()).await;
  let kept = data.path().join("kept-handoff.md");
  let route = Route {
    session: Some("agent-a@agent".to_owned()),
    ..Route::default()
  };

  std::fs::write(&kept, NOTE).unwrap();

  let note = Note::Handed(handoff::Handoff {
    path: kept,
    text: NOTE.to_owned(),
  });

  handoff::keep_pending(&standing.receiver, AGENT, &note).await;
  set_active_route(scratch.db(), AGENT, &route).await.unwrap();
  owe_replacement(scratch.db(), AGENT, SessionReason::Prefix).await.unwrap();

  assert!(runner.settle_owed(&standing.receiver, AGENT).await);
  assert!(session.prompts().is_empty(), "{:#?}", session.prompts());
  assert!(standing.agency.ended().is_empty());
  assert_eq!(handover_lines(&scratch).await, 0);
  assert_nothing_owed(&scratch).await;
  assert!(
    settings::get(scratch.db(), &pending_key(AGENT)).await.unwrap().is_some(),
    "the handoff waits"
  );
}

#[tokio::test]
async fn a_session_the_agency_opened_with_no_handoff_is_asked_for_none_and_a_clean_asking_only_marks_it() {
  let session = Arc::new(StandInSession::new("agent-a@agent", "unused").acting(writing_handoff(NOTE)));
  let (scratch, _data, standing, _runner) = stood_handing(session.clone()).await;
  let routes = || routes(standing.receiver.clone(), TOKEN);

  session.handoff_lost(true);
  session.unopened(true);

  let (status, _) = posted_to(routes(), "/handoffs/agent-a", json!({ "reason": "a fresh session" })).await;

  assert_eq!(status, StatusCode::NO_CONTENT);

  // What was kept before is let go by a clean asking, which sends nothing either.
  settings::set(scratch.db(), &carried_key(AGENT), "agent-a (room 1): an old answer")
    .await
    .unwrap();
  settings::set(scratch.db(), &lost_key(AGENT), "lost").await.unwrap();

  let (status, _) =
    posted_to(routes(), "/handoffs/agent-a", json!({ "reason": "start clean", "clean": true })).await;

  assert_eq!(status, StatusCode::NO_CONTENT);
  assert!(session.prompts().is_empty(), "{:#?}", session.prompts());
  assert!(settings::get(scratch.db(), &clean_key(AGENT, None)).await.unwrap().is_some());
  assert_eq!(settings::get(scratch.db(), &carried_key(AGENT)).await.unwrap(), None);
  assert_eq!(settings::get(scratch.db(), &lost_key(AGENT)).await.unwrap(), None);
}

#[tokio::test]
async fn a_cooled_session_the_agency_would_skip_is_still_asked_for_a_handover_a_person_wants() {
  let session = Arc::new(StandInSession::new("agent-a@agent", "unused").acting(writing_handoff(NOTE)));
  let (scratch, _data, standing, runner) = stood_handing(session.clone()).await;
  let route = Route {
    session: Some("agent-a@agent".to_owned()),
    ..Route::default()
  };

  session.handoff_lost(true);
  session.handoff_skipped(true);
  set_active_route(scratch.db(), AGENT, &route).await.unwrap();
  owe_replacement(scratch.db(), AGENT, SessionReason::Asked).await.unwrap();

  assert!(runner.settle_owed(&standing.receiver, AGENT).await);
  assert_eq!(session.prompts().len(), 1, "it is asked: {:#?}", session.prompts());
  assert_eq!(standing.agency.ended(), ["agent-a@agent"]);
}

#[tokio::test]
async fn a_handoff_kept_while_a_send_was_out_does_not_stand_for_the_work_that_send_did() {
  let session = Arc::new(
    StandInSession::new("agent-a@agent", "the answer")
      .acting(writing_handoff(NOTE))
      .holding_send(1),
  );
  let (scratch, _data, standing, runner) = stood_handing(session.clone()).await;

  standing
    .receiver
    .message(&worded(1, "what is new"), &Context::default(), owners_room())
    .await
    .unwrap();
  until_that("the round's send", || session.working()).await;

  let (status, body) = asked_handoff(&standing).await.unwrap();

  assert_eq!(status, StatusCode::OK, "{body}");
  session.let_go();
  until_sends(&runner, &session, 2).await;

  let last = format!("{AGENT}_last_handoff");

  settings::set(scratch.db(), &last, r#"{"at":0,"times":1}"#).await.unwrap();

  let (status, body) = asked_handoff(&standing).await.unwrap();

  assert_eq!(status, StatusCode::OK, "{body}");
  assert_eq!(session.prompts().len(), 3, "the used session is asked again: {:#?}", session.prompts());
}

#[tokio::test]
async fn a_session_cut_at_its_work_is_asked_for_its_handoff_though_one_was_kept() {
  let session = Arc::new(
    StandInSession::new("agent-a@agent", "unused")
      .acting(writing_handoff(NOTE))
      .holding_send(1)
      .breaking("what is new"),
  );
  let (scratch, _data, standing, runner) = stood_handing(session.clone()).await;

  standing
    .receiver
    .message(&worded(1, "what is new"), &Context::default(), owners_room())
    .await
    .unwrap();
  until_that("the round's send", || session.working()).await;

  let (status, body) = asked_handoff(&standing).await.unwrap();

  assert_eq!(status, StatusCode::OK, "{body}");
  session.let_go();
  until_sends(&runner, &session, 2).await;

  let asked = session.prompts().len();

  settings::set(scratch.db(), &format!("{AGENT}_last_handoff"), r#"{"at":0,"times":1}"#)
    .await
    .unwrap();

  let (status, body) = asked_handoff(&standing).await.unwrap();

  assert_eq!(status, StatusCode::OK, "{body}");
  assert_eq!(session.prompts().len(), asked + 1, "{:#?}", session.prompts());
}

// A say the agent's session asks into a room, as the send of it that began at `began` asks.
async fn say_from(
  receiver: &bmo_receiver::receiver::Receiver,
  room: i64,
  send: &SendAsk,
  began: Option<i64>,
) -> serde_json::Value {
  let asker = Asker {
    room: Some(room),
    via: Some("road-a".to_owned()),
    agent_name: Some(AGENT.to_owned()),
    by: Some(format!("chat:{OWNER}")),
    session: Some(send.session.clone()),
    began,
    ..Asker::default()
  };
  let act = Act::Say(SayInput {
    chat: None,
    via: None,
    text: "words of the closing send".to_owned(),
    reply: false,
    reply_to: None,
    as_is: vec![],
    about: None,
    urgent: false,
  });
  let asked = serde_json::to_value(Asked { asker, act }).unwrap();
  let (status, body) = posted_to(routes(receiver.clone(), TOKEN), "/sends", asked).await;

  assert_eq!(status, StatusCode::OK, "{body}");

  body
}

// The closing send the session stands working in.
async fn held_closing(session: &StandInSession) -> SendAsk {
  until_that("the closing send", || session.working()).await;

  let send = session.sends.lock().unwrap().last().unwrap().clone();

  assert!(send.handoff, "{}", send.prompt);

  send
}

fn closing_stop(room: i64) -> serde_json::Value {
  let stop = SendRefusal::Closing {
    agent: AGENT.to_owned(),
    room,
  };

  json!([stop.to_string()])
}

async fn orders(scratch: &Scratch) -> i64 {
  scratch.count(r#"SELECT COUNT(*) FROM "instructions""#, vec![]).await
}

async fn said_lines(scratch: &Scratch) -> i64 {
  let sql = r#"SELECT COUNT(*) FROM "messages" WHERE "text" = 'words of the closing send'"#;

  scratch.count(sql, vec![]).await
}

#[tokio::test]
async fn a_closing_send_says_nothing_into_its_idle_room_and_nothing_else_is_refused_for_it() {
  const ELSEWHERE: i64 = -77;

  let session = Arc::new(StandInSession::new("agent-a@agent", "unused").holding_the_first());
  let (scratch, _data, standing, _runner) = stood_handing(session.clone()).await;
  let receiver = standing.receiver.clone();
  let closing = tokio::spawn({
    let receiver = receiver.clone();

    async move { handoff::close_clean(&receiver, AGENT, "agent-a@agent", OWNER).await }
  });
  let send = held_closing(&session).await;
  let before = orders(&scratch).await;
  let said = say_from(&receiver, OWNER, &send, send.began).await;

  assert_eq!(said["lines"], closing_stop(OWNER), "{said}");
  assert_eq!(said["stopped"], "closing", "{said}");
  assert_eq!(orders(&scratch).await, before, "no order is queued from it");
  assert_eq!(said_lines(&scratch).await, 0);

  let elsewhere = say_from(&receiver, ELSEWHERE, &send, send.began).await;

  assert_ne!(elsewhere["stopped"], "closing", "{elsewhere}");

  let another = say_from(&receiver, OWNER, &send, send.began.map(|began| began + 1)).await;

  assert_ne!(another["stopped"], "closing", "{another}");

  session.let_go();
  closing.await.unwrap();
}

#[tokio::test]
async fn a_closing_send_says_nothing_into_a_room_a_persons_round_holds() {
  // Named after a room of the agent's, so it is a session of its main lane and the say is its own round's.
  const HELD: &str = "agent-a@42";

  let session =
    Arc::new(StandInSession::new(HELD, "Here.").holding_the_first().acting(writing_handoff(NOTE)));
  let (scratch, _data, standing, runner) = stood_handing(session.clone()).await;
  let receiver = standing.receiver.clone();
  let route = Route {
    session: Some(HELD.to_owned()),
    ..Route::default()
  };

  set_active_route(scratch.db(), AGENT, &route).await.unwrap();
  // A reason the round cannot send under, so it replaces the session before its own send.
  force_reset(scratch.db(), AGENT, SessionReason::DowngradeForced).await.unwrap();
  receiver
    .message(&worded(1, "a person's words"), &Context::default(), owners_room())
    .await
    .unwrap();

  let send = held_closing(&session).await;

  assert!(runner.of(AGENT).is_active(OWNER), "the person's round holds the room");

  let said = say_from(&receiver, OWNER, &send, send.began).await;

  assert_eq!(said["lines"], closing_stop(OWNER), "{said}");
  assert_eq!(said["stopped"], "closing", "{said}");
  assert_eq!(said_lines(&scratch).await, 0);

  session.let_go();
  until_sends(&runner, &session, 2).await;
}

const HALF: &str = "what the closing session was";
const SESSION: &str = "agent-a@agent";

// A receiver whose closing sends a served agency carries, its sessions opening files as `node` says.
async fn restartable(node: Node, span: Duration) -> (Scratch, tempfile::TempDir, ServedAgency, Receiver) {
  let session = Arc::new(StandInSession::new(SESSION, "unused"));
  let (scratch, data, standing, _runner) = stood_handing(session).await;
  let served = ServedAgency::start().await;

  *standing.agency.node.lock().unwrap() = node;
  standing.agency.carried_through(Arc::new(served.port()));

  let receiver = standing.receiver.clone().closing_within(span);

  (scratch, data, served, receiver)
}

// The handoff asked apart from the test.
fn asking(receiver: &Receiver) -> tokio::task::JoinHandle<Option<handoff::Handoff>> {
  let receiver = receiver.clone();

  tokio::spawn(async move { handoff::ask(&receiver, AGENT, SESSION, OWNER).await })
}

// The file the closing send's instruction names, once the send has reached the agency.
async fn told_to_write(served: &ServedAgency) -> String {
  until_that("the closing send", || !served.runs().is_empty()).await;

  handoff_path(served.sends()[0]["prompt"].as_str().unwrap()).unwrap()
}

// The agency stopped and started again, the send made again under its key once it stands.
async fn restarted(served: &ServedAgency) {
  let sends = served.sends().len();

  served.stop().await;
  served.restart().await;
  until_that("the send made again", || served.sends().len() > sends).await;
}

fn keys(served: &ServedAgency) -> Vec<String> {
  served.sends().iter().map(|send| send["key"].as_str().unwrap().to_owned()).collect()
}

#[tokio::test]
async fn a_note_half_written_as_the_agency_restarts_is_taken_whole_once_its_run_ends() {
  let node = tempfile::tempdir().unwrap();

  for node in [Node::Here, Node::At(node.path().to_owned())] {
    let (_scratch, _data, served, receiver) = restartable(node, Duration::from_secs(60)).await;
    let asked = asking(&receiver);
    let path = told_to_write(&served).await;

    std::fs::write(&path, HALF).unwrap();
    restarted(&served).await;
    assert!(!asked.is_finished(), "half a note is not taken");
    std::fs::write(&path, NOTE).unwrap();
    served.end(1, "written");

    let handed = asked.await.unwrap().expect("the whole note is taken");

    assert_eq!(handed.text, NOTE);
    assert_eq!(served.runs(), [1], "the session is asked once");

    let keys = keys(&served);

    assert!(keys.iter().all(|key| *key == keys[0]), "{keys:?}");
  }
}

#[tokio::test]
async fn a_cut_send_not_ended_within_the_span_is_stopped_and_its_file_left() {
  let node = tempfile::tempdir().unwrap();

  for node in [Node::Here, Node::At(node.path().to_owned())] {
    let (_scratch, _data, served, receiver) = restartable(node, Duration::from_millis(500)).await;
    let asked = asking(&receiver);
    let path = told_to_write(&served).await;

    std::fs::write(&path, HALF).unwrap();
    restarted(&served).await;

    assert_eq!(asked.await.unwrap(), None);
    assert_eq!(served.interrupted(), keys(&served)[..1]);
  }
}

#[tokio::test]
async fn a_closing_send_answered_503_is_made_again_under_its_key() {
  let (_scratch, _data, served, receiver) = restartable(Node::Here, Duration::from_secs(60)).await;

  served.unready_once();

  let asked = asking(&receiver);

  until_that("the send made again", || served.sends().len() > 1).await;
  std::fs::write(told_to_write(&served).await, NOTE).unwrap();
  served.end(1, "written");

  assert_eq!(asked.await.unwrap().expect("the note is taken").text, NOTE);

  let keys = keys(&served);

  assert_eq!(keys[0], keys[1]);
}

#[tokio::test]
async fn what_a_run_that_failed_wrote_is_not_handed_over() {
  let node = tempfile::tempdir().unwrap();

  for node in [Node::Here, Node::At(node.path().to_owned())] {
    let (_scratch, _data, served, receiver) = restartable(node, Duration::from_secs(60)).await;
    let asked = asking(&receiver);
    let path = told_to_write(&served).await;

    std::fs::write(&path, HALF).unwrap();
    served.fail(1, "the program died");

    assert_eq!(asked.await.unwrap(), None);
  }
}

// The agency's request goes with the agency: the asking goes on, and the one the next agency makes waits in line.
#[tokio::test]
async fn a_handoff_whose_request_is_dropped_is_kept_for_the_asking_made_next() {
  let session = Arc::new(StandInSession::new(SESSION, "unused"));
  let (scratch, _data, standing, _runner) = stood_handing(session).await;
  let served = ServedAgency::start().await;

  standing.agency.carried_through(Arc::new(served.port()));

  let first = asked_handoff(&standing);
  let path = told_to_write(&served).await;

  first.abort();
  restarted(&served).await;
  // Asked again past the policy's span, the first asking's own end still answers it.
  let key = format!("{AGENT}_last_handoff");

  settings::set(scratch.db(), &key, r#"{"at":1,"times":1}"#).await.unwrap();

  let second = asked_handoff(&standing);

  std::fs::write(&path, NOTE).unwrap();
  served.end(1, "written");

  let (status, body) = second.await.unwrap();

  assert_eq!((status, &body["path"]), (StatusCode::OK, &json!(path)), "{body}");
  assert_eq!(served.runs(), [1], "the session is asked once");
  assert_eq!(settings::get(scratch.db(), &pending_key(AGENT)).await.unwrap(), Some(path));
}
