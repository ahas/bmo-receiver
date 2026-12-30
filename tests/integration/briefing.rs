//! The voice briefing (docs/voiced-notices.md, 「The voice briefing」; docs/api.md, 「The voice briefing」): its two
//! switches moved one at a time and the whole one told to the owner, each account's choice of how it reads, every summary the engine holds stopped once the
//! whole one is off and none of them played after while a person's reading goes on, a line's full reading made from
//! the line's own words once and then answered as it stands, with the switch off as on, its refusals, and a notice
//! turn of the owner's chat whose line's opening is handed to the voice engine, a line the service itself put in
//! the room counting as nobody speaking, while a round somebody spoke in, or one with the switch off, is not.

use receiver_policy::roads::ROADS;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use sha2::{Digest, Sha256};

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::StatusCode;
use bmo_chat_client::{ChatSend, FileBody};
use bmo_receiver::chat::around::Around;
use bmo_receiver::chat::briefing::{
  SWITCH, Unread, choose_whole, cut, line_opening, make_ahead, reading, speak_summary, spoken_words,
};
use bmo_receiver::chat::conversation::Timings;
use bmo_receiver::chat::live::{Spans, Talk};
use bmo_receiver::chat::runner::Runner;
use bmo_receiver::chat::spoken::tell_agent;
use bmo_receiver::chat::talk_lane;
use bmo_receiver::chat::talk_lane::Next;
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::now_ms;
use bmo_receiver::receiver::{Context, Inbound};
use bmo_receiver::roads::providers::{self, SaidBy};
use bmo_receiver::routes::routes;
use receiver_codes::{SendRefusal, VoiceRefusal};
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::fill_marks;
use receiver_ports::speech::{BriefingAlert, NewBriefing};
use room_calls::sends::{
  Act, Alert, AlertMark, Asked, Asker, BriefInput, BriefKind, FileInput, FileToSend, SayInput, SpeakInput,
  VoiceInput,
};
use serde_json::{Value, json};
use tempfile::tempdir;
use tower::ServiceExt;

use crate::integration::common::Scratch;
use crate::integration::common::helpers::{keeping_no_files, owner_said, owners_room, until};
use crate::integration::common::queue::{Front, get, post, put, stood};
use crate::integration::common::session::StandInSession;
use crate::integration::common::units::{
  ADDRESS, AGENT, OWNER, OWNERS_ACCOUNT, StandInChat, Standing, deployment, registration, stand_in_sound,
  unrun, woken,
};

const VOICE: &str = "voice-a";
const ROOM: i64 = -500;

fn voiced(voice: Option<&str>) -> receiver_ports::agency::Agent {
  let mut agent = registration(AGENT, "Agent A", vec![ADDRESS], None);

  if let Some(voice) = voice {
    agent.row.insert("voice".to_owned(), json!(voice));
  }

  agent
}

#[tokio::test]
async fn an_account_reads_summaries_until_it_chooses_otherwise_and_its_choice_is_its_own() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let mine = "/accounts/7/voice-briefing";
  let theirs = "/accounts/8/voice-briefing";
  let summary = json!({ "reading": "summary" });
  let whole = json!({ "reading": "whole" });

  assert_eq!(get(&front, mine).await, (StatusCode::OK, summary.clone()));
  assert_eq!(put(&front, mine, whole.clone()).await, (StatusCode::OK, whole.clone()));
  assert_eq!(get(&front, mine).await.1, whole);
  assert_eq!(get(&front, theirs).await.1, summary);

  for refused in [json!({}), json!({ "reading": "full" }), json!({ "reading": true })] {
    let (status, body) = put(&front, mine, refused.clone()).await;

    assert_eq!(
      (status, body["code"].as_str()),
      (StatusCode::BAD_REQUEST, Some("bad-request")),
      "{refused}"
    );
  }

  assert_eq!(get(&front, mine).await.1, whole, "a refused value moves nothing");
  assert_eq!(put(&front, mine, summary.clone()).await.1, summary);
  assert_eq!(get(&front, mine).await.1, summary);
}

#[tokio::test]
async fn the_switches_move_one_at_a_time_and_only_the_whole_ones_move_is_told_to_the_owner() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let (status, both) = get(&front, "/voice-briefing").await;

  assert_eq!(status, StatusCode::OK);
  assert_eq!(
    both,
    json!({ "on": true, "autoplay": true, "devicesOffAt": null }),
    "a missing row reads as on, and the briefing was never switched off"
  );

  for refused in [json!({}), json!({ "on": false, "autoplay": false }), json!({ "on": "off" })] {
    let (status, body) = put(&front, "/voice-briefing", refused.clone()).await;

    assert_eq!(
      (status, body["code"].as_str()),
      (StatusCode::BAD_REQUEST, Some("one-switch")),
      "{refused}"
    );
  }

  let before = now_ms();
  let (_, both) = put(&front, "/voice-briefing", json!({ "on": false })).await;
  let off_at = both["devicesOffAt"].as_i64().expect("the time of the switch off");

  assert!((before..=now_ms()).contains(&off_at), "{off_at}");
  assert_eq!(both, json!({ "on": false, "autoplay": true, "devicesOffAt": off_at }));

  // An earlier time kept, so a second off is seen to move it without waiting on the clock.
  scratch
    .run(r#"UPDATE "settings" SET "value" = '1' WHERE "key" = 'voice_briefing_off_at'"#, vec![])
    .await;

  let (_, both) = put(&front, "/voice-briefing", json!({ "on": false })).await;
  let off_at = both["devicesOffAt"].as_i64().expect("the time of the switch off");

  assert!(off_at >= before, "every switch off keeps its own time: {off_at}");

  put(&front, "/voice-briefing", json!({ "on": true })).await;
  put(&front, "/voice-briefing", json!({ "on": true })).await;

  let (_, both) = put(&front, "/voice-briefing", json!({ "autoplay": false })).await;

  assert_eq!(both, json!({ "on": true, "autoplay": false, "devicesOffAt": off_at }));

  let told = scratch
    .texts(
      r#"SELECT "kind" || ' ' || "chat_id" FROM "instructions" WHERE "delivered_at" IS NULL ORDER BY "id""#,
    )
    .await;

  assert_eq!(
    told,
    [format!("voice-briefing {OWNER}")],
    "flipped twice, one line, and autoplay says nothing"
  );

  let text = scratch
    .texts(r#"SELECT "text" FROM "instructions" WHERE "let_go" IS NULL ORDER BY "id""#)
    .await;

  assert!(
    text[0].contains("switched the voice briefing on"),
    "the line is about where it ended: {}",
    text[0]
  );
}

#[tokio::test]
async fn a_stop_the_engine_did_not_take_is_asked_again_and_every_write_of_off_asks_one() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let voice = front.standing.voice.clone();

  *voice.failing_stops.lock().unwrap() = 2;

  let (status, both) = put(&front, "/voice-briefing", json!({ "on": false })).await;

  assert_eq!((status, both["on"].as_bool()), (StatusCode::OK, Some(false)));
  until("the stop taken", || voice.stops().last() == Some(&true)).await;
  assert_eq!(voice.stops(), [false, false, true], "a failed stop is asked again until it is taken");

  put(&front, "/voice-briefing", json!({ "on": false })).await;
  until("a write of off where it stood stopping", || voice.stops().len() == 4).await;
}

#[tokio::test]
async fn switching_the_whole_briefing_off_stops_every_summary_even_one_just_taken_and_leaves_a_persons_reading_running()
 {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let receiver = front.standing.receiver.clone();
  let voice = front.standing.voice.clone();
  let summarise = |message: i64| {
    let receiver = receiver.clone();

    async move { speak_summary(&receiver, AGENT, ROOM, message, "The backup finished.", None).await }
  };

  front.standing.agency.registering(vec![voiced(Some(VOICE))]);

  for message in [11, 12] {
    line(&scratch, message, Some(AGENT), "Agent A").await;
  }

  // Briefings 1 and 2 are summaries, one waiting and one speaking; 3 and 4 are readings a person asked for, likewise.
  for (message, handed) in [(11, 1), (12, 2)] {
    summarise(message).await;
    until("the summary handed over", || voice.briefed().len() == handed).await;
  }

  launch(&front, 11, 3).await;
  launch(&front, 12, 4).await;

  for speaking in [2, 4] {
    voice.states.lock().unwrap().insert(speaking, "speaking".to_owned());
  }

  // The fifth, a summary, is handed over while the switch stands on, and the engine takes it only once it is off.
  let held = voice.taking.write().await;
  let just_taken = tokio::spawn(summarise(13));

  until("the summary of line 13 handed over", || voice.handed.load(Ordering::SeqCst) == 5).await;

  let (status, _) = put(&front, "/voice-briefing", json!({ "on": false })).await;

  assert_eq!(status, StatusCode::OK);
  until("the stop taken", || voice.stops() == [true]).await;
  drop(held);
  just_taken.await.unwrap();
  until("the summary taken as the switch moved stopped", || voice.state_of(5) == "stopped").await;
  assert_eq!(voice.stops(), [true, true], "taken after the off, it was stopped by a stop of its own");
  assert_eq!(
    (1..=5).map(|id| voice.state_of(id)).collect::<Vec<_>>(),
    ["stopped", "stopped", "waiting", "speaking", "stopped"],
    "every summary is stopped, and the readings a person asked for go on"
  );

  summarise(14).await;
  put(&front, "/voice-briefing", json!({ "on": true })).await;

  assert_eq!(
    (voice.handed.load(Ordering::SeqCst), voice.stops().len()),
    (5, 2),
    "no summary is handed over while it is off, and switching it on hands the engine nothing"
  );
  assert!(
    [1, 2, 5].iter().all(|id| voice.state_of(*id) == "stopped"),
    "no stopped briefing is ever taken up again"
  );
}

// A line's full reading asked for: made from the line's own words within the call, the engine now holding
// `briefings`.
async fn launch(front: &Front, message: i64, briefings: usize) {
  let (status, body) = post(front, &format!("/rooms/{ROOM}/messages/{message}/reading"), json!({})).await;

  assert_eq!(
    (status, body["state"].as_str(), body["briefingId"].as_i64()),
    (StatusCode::OK, Some("making"), Some(briefings as i64)),
    "{body}"
  );
  assert_eq!(front.standing.voice.briefed().len(), briefings);
}

#[tokio::test]
async fn a_briefing_line_goes_to_every_administrators_private_room() {
  let scratch = Scratch::new().await;
  let data = tempdir().unwrap();
  let standing = unrun(scratch.db(), DataRoot::new(data.path()), vec![], deployment());

  standing.agency.registering(vec![voiced(Some(VOICE))]);
  bmo_receiver::chat::briefing::set(&standing.receiver, bmo_receiver::chat::briefing::SWITCH, false)
    .await
    .unwrap();

  assert_eq!(
    scratch
      .texts(
        r#"SELECT "kind" || ' ' || "chat_id" FROM "instructions" WHERE "let_go" IS NULL ORDER BY "id""#
      )
      .await,
    [format!("voice-briefing {OWNER}")],
    "the switch line stands in the owner's private room"
  );
}

async fn line(scratch: &Scratch, message_id: i64, agent: Option<&str>, sender: &str) {
  scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via", "agent_name")
         VALUES ($1, $2, 7, $4, 1760000000000, '- The backup finished. Nothing else changed.', 'road-a', $3)"#,
      vec![ROOM.into(), message_id.into(), agent.map(str::to_owned).into(), sender.into()],
    )
    .await;
}

#[tokio::test]
async fn a_lines_full_reading_is_launched_once_then_answered_as_it_stands_and_refused_where_it_cannot_be() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let reading = |message: i64| format!("/rooms/{ROOM}/messages/{message}/reading");

  front.standing.agency.registering(vec![voiced(Some(VOICE))]);
  line(&scratch, 11, Some(AGENT), "Agent A").await;
  line(&scratch, 12, None, "member").await;

  let (status, body) = post(&front, &reading(11), json!({})).await;

  assert_eq!(status, StatusCode::OK, "{body}");
  assert_eq!(
    body,
    json!({ "state": "making", "briefingId": 1 }),
    "the line's own words are made into a briefing at once"
  );

  let briefed = front.standing.voice.briefed();

  assert_eq!(briefed.len(), 1);
  assert_eq!(
    (
      briefed[0].kind.as_str(),
      briefed[0].voice_name.as_str(),
      briefed[0].message_id,
      briefed[0].plays,
      briefed[0].asked_by.as_str()
    ),
    ("full", VOICE, Some(11), false, AGENT),
    "the agent whose line it reads asks it"
  );
  assert_eq!(briefed[0].title, None, "a full reading has no title");
  assert_eq!(briefed[0].emotion, None, "a line spoken as it stands has no emotion");
  assert_eq!(briefed[0].text, "- The backup finished. Nothing else changed.", "the line as it stands");

  let (_, again) = post(&front, &reading(11), json!({})).await;

  assert_eq!(again, json!({ "state": "making", "briefingId": 1 }));
  *front.standing.voice.state.lock().unwrap() = "done".to_owned();

  let (_, ready) = post(&front, &reading(11), json!({})).await;

  assert_eq!(ready, json!({ "state": "ready", "briefingId": 1 }));
  assert_eq!(front.standing.voice.briefed().len(), 1, "a reading standing is not made again");

  let (status, _) = post(&front, &reading(12), json!({})).await;

  assert_eq!(status, StatusCode::NOT_FOUND, "a line nobody's agent sent has no reading");

  front.standing.agency.registering(vec![voiced(None)]);

  let (status, body) = post(&front, &reading(11), json!({})).await;

  assert_eq!((status, body["code"].as_str()), (StatusCode::CONFLICT, Some("voiceless")));

  // A reading that was stopped stands for nothing, so asking again launches it anew, whichever way the switch stands.
  front.standing.agency.registering(vec![voiced(Some(VOICE))]);
  front.standing.voice.states.lock().unwrap().insert(1, "stopped".to_owned());
  put(&front, "/voice-briefing", json!({ "on": false })).await;
  launch(&front, 11, 2).await;

  let relaunched = &front.standing.voice.briefed()[1];

  assert_eq!((relaunched.kind.as_str(), relaunched.message_id), ("full", Some(11)));
  assert_eq!(relaunched.text, "- The backup finished. Nothing else changed.");
}

#[tokio::test]
async fn a_line_with_nothing_to_say_is_read_as_silent() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  front.standing.agency.registering(vec![voiced(Some(VOICE))]);
  line(&scratch, 11, Some(AGENT), "Agent A").await;
  *front.standing.voice.declining.lock().unwrap() = Some("nothing-said".to_owned());

  let (status, body) = post(&front, &format!("/rooms/{ROOM}/messages/11/reading"), json!({})).await;

  assert_eq!(status, StatusCode::OK, "{body}");
  assert_eq!(body, json!({ "state": "silent", "briefingId": null }));
}

#[tokio::test]
async fn a_full_reading_says_a_spoken_line_without_its_mark_and_a_written_one_whole() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let marked = format!("{} Spoken or `written`.", ROADS.marks.voice);

  front.standing.agency.registering(vec![voiced(Some(VOICE))]);

  for message in [11, 12] {
    line(&scratch, message, Some(AGENT), "Agent A").await;
    scratch
      .run(
        r#"UPDATE "messages" SET "text" = $1 WHERE "message_id" = $2"#,
        vec![marked.clone().into(), message.into()],
      )
      .await;
  }

  scratch
    .run(r#"UPDATE "messages" SET "file_state" = 'failed' WHERE "message_id" = 11"#, vec![])
    .await;
  launch(&front, 11, 1).await;
  launch(&front, 12, 2).await;

  let read: Vec<String> = front.standing.voice.briefed().iter().map(|one| one.text.clone()).collect();

  assert_eq!(
    read,
    ["Spoken or `written`.".to_owned(), marked.clone()],
    "an agency not there, both as written"
  );

  let narrated: Vec<String> = front
    .standing
    .agency
    .narrated
    .lock()
    .unwrap()
    .iter()
    .map(|one| one.text.clone())
    .collect();

  assert_eq!(narrated, [marked], "a line that was said aloud is not worded again");
}

#[test]
fn a_line_opens_on_its_first_sentence_or_its_first_two_where_the_first_is_short() {
  assert_eq!(line_opening("Done! More below.\nAnd more."), "Done! More below.");
  assert_eq!(
    line_opening("The nightly backup of every disk on the machine finished. Nothing else changed."),
    "The nightly backup of every disk on the machine finished."
  );
}

fn narrating(standing: &Standing, answers: &[&str]) {
  let mut narrations = standing.agency.narrations.lock().unwrap();

  narrations.extend(answers.iter().map(|one| (*one).to_owned()));
}

struct Owner {
  scratch: Scratch,
  _data: tempfile::TempDir,
  standing: Standing,
  session: Arc<StandInSession>,
  runner: Runner,
  chat: Arc<StandInChat>,
}

impl Owner {
  async fn new(session: StandInSession, voice: Option<&str>) -> Self {
    Owner::staged(session, voice, &[]).await
  }

  // The owner's chat whose supervisor runs `chain` after each message, the receiver running its stages where the
  // chain names any.
  async fn staged(session: StandInSession, voice: Option<&str>, chain: &[&str]) -> Self {
    Owner::on(StandInChat::new("road-a").owners(OWNER), session, voice, chain).await
  }

  // The owner's chat on the road `chat` stands in for.
  async fn on(chat: StandInChat, session: StandInSession, voice: Option<&str>, chain: &[&str]) -> Self {
    Owner::sounding(chat, session, voice, chain, &[]).await
  }

  // The same, the voice notes of `alerted` heard with notification sounds.
  async fn sounding(
    chat: StandInChat,
    session: StandInSession,
    voice: Option<&str>,
    chain: &[&str],
    alerted: &[&str],
  ) -> Self {
    let scratch = Scratch::new().await;

    crate::integration::common::session::set_chain(scratch.db(), chain).await;

    let data = tempfile::tempdir().unwrap();
    let chat = Arc::new(chat);

    let mut standing =
      woken(unrun(scratch.db(), DataRoot::new(data.path()), vec![chat.clone()], deployment()));

    standing.receiver = standing
      .receiver
      .sounding_alerts_for(alerted.iter().map(|agent| (*agent).to_owned()).collect());

    let session = Arc::new(session);
    let receiver = standing.receiver.clone();
    let timings = Timings {
      queue: Duration::from_millis(1),
      window: Some(Duration::from_secs(60)),
      look: Duration::from_millis(5),
      ..Timings::of_policy()
    };
    let runner = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings, AGENT);

    standing.agency.registering(vec![voiced(voice)]);
    standing.agency.carrying_on(session.clone());
    receiver.hold_runner(Arc::new(runner.clone()));

    Owner {
      scratch,
      _data: data,
      standing,
      session,
      runner,
      chat,
    }
  }

  async fn over(&self, rounds: usize) {
    let waited = tokio::time::timeout(Duration::from_secs(20), async {
      while self.session.prompts().len() < rounds || !self.runner.idle() || self.session.working() {
        tokio::time::sleep(Duration::from_millis(5)).await;
      }
    })
    .await;

    assert!(waited.is_ok(), "the round never ended");
    tokio::time::sleep(Duration::from_millis(100)).await;
  }
}

#[tokio::test]
async fn a_notice_round_of_the_owners_chat_has_its_lines_opening_spoken_once_its_round_ends() {
  let owner = Owner::new(
    StandInSession::new("agent-a@agent", "unused").answering(&[""]).holding_send(1),
    Some(VOICE),
  )
  .await;

  narrating(&owner.standing, &["The backup is done for tonight."]);
  owner
    .runner
    .of(AGENT)
    .instruct(OWNER, "The nightly backup finished.".to_owned(), None, None, vec![])
    .await;
  until("the notice round working", || {
    owner.session.prompts().len() == 1 && owner.session.working()
  })
  .await;
  let said = tokio::time::timeout(
    Duration::from_secs(5),
    sent(&owner, OWNER, say("- The nightly backup finished.")),
  )
  .await
  .expect("the say answers while the notice round works, asking the session for no round of its own");

  assert!(said.get("refusal").is_none(), "the notice round says its line: {said}");
  let briefed = ended(&owner, 1).await;
  assert_eq!(owner.session.refused(), 0);

  let prompts = owner.session.prompts();

  assert_eq!(prompts.len(), 1, "no summary round is asked of the session: {prompts:#?}");

  assert_eq!(briefed.len(), 1);
  assert_eq!(briefed[0].kind, "summary");
  assert_eq!(briefed[0].chat_id, OWNER);
  assert_eq!(briefed[0].asked_by, AGENT, "the agent whose line it sums up asks it");
  assert_eq!(briefed[0].title, None);
  assert_eq!(briefed[0].emotion, None);
  assert_eq!(
    briefed[0].text, "The backup is done for tonight.",
    "the opening as the narrator words it"
  );
  assert!(briefed[0].message_id.is_some() && briefed[0].plays);

  let kept = owner.scratch.texts(r#"SELECT "text" FROM "messages" ORDER BY "message_id""#).await;

  assert!(
    kept.iter().any(|line| line.contains("The nightly backup finished.")),
    "the line went out: {kept:?}"
  );
}

#[tokio::test]
async fn a_round_the_owner_spoke_in_a_notice_round_with_the_switch_off_and_an_agent_with_no_voice_are_never_summarised()
 {
  let owner = Owner::new(StandInSession::new("agent-a@agent", "Here."), Some(VOICE)).await;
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

  owner
    .standing
    .receiver
    .message(&message, &Context::default(), owners_room())
    .await
    .unwrap();
  owner.over(1).await;

  assert_eq!(owner.session.prompts().len(), 1, "a conversation is not summarised");
  assert!(owner.standing.voice.briefed().is_empty());

  bmo_receiver::store::settings::set(owner.scratch.db(), bmo_receiver::chat::briefing::SWITCH, "off")
    .await
    .unwrap();
  owner
    .runner
    .of(AGENT)
    .instruct(OWNER, "The backup finished.".to_owned(), None, None, vec![])
    .await;
  owner.over(2).await;

  assert_eq!(
    owner.session.prompts().len(),
    2,
    "with the switch off, no summary is asked of the session"
  );
  assert!(owner.standing.voice.briefed().is_empty());

  let voiceless = Owner::new(StandInSession::new("agent-a@agent", "The backup finished."), None).await;

  voiceless
    .runner
    .of(AGENT)
    .instruct(OWNER, "The backup finished.".to_owned(), None, None, vec![])
    .await;
  voiceless.over(1).await;

  assert_eq!(voiceless.session.prompts().len(), 1, "an agent with no voice is never spoken");
  assert!(voiceless.standing.voice.briefed().is_empty());
}

#[tokio::test]
async fn a_notice_round_whose_new_messages_hold_only_the_services_own_line_is_summarised() {
  let owner = Owner::new(
    StandInSession::new("agent-a@agent", "unused").answering(&[""]).holding_send(1),
    Some(VOICE),
  )
  .await;
  // The going-down notice as the backlog hands it after a restart: kept on the record under no sender.
  let notice = Inbound {
    chat_id: OWNER,
    message_id: -6,
    sender_id: None,
    sender_name: "service".into(),
    sent_at: 1_760_000_000_100,
    text: "Restarting for a moment.".into(),
    image_path: None,
    image_state: None,
    transcript: None,
    voice_seconds: None,
    voice_state: None,
    reply_to_message_id: None,
    quoted_passage: None,
    via: "record".into(),
    mode: None,
    via_reader: Some(false),
    agents_own: None,
    reader_account: None,
    album: None,
  };
  let conversations = owner.runner.of(AGENT);

  conversations
    .instruct(OWNER, "The service is back after a restart.".to_owned(), None, None, vec![])
    .await;
  // Handed into the talk the back notice opened before its round takes what it carries, with no yield between.
  conversations.wake(vec![notice], owners_room()).await;
  until("the notice round working", || {
    owner.session.prompts().len() == 1 && owner.session.working()
  })
  .await;
  let said = sent(&owner, OWNER, say("I am back.")).await;

  assert!(said.get("refusal").is_none(), "the notice round says its line: {said}");
  let briefed = ended(&owner, 1).await;

  let prompts = owner.session.prompts();

  assert_eq!(prompts.len(), 1, "the notice round alone, with no summary round: {prompts:#?}");
  assert!(
    prompts[0].contains("Restarting for a moment."),
    "the service's line is one of the round's new messages: {}",
    prompts[0]
  );

  assert_eq!(briefed.len(), 1, "the service's own line is nobody speaking");
  assert_eq!(briefed[0].kind, "summary");
  assert_eq!(briefed[0].text, line_opening("I am back."));
}

#[tokio::test]
async fn a_lines_full_reading_is_made_from_the_lines_own_words_without_waking_the_session() {
  const LINE: &str = "- Backup: done (2/2 disks, 0 errors).";

  let owner = Owner::new(StandInSession::new("agent-a@agent", "unused"), Some(VOICE)).await;

  owner
    .scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via", "agent_name")
         VALUES ($1, 21, 7, 'Agent A', 1760000000000, $3, 'road-a', $2)"#,
      vec![OWNER.into(), AGENT.into(), LINE.into()],
    )
    .await;

  narrating(&owner.standing, &["The backup is done on 2 of 2 disks, with 0 errors."]);

  let first = bmo_receiver::chat::briefing::reading(&owner.standing.receiver, OWNER, 21).await;

  assert!(
    matches!(first, Ok(ref reading) if reading.briefing == Some(1) && reading.state == "making"),
    "{first:?}"
  );

  let briefed = owner.standing.voice.briefed();

  assert_eq!(briefed.len(), 1);
  assert_eq!(briefed[0].kind, "full");
  assert_eq!(briefed[0].text, "The backup is done on 2 of 2 disks, with 0 errors.");
  assert_eq!(owner.standing.agency.narrated.lock().unwrap()[0].text, LINE);
  assert_eq!(briefed[0].title, None);
  assert_eq!(briefed[0].emotion, None);
  assert_eq!(briefed[0].asked_by, AGENT);
  assert!(!briefed[0].plays);
  assert!(owner.session.prompts().is_empty(), "no round of the session writes the reading");
}

#[tokio::test]
async fn a_brief_summary_in_a_notice_round_hands_its_fields_to_the_engine_and_replaces_the_end_summary() {
  let owner = Owner::new(
    StandInSession::new("agent-a@agent", "unused").answering(&[""]).holding_send(1),
    Some(VOICE),
  )
  .await;

  notice_round(&owner).await;
  let said = sent(&owner, OWNER, say("The nightly backup finished.")).await;

  assert!(said.get("refusal").is_none(), "{said}");
  let message = last_message(&owner).await;
  let happy = CHAT_ROUND.voice.emotions[1].clone();
  let answer = sent(
    &owner,
    OWNER,
    brief(
      BriefKind::Summary,
      message,
      "The backup finished overnight.",
      Some("Backup done"),
      Some(&happy),
    ),
  )
  .await;

  assert!(answer.get("refusal").is_none(), "{answer}");
  assert_eq!(
    answer["lines"],
    json!([fill_marks(
      &CHAT_ROUND.brief.made,
      &[("kind", "summary"), ("id", "1"), ("message", &message.to_string())],
    )]),
    "{answer}"
  );

  let briefed = owner.standing.voice.briefed();

  assert_eq!(briefed.len(), 1);
  assert_eq!(briefed[0].kind, "summary");
  assert_eq!(briefed[0].chat_id, OWNER);
  assert_eq!(briefed[0].message_id, Some(message));
  assert_eq!(briefed[0].title.as_deref(), Some("Backup done"));
  assert_eq!(briefed[0].emotion.as_ref(), Some(&happy));
  assert_eq!(briefed[0].text, "The backup finished overnight.");
  assert!(briefed[0].plays);
  assert_eq!(briefed[0].asked_by, AGENT);

  owner.session.let_go();
  owner.over(1).await;

  assert_eq!(owner.session.prompts().len(), 1, "no round of the session for the briefing");
  assert_eq!(
    owner.standing.voice.briefed().len(),
    1,
    "the round-end opening is not spoken over the summary"
  );
}

#[tokio::test]
async fn a_brief_summary_with_the_switch_off_makes_nothing_and_answers_the_off_line() {
  let owner = Owner::new(
    StandInSession::new("agent-a@agent", "unused").answering(&[""]).holding_send(1),
    Some(VOICE),
  )
  .await;

  bmo_receiver::store::settings::set(owner.scratch.db(), bmo_receiver::chat::briefing::SWITCH, "off")
    .await
    .unwrap();
  notice_round(&owner).await;
  let said = sent(&owner, OWNER, say("The nightly backup finished.")).await;

  assert!(said.get("refusal").is_none(), "{said}");
  let message = last_message(&owner).await;
  let answer = sent(
    &owner,
    OWNER,
    brief(BriefKind::Summary, message, "The backup finished overnight.", None, None),
  )
  .await;

  assert!(answer.get("refusal").is_none(), "{answer}");
  assert_eq!(
    answer["lines"],
    json!([fill_marks(&CHAT_ROUND.brief.off, &[("message", &message.to_string())])]),
    "{answer}"
  );
  assert!(owner.standing.voice.briefed().is_empty(), "the engine is not called");

  owner.session.let_go();
  owner.over(1).await;
  assert!(owner.standing.voice.briefed().is_empty());
}

#[tokio::test]
async fn a_full_brief_is_found_by_the_reading_route_and_not_made_again() {
  let owner = Owner::new(
    StandInSession::new("agent-a@agent", "unused").answering(&[""]).holding_send(1),
    Some(VOICE),
  )
  .await;

  owner
    .scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via", "agent_name")
         VALUES ($1, 31, 7, 'Agent A', 1760000000000, 'Backup: done (2/2 disks, 0 errors).', 'road-a', $2)"#,
      vec![OWNER.into(), AGENT.into()],
    )
    .await;
  notice_round(&owner).await;
  let worried = CHAT_ROUND.voice.emotions[7].clone();
  let Act::Brief(input) =
    brief(BriefKind::Full, 31, "The backup finished with no errors, hehe", None, Some(&worried))
  else {
    unreachable!()
  };
  let laughing = Act::Brief(BriefInput {
    laughs: Some(vec!["hehe".to_owned()]),
    cries: Some(vec![]),
    ..input
  });
  let answer = sent(&owner, OWNER, laughing).await;

  assert!(answer.get("refusal").is_none(), "{answer}");
  assert_eq!(
    answer["lines"],
    json!([fill_marks(&CHAT_ROUND.brief.made, &[("kind", "full"), ("id", "1"), ("message", "31")],)]),
    "{answer}"
  );

  let briefed = owner.standing.voice.briefed();

  assert_eq!(briefed.len(), 1);
  assert_eq!(briefed[0].kind, "full");
  assert_eq!(briefed[0].message_id, Some(31));
  assert_eq!(briefed[0].title, None);
  assert_eq!(briefed[0].emotion.as_ref(), Some(&worried));
  assert_eq!(briefed[0].text, "The backup finished with no errors, hehe");
  assert_eq!((&briefed[0].laughs, &briefed[0].cries), (&Some(vec!["hehe".to_owned()]), &Some(vec![])));
  assert!(!briefed[0].plays);
  assert_eq!(briefed[0].asked_by, AGENT);

  let (status, body) = reading_post(&owner, 31).await;

  assert_eq!(
    (status, body),
    (StatusCode::OK, json!({ "state": "making", "briefingId": 1 })),
    "the reading route finds the briefing already made"
  );
  assert_eq!(owner.standing.voice.briefed().len(), 1, "no second briefing is made");

  owner.session.let_go();
  owner.over(1).await;
}

#[tokio::test]
async fn a_lines_chip_reading_is_made_from_its_words_even_with_the_switch_off() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  front.standing.agency.registering(vec![voiced(Some(VOICE))]);
  line(&scratch, 11, Some(AGENT), "Agent A").await;
  put(&front, "/voice-briefing", json!({ "on": false })).await;
  narrating(&front.standing, &["The backup is done."]);

  let (status, body) = post(&front, &format!("/rooms/{ROOM}/messages/11/reading"), json!({})).await;

  assert_eq!(
    (status, body.clone()),
    (StatusCode::OK, json!({ "state": "making", "briefingId": 1 })),
    "{body}"
  );

  let briefed = front.standing.voice.briefed();

  assert_eq!(briefed.len(), 1);
  assert_eq!(briefed[0].kind, "full");
  assert_eq!(briefed[0].text, "The backup is done.");
}

#[tokio::test]
async fn a_summary_brief_is_refused_for_an_unknown_emotion_a_line_of_another_and_a_line_that_is_not_the_last_notice_line()
 {
  let owner = Owner::new(
    StandInSession::new("agent-a@agent", "unused").answering(&[""]).holding_send(1),
    Some(VOICE),
  )
  .await;

  owner
    .scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via", "agent_name")
         VALUES ($1, 50, 7, 'Agent A', 1760000000000, 'An earlier line.', 'road-a', $2),
                ($1, 51, 7, 'Agent B', 1760000000000, 'Another agent line.', 'road-a', 'agent-b')"#,
      vec![OWNER.into(), AGENT.into()],
    )
    .await;
  notice_round(&owner).await;
  let said = sent(&owner, OWNER, say("The nightly backup finished.")).await;

  assert!(said.get("refusal").is_none(), "{said}");
  let last = last_message(&owner).await;

  let unknown = sent(
    &owner,
    OWNER,
    brief(BriefKind::Summary, last, "The backup finished.", None, Some("cheerful")),
  )
  .await;
  let earlier =
    sent(&owner, OWNER, brief(BriefKind::Summary, 50, "The backup finished.", None, None)).await;
  let other = sent(&owner, OWNER, brief(BriefKind::Summary, 51, "The backup finished.", None, None)).await;
  let wordless = sent(&owner, OWNER, brief(BriefKind::Summary, last, "   ", None, None)).await;

  assert!(
    unknown["refusal"]
      .as_str()
      .is_some_and(|why| why.contains("is not an emotion a briefing is said with")),
    "{unknown}"
  );
  assert!(
    earlier["refusal"]
      .as_str()
      .is_some_and(|why| why.contains("is not the last line of a notice round")),
    "{earlier}"
  );
  assert!(other["refusal"].as_str().is_some_and(|why| why.contains("stands in chat")), "{other}");
  assert!(
    wordless["refusal"].as_str().is_some_and(|why| why.contains("has no words to say")),
    "{wordless}"
  );
  assert!(owner.standing.voice.briefed().is_empty());

  assert_eq!(ended(&owner, 1).await.len(), 1, "a refused summary left the round-end opening to speak");
}

#[tokio::test]
async fn a_brief_outside_its_own_round_or_from_a_job_is_refused() {
  let owner = Owner::new(
    StandInSession::new("agent-a@agent", "unused").answering(&[""]).holding_send(1),
    Some(VOICE),
  )
  .await;

  owner
    .scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via", "agent_name")
         VALUES ($1, 60, 7, 'Agent A', 1760000000000, 'A line of the agent.', 'road-a', $2)"#,
      vec![OWNER.into(), AGENT.into()],
    )
    .await;

  let outside = sent(&owner, OWNER, brief(BriefKind::Full, 60, "The line read out.", None, None)).await;

  assert!(
    outside["refusal"]
      .as_str()
      .is_some_and(|why| why.contains("a briefing is made only in the agent's own round")),
    "{outside}"
  );

  notice_round(&owner).await;
  let job = sent_with(
    &owner,
    Asker {
      room: Some(OWNER),
      via: Some("road-a".to_owned()),
      agent_name: Some(AGENT.to_owned()),
      by: Some(format!("chat:{OWNER}")),
      job: true,
      ..Asker::default()
    },
    brief(BriefKind::Full, 60, "The line read out.", None, None),
  )
  .await;

  assert!(
    job["refusal"]
      .as_str()
      .is_some_and(|why| why.contains("a briefing is made only in the agent's own round")),
    "{job}"
  );
  assert!(owner.standing.voice.briefed().is_empty());

  owner.session.let_go();
  owner.over(1).await;
}

#[tokio::test]
async fn a_summary_brief_outside_a_notice_round_is_refused() {
  let owner = Owner::new(
    StandInSession::new("agent-a@agent", "unused").answering(&[""]).holding_send(1),
    Some(VOICE),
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

  owner
    .standing
    .receiver
    .message(&message, &Context::default(), owners_room())
    .await
    .unwrap();
  until("the conversation round working", || {
    owner.session.prompts().len() == 1 && owner.session.working()
  })
  .await;
  let said = sent(&owner, OWNER, say("The nightly backup finished.")).await;

  assert!(said.get("refusal").is_none(), "{said}");
  let last = last_message(&owner).await;
  let answer =
    sent(&owner, OWNER, brief(BriefKind::Summary, last, "The backup finished.", None, None)).await;

  assert!(
    answer["refusal"]
      .as_str()
      .is_some_and(|why| why.contains("is not the last line of a notice round")),
    "{answer}"
  );
  assert!(owner.standing.voice.briefed().is_empty());

  owner.session.let_go();
  owner.over(1).await;
  assert!(owner.standing.voice.briefed().is_empty());
}

const TOKEN: &str = "the-token";

// A send the agent's session asks into `room` from a round of its in the owner's chat, as its tools ask it, and
// what the receiver answered.
async fn sent(owner: &Owner, room: i64, act: Act) -> Value {
  let asker = Asker {
    room: Some(room),
    via: Some("road-a".to_owned()),
    agent_name: Some(AGENT.to_owned()),
    by: Some(format!("chat:{OWNER}")),
    ..Asker::default()
  };

  sent_with(owner, asker, act).await
}

// A notice round held working, its account having chosen to hear every notice whole or not.
async fn held_notice_round(whole: bool) -> Owner {
  let owner = Owner::new(
    StandInSession::new("agent-a@agent", "unused").answering(&[""]).holding_send(1),
    Some(VOICE),
  )
  .await;

  choose_whole(owner.scratch.db(), OWNERS_ACCOUNT, whole).await.unwrap();
  notice_round(&owner).await;

  owner
}

// A line said in the working round, by its number.
async fn said(owner: &Owner, text: &str) -> i64 {
  let answer = sent(owner, OWNER, say(text)).await;

  assert!(answer.get("refusal").is_none(), "{answer}");
  last_message(owner).await
}

// The briefings once the round has ended and `count` of them, made after its end, are handed over.
async fn ended(owner: &Owner, count: usize) -> Vec<NewBriefing> {
  owner.session.let_go();
  owner.over(1).await;
  until("the round's briefings handed over", || owner.standing.voice.briefed().len() >= count).await;

  owner.standing.voice.briefed()
}

#[tokio::test]
async fn in_whole_mode_a_full_brief_of_any_line_plays_as_a_summary_and_is_not_read_again() {
  let owner = held_notice_round(true).await;
  let first = said(&owner, "The backup finished.").await;
  let second = said(&owner, "The disk is half full.").await;
  let refused = sent(&owner, OWNER, brief(BriefKind::Summary, second, "Both are fine.", None, None)).await;

  assert_eq!(refused["refusal"], json!(SendRefusal::BriefWhole.to_string()), "{refused}");

  let answer = sent(
    &owner,
    OWNER,
    brief(BriefKind::Full, first, "The backup is done.", Some("Backup"), None),
  )
  .await;

  assert!(answer.get("refusal").is_none(), "{answer}");

  let briefed = ended(&owner, 2).await;
  let read: Vec<(Option<i64>, &str, &str, bool)> = briefed
    .iter()
    .map(|one| (one.message_id, one.kind.as_str(), one.text.as_str(), one.plays))
    .collect();

  assert_eq!(
    read,
    [
      (Some(first), "summary", "The backup is done.", true),
      (Some(second), "summary", "The disk is half full.", true),
    ]
  );
  assert_eq!(briefed[0].title.as_deref(), Some("Backup"));
}

#[tokio::test]
async fn lines_left_unscripted_in_whole_mode_are_each_read_whole_in_order() {
  let owner = held_notice_round(true).await;
  let first = "- The nightly backup of every disk finished. Nothing else changed.";
  let second = "- The disk is half full. It was emptier yesterday.";

  said(&owner, first).await;
  said(&owner, second).await;
  narrating(&owner.standing, &["Every disk is backed up.", "Half of the disk is used."]);

  let read: Vec<String> = ended(&owner, 2).await.into_iter().map(|one| one.text).collect();

  assert_eq!(read, ["Every disk is backed up.", "Half of the disk is used."]);
}

#[tokio::test]
async fn a_changed_choice_applies_to_the_next_brief_and_another_accounts_choice_to_none() {
  let owner = held_notice_round(true).await;
  let line = said(&owner, "The backup finished. Nothing else changed.").await;
  let summary = || brief(BriefKind::Summary, line, "All is well.", None, None);
  let refused = sent(&owner, OWNER, summary()).await;

  assert!(refused.get("refusal").is_some(), "{refused}");
  choose_whole(owner.scratch.db(), OWNERS_ACCOUNT, false).await.unwrap();
  choose_whole(owner.scratch.db(), OWNERS_ACCOUNT + 1, true).await.unwrap();

  let answer = sent(&owner, OWNER, summary()).await;

  assert!(answer.get("refusal").is_none(), "{answer}");
  let later = "The nightly backup of every disk on the machine finished. Nothing else changed.";

  said(&owner, later).await;

  let read: Vec<String> = ended(&owner, 2).await.into_iter().map(|one| one.text).collect();

  assert_eq!(read, ["All is well.".to_owned(), line_opening(later)], "a summary, not the line whole");
}

#[tokio::test]
async fn with_the_whole_switch_off_a_whole_choice_reads_nothing() {
  let owner = held_notice_round(true).await;

  bmo_receiver::store::settings::set(owner.scratch.db(), SWITCH, "off").await.unwrap();
  said(&owner, "The backup finished.").await;

  assert!(ended(&owner, 0).await.is_empty());
}

#[tokio::test]
async fn only_a_notice_round_heard_whole_is_told_to_script_every_line() {
  for whole in [true, false] {
    let owner = held_notice_round(whole).await;

    assert_eq!(owner.session.prompts()[0].contains(&CHAT_ROUND.brief.whole), whole);
    owner.session.let_go();
    owner.over(1).await;
  }

  let spoken_in = Owner::new(StandInSession::new("agent-a@agent", "Here."), Some(VOICE)).await;

  choose_whole(spoken_in.scratch.db(), OWNERS_ACCOUNT, true).await.unwrap();
  spoken_in
    .standing
    .receiver
    .message(&owner_said(6, "what is new"), &Context::default(), owners_room())
    .await
    .unwrap();
  spoken_in.over(1).await;

  assert!(!spoken_in.session.prompts()[0].contains(&CHAT_ROUND.brief.whole));
}

#[test]
fn a_long_line_is_cut_into_parts_that_join_back_into_it() {
  let paragraphs = "One two.\n\nThree four.\nFive.";
  let fenced = "Intro.\n```\na\n\nb\n```\nDone.";

  assert_eq!(cut(paragraphs, 100), [paragraphs]);
  assert_eq!(cut(paragraphs, 25), ["One two.\n\n", "Three four.\nFive."]);
  assert_eq!(
    cut("Intro.\n\n```\na\n\nb\n```\nDone.", 18)[0],
    "Intro.\n\n",
    "no cut inside a code block"
  );
  assert_eq!(cut("First one. Second one.", 15), ["First one.", " Second one."]);
  assert_eq!(cut("abcdefg", 3), ["abc", "def", "g"]);

  for text in [paragraphs, fenced, "a.b. c\n\n\nd. e"] {
    for most in 1..30 {
      let parts = cut(text, most);

      assert_eq!(parts.concat(), text, "{most}");
      assert!(parts.iter().all(|part| part.chars().count() <= most), "{most}: {parts:?}");
    }
  }
}

// A send or a briefing asked by `asker`, and what the receiver answered.
async fn sent_with(owner: &Owner, asker: Asker, act: Act) -> Value {
  let request = Request::post("/sends")
    .header("authorization", format!("Bearer {TOKEN}"))
    .body(Body::from(serde_json::to_string(&Asked { asker, act }).unwrap()))
    .unwrap();
  let answer = routes(owner.standing.receiver.clone(), TOKEN).oneshot(request).await.unwrap();

  assert_eq!(answer.status(), StatusCode::OK);
  serde_json::from_slice(&to_bytes(answer.into_body(), usize::MAX).await.unwrap()).unwrap()
}

// A line's full reading asked of the reading route from the owner token.
async fn reading_post(owner: &Owner, message: i64) -> (StatusCode, Value) {
  let request = Request::post(format!("/rooms/{OWNER}/messages/{message}/reading"))
    .header("authorization", format!("Bearer {TOKEN}"))
    .body(Body::empty())
    .unwrap();
  let answer = routes(owner.standing.receiver.clone(), TOKEN).oneshot(request).await.unwrap();
  let status = answer.status();
  let body = serde_json::from_slice(&to_bytes(answer.into_body(), usize::MAX).await.unwrap()).unwrap();

  (status, body)
}

// The newest message number kept in the owner's chat.
async fn last_message(owner: &Owner) -> i64 {
  owner
    .scratch
    .texts(&format!(r#"SELECT max("message_id")::text FROM "messages" WHERE "chat_id" = {OWNER}"#))
    .await[0]
    .parse()
    .unwrap()
}

fn brief(kind: BriefKind, message: i64, text: &str, title: Option<&str>, emotion: Option<&str>) -> Act {
  Act::Brief(BriefInput {
    chat: None,
    kind,
    message,
    text: text.to_owned(),
    title: title.map(str::to_owned),
    emotion: emotion.map(str::to_owned),
    as_is: vec![],
    spoken: None,
    language: None,
    laughs: None,
    cries: None,
  })
}

// Starts a notice round of the owner's chat and waits until it works.
async fn notice_round(owner: &Owner) {
  owner
    .runner
    .of(AGENT)
    .instruct(OWNER, "The nightly backup finished.".to_owned(), None, None, vec![])
    .await;
  until("the notice round working", || {
    owner.session.prompts().len() == 1 && owner.session.working()
  })
  .await;
}

fn say(text: &str) -> Act {
  Act::Say(SayInput {
    chat: None,
    via: None,
    text: text.to_owned(),
    reply: false,
    reply_to: None,
    as_is: vec![],
    about: None,
    urgent: false,
  })
}

fn speak(text: &str, emotion: Option<&str>) -> Act {
  Act::Speak(SpeakInput {
    chat: None,
    via: None,
    text: text.to_owned(),
    spoken: None,
    language: None,
    emotion: emotion.map(str::to_owned),
    reply_to: None,
    as_is: vec![],
    alerts: vec![],
    laughs: None,
    cries: None,
    about: None,
    urgent: false,
  })
}

fn speak_as(text: &str, spoken: &str) -> Act {
  Act::Speak(SpeakInput {
    chat: None,
    via: None,
    text: text.to_owned(),
    spoken: Some(spoken.to_owned()),
    language: None,
    emotion: None,
    reply_to: None,
    as_is: vec![],
    alerts: vec![],
    laughs: None,
    cries: None,
    about: None,
    urgent: false,
  })
}

// Every voice note the road was asked to send, as its sound and what it says.
fn voice_notes(owner: &Owner) -> Vec<(FileBody, String)> {
  owner
    .chat
    .sent()
    .into_iter()
    .filter_map(|request| match request.send {
      ChatSend::Voice { audio, said, .. } => Some((audio, said)),
      _ => None,
    })
    .collect()
}

// Every line the road was asked to send as text.
fn texts(owner: &Owner) -> Vec<String> {
  owner
    .chat
    .sent()
    .into_iter()
    .filter_map(|request| match request.send {
      ChatSend::Text { text, .. } => Some(text),
      _ => None,
    })
    .collect()
}

// Every answer said aloud the engine took, apart from what else it was briefed.
fn speeches(owner: &Owner) -> Vec<NewBriefing> {
  owner.standing.voice.briefed().into_iter().filter(|one| one.kind == "speech").collect()
}

// An owner on a voice road whose agent's message round stands working, held until `let_go`.
async fn speaking_round() -> Owner {
  round_read_on(None, &[]).await
}

// The same round, read on the road named where one is, the voice notes of `alerted` heard with notification sounds.
async fn round_read_on(via: Option<&str>, alerted: &[&str]) -> Owner {
  let owner = Owner::sounding(
    StandInChat::new("road-a").owners(OWNER).voicing(),
    StandInSession::new("agent-a@agent", "unused").answering(&[""]).holding_send(1),
    Some(VOICE),
    &[],
    alerted,
  )
  .await;

  *owner.standing.voice.state.lock().unwrap() = "done".to_owned();

  // The round's room lists the road it is to be read on before the round opens.
  if let Some(via) = via {
    let roads = ["road-a".to_owned(), via.to_owned()];

    providers::choose(owner.standing.receiver.db(), OWNER, &roads).await.unwrap();
  }

  owner
    .runner
    .of(AGENT)
    .instruct(OWNER, "Say hello aloud.".to_owned(), None, via.map(str::to_owned), vec![])
    .await;
  until("the message round working", || {
    owner.session.prompts().len() == 1 && owner.session.working()
  })
  .await;

  owner
}

// "a round asked to speak says its own words aloud, as a voice note of the engine's speech of them in the
// agent's own voice, the words with the note, and the speech is told the line it went out as"
#[tokio::test]
async fn a_round_asked_to_speak_says_its_words_aloud_as_a_voice_note_in_its_own_voice() {
  const WORDS: &str = "Hello there, said in my own voice.";

  let owner = speaking_round().await;
  let emotion = CHAT_ROUND.voice.emotions[1].clone();
  let said = sent(&owner, OWNER, speak(WORDS, Some(&emotion))).await;

  assert!(said.get("refusal").is_none(), "{said}");
  assert_eq!(
    said["lines"],
    json!([fill_marks(&CHAT_ROUND.said.line, &[("room", &OWNER.to_string()), ("id", "900")])]),
    "the voice note is numbered as the road numbers its sends"
  );

  owner.session.let_go();
  owner.over(1).await;

  let briefed = owner.standing.voice.briefed();
  let speech = &briefed[0];

  assert_eq!(speech.kind, "speech", "{briefed:#?}");
  assert_eq!((speech.chat_id, speech.message_id, speech.plays), (OWNER, None, true));
  assert_eq!(speech.voice_name, VOICE);
  assert_eq!(speech.asked_by, AGENT, "the agent whose words it says asks it");
  assert_eq!(speech.text, WORDS);
  assert_eq!(
    speech.language.as_deref(),
    Some("en"),
    "with no setting a line in the rooms' letters is in the rooms' language"
  );
  assert_eq!(speech.emotion.as_ref(), Some(&emotion));
  assert!(
    speech.key.as_deref().is_some_and(|key| key.starts_with("receiver:speech:")),
    "{speech:?}"
  );
  assert_eq!(voice_notes(&owner), [(FileBody::Inline(stand_in_sound(1)), WORDS.to_owned())]);
  assert!(texts(&owner).is_empty(), "the round's own text goes out as no line");

  let lines = owner.standing.voice.lines();

  assert_eq!(lines.len(), 1, "{lines:?}");
  assert_eq!(lines[0].0, 1, "the speech is told its line");
}

// "the spoken words a speak call carries stand to the engine's check against its written words when the call is made,
// and are the words the speech is handed"
#[tokio::test]
async fn the_spoken_words_a_speak_call_carries_are_checked_and_handed_to_the_speech() {
  const WRITTEN: &str = "The deploy of the PR finished.";
  const SPOKEN: &str = "The deploy of the pee are finished.";

  let owner = speaking_round().await;
  let said = sent(&owner, OWNER, speak_as(WRITTEN, SPOKEN)).await;

  assert!(said.get("refusal").is_none(), "{said}");

  // Read before the round ends, whose summary of the line the engine converts too.
  let checked = owner.standing.voice.converted();

  owner.session.let_go();
  owner.over(1).await;

  assert_eq!(checked.len(), 1, "{checked:?}");
  assert_eq!((checked[0].text.as_str(), checked[0].spoken.as_deref()), (WRITTEN, Some(SPOKEN)));

  let speeches = speeches(&owner);

  assert_eq!(speeches.len(), 1, "{speeches:#?}");
  assert_eq!(speeches[0].text, WRITTEN);
  assert_eq!(speeches[0].spoken.as_deref(), Some(SPOKEN));
}

#[tokio::test]
async fn a_speak_call_without_spoken_words_is_checked_and_goes_out_as_the_conversion_reads_it() {
  let owner = speaking_round().await;
  let said = sent(&owner, OWNER, speak("Said as the conversion reads it.", None)).await;

  assert!(said.get("refusal").is_none(), "{said}");

  // Read before the round ends, whose summary of the line the engine converts too.
  let checked = owner.standing.voice.converted();

  owner.session.let_go();
  owner.over(1).await;

  assert_eq!(checked.len(), 1, "{checked:?}");
  assert_eq!(checked[0].spoken, None);
  assert_eq!(checked[0].voice_name.as_deref(), Some(VOICE));
  assert_eq!(speeches(&owner)[0].spoken, None);
}

#[tokio::test]
async fn a_speak_call_whose_spoken_words_fail_the_engine_s_check_is_refused_in_the_engine_s_sentence() {
  const SENTENCE: &str = "the spoken words leave out the written word deploy";

  let owner = speaking_round().await;

  *owner.standing.voice.refusing.lock().unwrap() =
    Some(("unconverted-run".to_owned(), SENTENCE.to_owned()));

  let said = sent(&owner, OWNER, speak_as("The deploy finished.", "It finished.")).await;

  assert_eq!(said["refusal"].as_str(), Some(SENTENCE), "{said}");

  owner.session.let_go();
  owner.over(1).await;

  assert!(speeches(&owner).is_empty(), "nothing was spoken");
  assert!(voice_notes(&owner).is_empty());
}

// A line of the fixture in a language with no reading rules: as written, and as it is said.
fn unread(language: &str) -> (String, String) {
  let said: toml::Table =
    include_str!("../fixtures/unread-languages.toml").parse().expect("the fixture is TOML");
  let words = |key: &str| said[language][key].as_str().expect("words").to_owned();

  (words("written"), words("spoken"))
}

// The same call naming its language.
fn said_in(act: Act, language: &str) -> Act {
  let language = Some(language.to_owned());

  match act {
    Act::Speak(input) => Act::Speak(SpeakInput { language, ..input }),
    Act::Brief(input) => Act::Brief(BriefInput { language, ..input }),
    other => other,
  }
}

// The engine's check refusing a line with no spoken words.
fn needing_spoken(owner: &Owner, sentence: &str) {
  *owner.standing.voice.refusing.lock().unwrap() =
    Some(("unconverted-run".to_owned(), sentence.to_owned()));
  owner.standing.voice.refusing_unspoken.store(true, Ordering::SeqCst);
}

#[tokio::test]
async fn a_check_the_engine_cannot_make_stops_only_a_line_with_spoken_words() {
  let owner = speaking_round().await;

  *owner.standing.voice.refusing.lock().unwrap() =
    Some(("unavailable".to_owned(), "the engine is busy".to_owned()));

  let refused = sent(&owner, OWNER, speak_as("The deploy finished.", "It finished.")).await;

  assert!(refused.get("refusal").is_some(), "{refused}");

  let said = sent(&owner, OWNER, speak("The deploy finished.", None)).await;

  assert!(said.get("refusal").is_none(), "{said}");

  owner.session.let_go();
  owner.over(1).await;

  assert_eq!(speeches(&owner).len(), 1);
}

#[tokio::test]
async fn a_request_the_engine_cannot_read_refuses_only_a_line_whose_language_the_call_named() {
  let owner = speaking_round().await;

  *owner.standing.voice.refusing.lock().unwrap() =
    Some(("bad-request".to_owned(), "no such language".to_owned()));

  let refused = sent(&owner, OWNER, said_in(speak("The deploy finished.", None), "x")).await;

  assert_eq!(refused["refusal"].as_str(), Some("no such language"), "{refused}");

  let said = sent(&owner, OWNER, speak("The deploy finished.", None)).await;

  assert!(said.get("refusal").is_none(), "{said}");
  owner.session.let_go();
}

#[tokio::test]
async fn a_brief_the_engine_needs_spoken_is_refused_and_taken_once_asked_again_with_them() {
  const SENTENCE: &str = "write the whole line in spoken";

  let (written, spoken) = unread("de");
  let owner = speaking_round().await;
  let asked = sent(&owner, OWNER, say(&written)).await;

  assert!(asked.get("refusal").is_none(), "{asked}");

  let message = last_message(&owner).await;
  needing_spoken(&owner, SENTENCE);

  let full = |spoken: Option<&str>| {
    let Act::Brief(input) = brief(BriefKind::Full, message, &written, None, None) else {
      unreachable!("brief makes a brief")
    };

    said_in(
      Act::Brief(BriefInput {
        spoken: spoken.map(str::to_owned),
        ..input
      }),
      "de",
    )
  };
  let refused = sent(&owner, OWNER, full(None)).await;

  assert_eq!(refused["refusal"].as_str(), Some(SENTENCE), "{refused}");
  assert!(owner.standing.voice.briefed().is_empty());

  let made = sent(&owner, OWNER, full(Some(&spoken))).await;

  assert!(made.get("refusal").is_none(), "{made}");

  let briefed = owner.standing.voice.briefed();

  assert_eq!(
    (briefed[0].spoken.as_deref(), briefed[0].language.as_deref()),
    (Some(spoken.as_str()), Some("de"))
  );
}

#[tokio::test]
async fn a_summary_the_engine_needs_spoken_is_refused_and_taken_once_asked_again_with_them() {
  const SENTENCE: &str = "write the whole line in spoken";

  let (written, spoken) = unread("de");
  let owner = Owner::new(
    StandInSession::new("agent-a@agent", "unused").answering(&[""]).holding_send(1),
    Some(VOICE),
  )
  .await;

  notice_round(&owner).await;
  let said = sent(&owner, OWNER, say(&written)).await;

  assert!(said.get("refusal").is_none(), "{said}");

  let message = last_message(&owner).await;
  needing_spoken(&owner, SENTENCE);

  let summary = |spoken: Option<&str>| {
    let Act::Brief(input) = brief(BriefKind::Summary, message, &written, None, None) else {
      unreachable!("brief makes a brief")
    };

    said_in(
      Act::Brief(BriefInput {
        spoken: spoken.map(str::to_owned),
        ..input
      }),
      "de",
    )
  };
  let refused = sent(&owner, OWNER, summary(None)).await;

  assert_eq!(refused["refusal"].as_str(), Some(SENTENCE), "{refused}");
  assert!(owner.standing.voice.briefed().is_empty());

  let made = sent(&owner, OWNER, summary(Some(&spoken))).await;

  assert!(made.get("refusal").is_none(), "{made}");

  let briefed = owner.standing.voice.briefed();

  assert_eq!(
    (briefed[0].kind.as_str(), briefed[0].spoken.as_deref(), briefed[0].language.as_deref()),
    ("summary", Some(spoken.as_str()), Some("de"))
  );
}

#[tokio::test]
async fn each_line_a_round_says_aloud_is_spoken_for_itself() {
  const FIRST: &str = "The first thing said aloud.";
  const SECOND: &str = "And then a second one.";

  let owner = speaking_round().await;

  for words in [FIRST, SECOND] {
    let said = sent(&owner, OWNER, speak(words, None)).await;

    assert!(said.get("refusal").is_none(), "{said}");
  }

  owner.session.let_go();
  owner.over(1).await;

  let speeches = speeches(&owner);
  let keys: Vec<&str> = speeches.iter().filter_map(|speech| speech.key.as_deref()).collect();

  assert_eq!(keys.len(), 2, "{speeches:#?}");
  assert_ne!(keys[0], keys[1]);
  assert!(keys.iter().all(|key| key.starts_with("receiver:speech:")), "{keys:?}");
  assert_eq!(
    voice_notes(&owner),
    [
      (FileBody::Inline(stand_in_sound(1)), FIRST.to_owned()),
      (FileBody::Inline(stand_in_sound(2)), SECOND.to_owned()),
    ]
  );
}

#[tokio::test]
async fn a_line_sent_again_takes_the_speech_it_was_first_given() {
  const WORDS: &str = "Said once, though sent twice.";

  let owner = speaking_round().await;

  owner.chat.failing_sends(1);

  let said = sent(&owner, OWNER, speak(WORDS, None)).await;

  assert!(said.get("refusal").is_none(), "{said}");

  owner.session.let_go();
  owner.over(1).await;

  let speeches = speeches(&owner);

  assert_eq!(speeches.len(), 1, "{speeches:#?}");
  assert_eq!(voice_notes(&owner), [(FileBody::Inline(stand_in_sound(1)), WORDS.to_owned())]);
}

// "speak is refused off a voice road and for an emotion outside the set, and said outside its own round it is
// handed to the room's supervisor; the round's own text goes out as no line"
#[tokio::test]
async fn speak_is_refused_off_a_voice_road_for_an_unknown_emotion_and_handed_outside_its_round() {
  const WORDS: &str = "Written, since this road sends no voice note.";

  let owner = Owner::new(
    StandInSession::new("agent-a@agent", "unused").answering(&[""]).holding_send(1),
    Some(VOICE),
  )
  .await;

  owner
    .runner
    .of(AGENT)
    .instruct(OWNER, "Say it aloud.".to_owned(), None, None, vec![])
    .await;
  until("the message round working", || {
    owner.session.prompts().len() == 1 && owner.session.working()
  })
  .await;

  let unknown = sent(&owner, OWNER, speak(WORDS, Some("unknown"))).await;
  let off_road = sent(&owner, OWNER, speak(WORDS, None)).await;

  assert!(unknown["refusal"].as_str().unwrap().contains("unknown is not an emotion"), "{unknown}");
  assert!(off_road["refusal"].as_str().unwrap().contains("does not perform `voice`"), "{off_road}");

  owner.session.let_go();
  owner.over(1).await;

  let after = sent(&owner, OWNER, speak(WORDS, None)).await;

  assert!(after["handed"].is_i64(), "outside its round the words are handed: {after}");
  assert!(voice_notes(&owner).is_empty());
  assert!(texts(&owner).is_empty(), "the round's own text went out as no line");
  assert!(owner.standing.voice.briefed().iter().all(|one| one.kind != "speech"));
}

// A speaking round, and a room on the record with a chat service beside it that the agent answers.
async fn record_room() -> Owner {
  record_room_sounding(&[]).await
}

// The same, the voice notes of `alerted` heard with notification sounds.
async fn record_room_sounding(alerted: &[&str]) -> Owner {
  let owner = round_read_on(None, alerted).await;
  let receiver = owner.standing.receiver.clone();

  owner
    .scratch
    .run(
      r#"INSERT INTO "room_supervisors" ("chat_id", "supervisor") VALUES ($1, $2)"#,
      vec![ROOM.into(), AGENT.into()],
    )
    .await;
  providers::choose(receiver.db(), ROOM, &["record".to_owned(), "road-a".to_owned()])
    .await
    .unwrap();
  *owner.standing.voice.state.lock().unwrap() = "waiting".to_owned();

  owner
}

// A `speak` into that room from a round read on `via`, which answers without waiting for its sound.
async fn said_into(owner: &Owner, via: &str, words: &str) -> Value {
  spoken_into(owner, via, speak(words, None)).await
}

async fn spoken_into(owner: &Owner, via: &str, act: Act) -> Value {
  let asker = Asker {
    room: Some(ROOM),
    via: Some(via.to_owned()),
    agent_name: Some(AGENT.to_owned()),
    by: Some(format!("chat:{OWNER}")),
    ..Asker::default()
  };

  tokio::time::timeout(Duration::from_secs(5), sent_with(owner, asker, act))
    .await
    .expect("speak waited for its sound, so it did not go out on the record")
}

// The room's messages as a screen reads them.
async fn shown(owner: &Owner) -> Vec<Value> {
  let page = bmo_receiver::receiver::reads::latest(owner.scratch.db(), ROOM, 10).await.unwrap();

  page.iter().map(|message| serde_json::to_value(message).unwrap()).collect()
}

// The sounds kept with that room's messages, each by its message.
async fn sounds(owner: &Owner) -> Vec<String> {
  let sql = format!(
    r#"SELECT "message_id"::text FROM "collected_items" WHERE "chat_id" = {ROOM} AND "kind" = 'audio'"#
  );

  owner.scratch.texts(&sql).await
}

#[tokio::test]
async fn in_a_record_room_speak_shows_its_words_at_once_and_adds_the_sound_to_the_same_message() {
  words_stand_before_the_sound("record").await;
}

#[tokio::test]
async fn a_round_read_on_a_chat_service_speaks_into_a_record_room_without_waiting_for_the_sound() {
  words_stand_before_the_sound("road-a").await;
}

// The road of the round's own room is not the road of the room it speaks into.
#[tokio::test]
async fn a_line_said_into_another_room_takes_that_rooms_own_road_not_the_rounds() {
  let owner = round_read_on(Some("record"), &[]).await;
  let db = owner.standing.receiver.db().clone();

  owner
    .scratch
    .run(
      r#"INSERT INTO "room_supervisors" ("chat_id", "supervisor") VALUES ($1, $2)"#,
      vec![ROOM.into(), AGENT.into()],
    )
    .await;
  providers::choose(&db, ROOM, &["road-a".to_owned(), "record".to_owned()]).await.unwrap();

  // As the tool asks it: the room it names, with no road since it is not the round's own.
  let asker = Asker {
    room: Some(ROOM),
    agent_name: Some(AGENT.to_owned()),
    by: Some(format!("chat:{OWNER}")),
    ..Asker::default()
  };
  let said = sent_with(&owner, asker, say("To the other room.")).await;

  assert!(said.get("refusal").is_none(), "{said}");
  assert_eq!(texts(&owner), ["To the other room."]);
  assert_eq!(
    owner
      .scratch
      .texts(&format!(r#"SELECT "via" FROM "messages" WHERE "chat_id" = {ROOM}"#))
      .await,
    ["road-a"]
  );
  owner.session.let_go();
}

#[tokio::test]
async fn a_voice_note_and_a_sound_file_sent_with_a_caption_into_a_record_room_stay_one_message_each() {
  const OGG: &[u8] = b"OggS-sound";

  let owner = record_room().await;
  let folder = tempfile::tempdir().unwrap();
  let note = folder.path().join("note.ogg");

  std::fs::write(&note, OGG).unwrap();
  owner.standing.agency.grounding(1, &[folder.path()]);
  owner.standing.web.admin("1".to_owned());

  let mut agent = voiced(Some(VOICE));

  agent.row.insert("ownerAccount".to_owned(), json!(1));
  owner.standing.agency.registering(vec![agent]);

  let voice = Act::Voice(VoiceInput {
    chat: None,
    via: None,
    path: note.to_string_lossy().into_owned(),
    caption: Some("Read with the sound".to_owned()),
    said: Some("what the sound says".to_owned()),
    transcript: None,
    reply_to: None,
    as_is: vec![],
  });
  let file = Act::File(FileInput {
    chat: None,
    via: None,
    files: vec![FileToSend {
      path: note.to_string_lossy().into_owned(),
      name: None,
    }],
    caption: Some("The file and its words".to_owned()),
    reply_to: None,
    owner_message: None,
    item: None,
    as_is: vec![],
  });

  for (count, act, words) in [(1, voice, "Read with the sound"), (2, file, "The file and its words")] {
    let said = spoken_into(&owner, "record", act).await;

    assert!(said.get("refusal").is_none(), "{said}");

    let messages = shown(&owner).await;

    assert_eq!(messages.len(), count, "{messages:#?}");

    let last = &messages[count - 1];

    assert!(last["text"].as_str().unwrap().contains(words), "{last}");
    assert!(!last["text"].as_str().unwrap().contains("what the sound says"), "{last}");
    assert_eq!(last["fileState"], Value::Null);
    assert!(sounds(&owner).await.contains(&last["messageId"].to_string()));
  }
  owner.session.let_go();
}

// A voice note with words, asked from the record room's own round, and the folder its sound stands in.
fn captioned_note() -> (Act, tempfile::TempDir) {
  let folder = tempfile::tempdir().unwrap();
  let note = folder.path().join("note.ogg");

  std::fs::write(&note, b"OggS-sound").unwrap();

  let act = Act::Voice(VoiceInput {
    chat: None,
    via: None,
    path: note.to_string_lossy().into_owned(),
    caption: Some("Read with the sound".to_owned()),
    said: None,
    transcript: None,
    reply_to: None,
    as_is: vec![],
  });

  (act, folder)
}

#[tokio::test]
async fn a_record_room_that_cannot_keep_a_captioned_file_takes_the_line_back_and_refuses() {
  let owner = record_room().await;
  let (act, _folder) = captioned_note();

  keeping_no_files(&owner.scratch).await;

  let said = spoken_into(&owner, "record", act).await;
  let refusal = said["refusal"].as_str().unwrap_or_default();

  assert!(refusal.contains("the line was taken back"), "{said}");
  assert!(!said.to_string().contains("Said"), "{said}");

  let standing = format!(
    r#"SELECT "message_id"::text FROM "messages" WHERE "chat_id" = {ROOM} AND "deleted_at" IS NULL"#
  );

  assert!(owner.scratch.texts(&standing).await.is_empty());
  assert!(voice_notes(&owner).is_empty(), "nothing goes on of a line taken back");
  owner.session.let_go();
}

#[tokio::test]
async fn a_service_that_turns_a_message_down_fails_a_file_send_and_not_a_say() {
  let owner = record_room().await;
  let (act, _folder) = captioned_note();

  owner.chat.refusing_sends(400, None);

  let said = spoken_into(&owner, "record", say("Words alone.")).await;

  assert!(said.get("refusal").is_none(), "{said}");

  let said = spoken_into(&owner, "record", act).await;
  let refusal = said["refusal"].as_str().unwrap_or_default();

  assert!(refusal.contains("road-a did not take it"), "{said}");
  assert!(said["lines"].to_string().contains("Said"), "the message stands: {said}");
  owner.session.let_go();
}

async fn words_stand_before_the_sound(via: &str) {
  const WORDS: &str = "Here before my voice is.";

  let owner = record_room().await;
  let said = said_into(&owner, via, WORDS).await;

  assert!(said.get("refusal").is_none(), "{said}");

  let before = shown(&owner).await;

  assert_eq!(before.len(), 1, "{before:#?}");
  assert!(before[0]["text"].as_str().unwrap().ends_with(WORDS), "{before:#?}");
  assert!(sounds(&owner).await.is_empty(), "no sound is made yet");
  assert_eq!(before[0]["fileState"], "gathering", "the line's mark reads as a sound on its way");
  assert_eq!(owner.standing.voice.lines(), [(1, before[0]["messageId"].as_i64().unwrap())]);
  assert!(
    voice_notes(&owner).is_empty() && texts(&owner).is_empty(),
    "nothing goes on before the sound"
  );

  *owner.standing.voice.state.lock().unwrap() = "done".to_owned();
  until("the sound carried on", || !voice_notes(&owner).is_empty()).await;

  let after = shown(&owner).await;

  assert_eq!(after.len(), 1, "{after:#?}");
  assert_eq!(sounds(&owner).await, [after[0]["messageId"].to_string()]);
  assert_eq!(after[0]["text"], before[0]["text"]);
  assert_eq!(after[0]["fileState"], Value::Null);
  assert_eq!(voice_notes(&owner), [(FileBody::Inline(stand_in_sound(1)), WORDS.to_owned())]);
  owner.session.let_go();
}

#[tokio::test]
async fn in_a_record_room_words_whose_sound_fails_are_left_written_and_carried_so() {
  const WORDS: &str = "This one never gets a sound.";

  let owner = record_room().await;
  let said = said_into(&owner, "record", WORDS).await;

  assert!(said.get("refusal").is_none(), "{said}");

  *owner.standing.voice.state.lock().unwrap() = "failed".to_owned();
  until("the words carried on", || !texts(&owner).is_empty()).await;

  let after = shown(&owner).await;

  assert_eq!(after.len(), 1, "{after:#?}");
  assert_eq!(after[0]["text"], WORDS);
  assert_eq!(after[0]["fileState"], Value::Null);
  assert!(sounds(&owner).await.is_empty());
  assert_eq!(texts(&owner), [WORDS.to_owned()]);
  assert!(voice_notes(&owner).is_empty());

  let told = tokio::time::timeout(Duration::from_secs(5), async {
    while tellings(&owner).await.len() != 1 {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  });

  told.await.expect("the agent was not told its words stayed written");
  owner.session.let_go();
}

// `speak` marked with a finished opening and a question before the sentence opening on "Shall I".
fn speak_marked(text: &str, spoken: Option<&str>) -> Act {
  speak_asking(text, spoken, "Shall I")
}

// The same, the question before the sentence opening on `asked`.
fn speak_asking(text: &str, spoken: Option<&str>, asked: &str) -> Act {
  let mark = |sound, before: Option<&str>| AlertMark {
    sound,
    before: before.map(str::to_owned),
  };

  Act::Speak(SpeakInput {
    chat: None,
    via: None,
    text: text.to_owned(),
    spoken: spoken.map(str::to_owned),
    language: None,
    emotion: None,
    reply_to: None,
    as_is: vec![],
    alerts: vec![mark(Alert::Done, None), mark(Alert::Question, Some(asked))],
    laughs: None,
    cries: None,
    about: None,
    urgent: false,
  })
}

#[tokio::test]
async fn a_named_agents_voice_note_is_asked_with_its_sounds_placed_in_the_words_said_and_no_other_agents() {
  const WRITTEN: &str = "The PR is merged and every check has passed.";
  const SPOKEN: &str = "The pee are is merged and every check has passed.";
  const ASKED: &str = "Shall I put it live now?";

  let (written, spoken) = (format!("{WRITTEN} {ASKED}"), format!("{SPOKEN} {ASKED}"));

  for (alerted, heard) in [(vec!["agent-b"], false), (vec![AGENT], true)] {
    let owner = round_read_on(None, &alerted).await;

    for act in [speak_marked(&written, None), speak_marked(&written, Some(&spoken))] {
      let said = sent(&owner, OWNER, act).await;

      assert!(said.get("refusal").is_none(), "{said}");
    }

    let asked: Vec<_> = speeches(&owner).into_iter().map(|one| one.alerts).collect();
    let placed = |before: &str| {
      let alert = |sound: &str, at| BriefingAlert {
        sound: sound.to_owned(),
        at,
      };

      if heard { vec![alert("done", 0), alert("question", before.len() + 1)] } else { vec![] }
    };

    assert_eq!(asked, [placed(WRITTEN), placed(SPOKEN)]);
    owner.session.let_go();
  }
}

#[tokio::test]
async fn a_sound_stands_before_the_sentence_its_agent_named_with_dashes_in_the_words_said() {
  const FIRST: &str = "The nightly backup of both disks ran to its end.";
  const NAMED: &str = "The new disk \u{2014} the big one \u{2014} is";

  let said: toml::Table =
    include_str!("../fixtures/alerts-korean.toml").parse().expect("the fixture is TOML");
  let [first, dashed, opening] =
    ["first", "dashed", "dashed_opening"].map(|key| said[key].as_str().expect("words"));
  let written = format!("{FIRST} {NAMED} here. Shall I put it in?");
  let spoken = format!("{first} {dashed}");
  let owner = round_read_on(None, &[AGENT]).await;

  // Words not in the voice's language are said as the spoken words in it.
  for (languages, act) in [
    ([None, None, None], speak_asking(&written, None, NAMED)),
    ([Some("en"), Some("ko"), None], speak_asking(&written, Some(&spoken), opening)),
  ] {
    holds(&owner, languages);

    let answer = sent(&owner, OWNER, act).await;

    assert!(answer.get("refusal").is_none(), "{answer}");
  }

  let asked: Vec<_> = speeches(&owner)
    .into_iter()
    .map(|one| {
      assert!(!one.text.contains('\u{2014}'), "the dashes are replaced: {}", one.text);

      one.alerts.into_iter().map(|alert| (alert.sound, alert.at)).collect::<Vec<_>>()
    })
    .collect();
  let sounds =
    |first: &str| vec![("done".to_owned(), 0), ("question".to_owned(), first.chars().count() + 1)];

  assert_eq!(asked, [sounds(FIRST), sounds(first)]);
  owner.session.let_go();
}

#[tokio::test]
async fn words_with_sounds_a_voice_engine_does_not_know_go_out_once_written() {
  const WORDS: &str = "The change is merged and every check has passed. Shall I put it live now?";

  // On the chat service's own road, then in a room on the record that carries on to it.
  for recorded in [false, true] {
    let owner = record_room_sounding(&[AGENT]).await;

    owner.standing.voice.knowing_no_alerts.store(true, Ordering::SeqCst);

    let act = speak_marked(WORDS, None);
    let said = if recorded {
      spoken_into(&owner, "record", act).await
    } else {
      sent(&owner, OWNER, act).await
    };

    assert!(said.get("refusal").is_none(), "{said}");
    until("the words on the road", || !texts(&owner).is_empty()).await;

    if recorded {
      let kept = shown(&owner).await;

      assert_eq!(kept.len(), 1, "{kept:#?}");
      assert_eq!((&kept[0]["text"], &kept[0]["fileState"]), (&json!(WORDS), &Value::Null));
      assert!(sounds(&owner).await.is_empty());
    }

    owner.session.let_go();
    owner.over(1).await;

    assert!(speeches(&owner).is_empty(), "the engine took none");
    assert_eq!(texts(&owner), [WORDS]);
    assert!(voice_notes(&owner).is_empty());
  }
}

// A live talk of `supervisor`'s held in that room.
fn talks(owner: &Owner, supervisor: &str) {
  talks_in(&owner.standing, ROOM, supervisor);
}

fn talks_in(standing: &Standing, room: i64, supervisor: &str) {
  standing.receiver.live_talks().open(
    1,
    Talk {
      key: String::new(),
      room,
      account: 42,
      supervisor: supervisor.to_owned(),
      sender_id: 1,
      name: "Someone".to_owned(),
      said_by: SaidBy::Room,
      called: vec![],
      heard_last: None,
      order: Default::default(),
      floor: bmo_receiver::chat::talk_floor::Floor::new(false),
    },
  );
}

// The same, held with the agent that speaks.
fn open_talk(owner: &Owner) {
  talks(owner, AGENT);
}

#[tokio::test]
async fn in_a_room_a_live_talk_is_held_in_no_agent_s_words_are_heard_after_an_opening_sound() {
  const SAID: &str = "The change is merged and every check has passed.";

  for supervisor in [AGENT, "agent-b"] {
    let owner = record_room_sounding(&[AGENT]).await;
    let words = format!("{SAID} Shall I put it live now?");

    talks(&owner, supervisor);
    spoken_into(&owner, "record", speak_marked(&words, None)).await;
    let spans = talk_lane::spans(&owner.standing.receiver);
    owner.standing.receiver.live_talks().close(ROOM, 1, 42, false, spans);
    spoken_into(&owner, "record", speak_marked(&words, None)).await;

    let heard: Vec<_> = speeches(&owner).into_iter().map(|one| one.alerts).collect();
    let alert = |sound: &str, at| BriefingAlert {
      sound: sound.to_owned(),
      at,
    };
    let question = alert("question", SAID.len() + 1);

    assert_eq!(
      heard,
      [vec![question.clone()], vec![alert("done", 0), question]],
      "in a talk of {supervisor}'s, then after it"
    );
    owner.session.let_go();
  }
}

// How the talk stands as its web lets it go.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stands {
  Answered,
  Resting,
  LeftToTheWorkingLane,
}

#[tokio::test]
async fn while_a_talk_s_reconnect_is_awaited_no_words_are_heard_after_an_opening_sound_and_after_it_they_are()
 {
  const OTHER: &str = "agent-b";
  const SAID: &str = "The change is merged and every check has passed.";
  const NEVER: Duration = Duration::from_secs(600);
  const SOON: Duration = Duration::from_millis(50);

  let alert = |sound: &str, at| BriefingAlert {
    sound: sound.to_owned(),
    at,
  };
  let question = || alert("question", SAID.len() + 1);

  for stands in [Stands::Answered, Stands::Resting, Stands::LeftToTheWorkingLane] {
    for (grace, heard) in [(NEVER, vec![question()]), (SOON, vec![alert("done", 0), question()])] {
      let owner = record_room_sounding(&[AGENT]).await;
      let idle = if stands == Stands::Resting { SOON } else { NEVER };
      let receiver = owner.standing.receiver.clone().keeping_talks_for(grace, idle);
      let lanes = receiver.talk_lanes();
      let mut talked_to = registration(OTHER, "Agent B", vec![], None);

      talked_to.row.insert("liveAnswer".to_owned(), json!("separate"));
      owner.standing.agency.registering(vec![voiced(Some(VOICE)), talked_to]);
      talk_lane::opened(&receiver, ROOM, OTHER, 1, 1).await;

      match stands {
        Stands::Answered => {}
        Stands::Resting => until("the rest", || !lanes.answers(ROOM, OTHER)).await,
        Stands::LeftToTheWorkingLane => {
          lanes.failed(ROOM, OTHER, false);
          assert_eq!(lanes.failed(ROOM, OTHER, false), Some(Next::Working));
        }
      }

      talk_lane::closed(&receiver, ROOM, grace);

      if grace == SOON {
        until("the reconnect given up", || !lanes.awaited(ROOM)).await;
      }

      let words = format!("{SAID} Shall I put it live now?");

      spoken_into(&owner, "record", speak_marked(&words, None)).await;

      let asked: Vec<_> = speeches(&owner).into_iter().map(|one| one.alerts).collect();

      assert_eq!(asked, [heard], "{stands:?}, its web awaited for {grace:?}");
      owner.session.let_go();
    }
  }
}

// The voice engine says none of the written words' code block, and the spoken words as they stand.
#[tokio::test]
async fn a_question_after_a_code_block_alone_has_no_sound_in_a_live_talk_but_after_the_words_said_for_it() {
  const BLOCK: &str = "```sh\ngit merge --no-ff the-branch-of-the-change\n```\n";
  const SAID: &str = "The change is merged and every check has passed.";
  const ASKED: &str = "Shall I put it live now?";

  let owner = record_room_sounding(&[AGENT]).await;
  let (written, spoken) = (format!("{BLOCK}{ASKED}"), format!("{SAID} {ASKED}"));

  talks(&owner, AGENT);

  for spoken in [None, Some(spoken.as_str())] {
    spoken_into(&owner, "record", speak_marked(&written, spoken)).await;
  }

  let heard: Vec<_> = speeches(&owner).into_iter().map(|one| one.alerts).collect();
  let question = BriefingAlert {
    sound: "question".to_owned(),
    at: SAID.len() + 1,
  };

  assert_eq!(heard, [vec![], vec![question]]);
  owner.session.let_go();
}

#[tokio::test]
async fn words_said_in_a_live_talk_go_to_the_live_voice_service_for_the_talks_account() {
  let owner = record_room_sounding(&[AGENT]).await;
  let mut live = voiced(Some(VOICE));

  live.row.insert("liveVoice".to_owned(), json!(7));
  owner.standing.agency.registering(vec![live]);
  said_into(&owner, "record", "Before the talk.").await;
  talks(&owner, AGENT);
  said_into(&owner, "record", "In the talk.").await;

  let speeches = speeches(&owner);
  let asked: Vec<_> = speeches.iter().map(|one| (one.service, one.service_account)).collect();
  let sounds: Vec<_> = speeches.iter().map(|one| one.alerts.len()).collect();

  assert_eq!(asked, [(None, None), (Some(7), Some(42))]);
  assert_eq!(sounds, [1, 0], "a registered service's sound has none joined into it");

  let checked: Vec<_> = owner.standing.voice.converted().into_iter().map(|one| one.voice_name).collect();

  assert_eq!(
    checked,
    [Some(VOICE.to_owned()), None],
    "a service's words are not held to the engine's own voice"
  );

  needing_spoken(&owner, "write the whole line in spoken");

  let (written, _) = unread("ja");
  let refused = said_into(&owner, "record", &written).await;

  assert_eq!(refused["refusal"].as_str(), Some("write the whole line in spoken"), "{refused}");
  assert_eq!(self::speeches(&owner).len(), 2);
  owner.session.let_go();
}

// What the screens were told of speech not heard, without the stream's own numbering.
fn unsaid(owner: &Owner) -> Vec<Value> {
  let mut told = owner.standing.heard.events("speech-unsaid");

  for event in &mut told {
    event.as_object_mut().unwrap().retain(|key, _| key != "id" && key != "at");
  }

  told
}

// Every line said into the room has been carried as far as it goes.
async fn carried_on(owner: &Owner) {
  owner.standing.receiver.sends().done().await;
}

// Words said into the record room whose speech ends as `state`, once they are carried on written.
async fn left_written(owner: &Owner, state: &str) -> Value {
  said_into(owner, "record", "Never heard.").await;
  *owner.standing.voice.state.lock().unwrap() = state.to_owned();
  carried_on(owner).await;

  shown(owner).await[0]["messageId"].clone()
}

#[tokio::test]
async fn a_live_talk_is_told_the_engines_code_of_a_speech_it_refuses() {
  let owner = record_room().await;

  open_talk(&owner);
  *owner.standing.voice.declining.lock().unwrap() = Some("bad-request".to_owned());
  said_into(&owner, "record", "Never heard.").await;
  carried_on(&owner).await;

  assert_eq!(texts(&owner), Vec::<String>::new(), "a live talk's words stay in the room");
  assert_eq!(shown(&owner).await[0]["text"], "Never heard.");
  assert_eq!(
    unsaid(&owner),
    [json!({ "type": "speech-unsaid", "chatId": ROOM, "messageId": null, "code": "bad-request" })]
  );
  owner.session.let_go();
}

// `speak` of words that laugh, the laugh named.
fn speak_laughing(text: &str, spoken: Option<&str>) -> Act {
  let Act::Speak(input) = speak(text, None) else { unreachable!() };

  Act::Speak(SpeakInput {
    spoken: spoken.map(str::to_owned),
    laughs: Some(vec!["hehe".to_owned()]),
    cries: Some(vec![]),
    ..input
  })
}

#[tokio::test]
async fn the_engine_is_handed_the_laughter_a_call_names_and_the_room_keeps_the_words() {
  const WORDS: &str = "The change is merged, hehe";

  let owner = speaking_round().await;
  let said = sent(&owner, OWNER, speak_laughing(WORDS, Some(WORDS))).await;

  assert!(said.get("refusal").is_none(), "{said}");

  let checked: Vec<_> = owner
    .standing
    .voice
    .converted()
    .into_iter()
    .map(|one| (one.laughs, one.cries))
    .collect();

  owner.session.let_go();
  owner.over(1).await;

  let named = (Some(vec!["hehe".to_owned()]), Some(vec![]));
  let briefed: Vec<_> = speeches(&owner).into_iter().map(|one| (one.laughs, one.cries)).collect();

  assert_eq!((checked, briefed), (vec![named.clone()], vec![named]));
  assert_eq!(voice_notes(&owner)[0].1, WORDS);
}

#[tokio::test]
async fn words_with_nothing_to_say_stand_written_and_a_live_talk_is_told_nothing() {
  let owner = record_room().await;

  open_talk(&owner);
  *owner.standing.voice.refusing.lock().unwrap() =
    Some(("nothing-said".to_owned(), "nothing to say".to_owned()));
  *owner.standing.voice.declining.lock().unwrap() = Some("nothing-said".to_owned());

  let said = spoken_into(&owner, "record", speak_laughing("hehe", Some("hehe"))).await;

  assert!(said.get("refusal").is_none(), "{said}");
  carried_on(&owner).await;

  assert_eq!(shown(&owner).await[0]["text"], "hehe");
  assert_eq!(texts(&owner), Vec::<String>::new());
  assert!(unsaid(&owner).is_empty());
  owner.session.let_go();
}

#[tokio::test]
async fn a_live_talk_is_told_which_line_lost_a_speech_that_failed_after_it_was_taken() {
  let owner = record_room().await;

  open_talk(&owner);

  let line = left_written(&owner, "failed").await;

  assert_eq!(
    unsaid(&owner),
    [json!({ "type": "speech-unsaid", "chatId": ROOM, "messageId": line, "code": "speaking-failed" })]
  );
  owner.session.let_go();
}

#[tokio::test]
async fn a_stopped_speech_tells_a_live_talk_nothing() {
  let owner = record_room().await;

  open_talk(&owner);
  left_written(&owner, "stopped").await;

  assert!(unsaid(&owner).is_empty());
  owner.session.let_go();
}

#[tokio::test]
async fn a_room_with_no_live_talk_is_told_nothing_of_a_speech_that_failed() {
  let owner = record_room().await;

  left_written(&owner, "failed").await;

  assert!(unsaid(&owner).is_empty());
  owner.session.let_go();
}

#[tokio::test]
async fn a_live_talk_is_told_once_of_a_speech_refused_for_its_sounds_and_the_words_stand_once_written() {
  const WORDS: &str = "The change is merged and every check has passed. Shall I put it live now?";

  let owner = record_room_sounding(&[AGENT]).await;

  open_talk(&owner);
  owner.standing.voice.knowing_no_alerts.store(true, Ordering::SeqCst);

  let said = spoken_into(&owner, "record", speak_marked(WORDS, None)).await;

  assert!(said.get("refusal").is_none(), "{said}");
  carried_on(&owner).await;
  owner.session.let_go();
  owner.over(1).await;

  let kept: Vec<Value> = shown(&owner).await.iter().map(|line| line["text"].clone()).collect();

  assert_eq!(kept, [WORDS]);
  assert_eq!(texts(&owner), Vec::<String>::new());
  assert!(voice_notes(&owner).is_empty());
  assert_eq!(
    unsaid(&owner),
    [json!({ "type": "speech-unsaid", "chatId": ROOM, "messageId": null, "code": "bad-request" })]
  );
}

#[tokio::test]
async fn a_sound_whose_sentence_is_not_in_the_words_is_let_go_and_a_live_talk_hears_them_told_nothing() {
  const WORDS: &str = "The change is merged and every check has passed.";

  let owner = record_room_sounding(&[AGENT]).await;

  open_talk(&owner);
  *owner.standing.voice.state.lock().unwrap() = "done".to_owned();

  let said = spoken_into(&owner, "record", speak_marked(WORDS, None)).await;

  assert!(said.get("refusal").is_none(), "{said}");
  carried_on(&owner).await;

  let asked: Vec<_> = speeches(&owner).into_iter().map(|one| one.alerts).collect();

  assert_eq!(asked, [vec![]]);
  assert_eq!(sounds(&owner).await.len(), 1);
  assert!(owner.chat.sent().is_empty(), "{:?}", owner.chat.sent());
  assert!(unsaid(&owner).is_empty());
  owner.session.let_go();
}

fn words(key: &str) -> String {
  let fixture: Value = serde_json::from_str(include_str!("../fixtures/output-language.json")).unwrap();

  fixture["round"][key].as_str().unwrap().to_owned()
}

// The agent held to these message, voice and briefing languages from its next send on.
fn holds(owner: &Owner, languages: [Option<&str>; 3]) {
  let mut agent = voiced(Some(VOICE));

  for (setting, language) in ["messageLanguage", "voiceLanguage", "briefingLanguage"].iter().zip(languages)
  {
    agent.row.insert((*setting).to_owned(), json!(language));
  }

  owner.standing.agency.registering(vec![agent]);
}

fn refusal(answer: &Value) -> &str {
  answer["refusal"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn words_said_aloud_in_another_language_than_the_voice_s_are_said_only_as_spoken_words_in_it() {
  let (foreign, spoken) = (words("foreign"), words("written"));
  let owner = speaking_round().await;

  holds(&owner, [Some("en"), Some("ko"), None]);

  let unspoken = sent(&owner, OWNER, speak(&foreign, None)).await;

  assert!(refusal(&unspoken).contains("`spoken`"), "{unspoken}");

  let wrong = sent(&owner, OWNER, speak_as(&foreign, &foreign)).await;

  assert!(refusal(&wrong).contains(&foreign), "{wrong}");

  let written = sent(&owner, OWNER, speak(&spoken, None)).await;

  assert!(
    refusal(&written).contains(&spoken),
    "the note's words keep the message language: {written}"
  );

  let kept = Act::Speak(SpeakInput {
    chat: None,
    via: None,
    text: foreign.clone(),
    spoken: None,
    language: None,
    emotion: None,
    reply_to: None,
    as_is: vec![foreign.clone()],
    alerts: vec![],
    laughs: None,
    cries: None,
    about: None,
    urgent: false,
  });

  for act in [speak_as(&foreign, &spoken), kept] {
    let said = sent(&owner, OWNER, act).await;

    assert!(said.get("refusal").is_none(), "{said}");
  }

  let checked: Vec<_> =
    owner.standing.voice.converted().into_iter().map(|one| (one.text, one.spoken)).collect();

  owner.session.let_go();
  owner.over(1).await;

  let speeches: Vec<_> =
    speeches(&owner).into_iter().map(|one| (one.text, one.spoken, one.language)).collect();

  assert_eq!(
    speeches,
    [
      (spoken.clone(), None, Some("ko".to_owned())),
      (foreign.clone(), None, Some("en".to_owned()))
    ],
    "words kept as they are take the rooms' language where they are written in it"
  );

  assert_eq!(
    checked,
    [(spoken.clone(), None), (foreign.clone(), None)],
    "what is checked is what goes out"
  );
  assert_eq!(voice_notes(&owner)[0].1, foreign);
}

#[tokio::test]
async fn a_sound_file_goes_out_only_with_a_transcript_in_the_voice_language() {
  let (foreign, written) = (words("foreign"), words("written"));
  let owner = speaking_round().await;

  holds(&owner, [None, Some("ko"), None]);

  let note = |transcript: Option<&String>| {
    Act::Voice(VoiceInput {
      chat: None,
      via: None,
      path: "/nonexistent/note.ogg".to_owned(),
      caption: None,
      said: None,
      transcript: transcript.cloned(),
      reply_to: None,
      as_is: vec![],
    })
  };
  let untold = sent(&owner, OWNER, note(None)).await;

  assert!(refusal(&untold).contains("transcript"), "{untold}");

  let other = sent(&owner, OWNER, note(Some(&foreign))).await;

  assert!(refusal(&other).contains(&foreign), "{other}");

  let held = sent(&owner, OWNER, note(Some(&written))).await;

  assert!(
    refusal(&held).contains("no file"),
    "the transcript passes and the file is looked for: {held}"
  );
  owner.session.let_go();
}

// A notice round of an agent whose briefings are held to Korean, its line said in English; the line's number.
async fn line_read_in_korean(owner: &Owner) -> i64 {
  holds(owner, [None, None, Some("ko")]);
  notice_round(owner).await;

  let said = sent(owner, OWNER, say(&words("foreign"))).await;

  assert!(said.get("refusal").is_none(), "{said}");
  last_message(owner).await
}

fn notices() -> StandInSession {
  StandInSession::new("agent-a@agent", "unused").answering(&[""]).holding_send(1)
}

#[tokio::test]
async fn a_line_s_opening_is_translated_into_the_briefing_language_before_it_is_read() {
  let owner = Owner::new(notices(), Some(VOICE)).await;

  *owner.standing.gate.reading.lock().unwrap() = Some(words("written"));
  line_read_in_korean(&owner).await;
  owner.session.let_go();
  owner.over(1).await;
  until("the summary handed over", || !owner.standing.voice.briefed().is_empty()).await;

  let briefed = &owner.standing.voice.briefed()[0];

  assert_eq!((briefed.text.clone(), briefed.language.as_deref()), (words("written"), Some("ko")));
  assert_eq!(
    *owner.standing.gate.translated.lock().unwrap(),
    [("ko".to_owned(), vec![words("foreign")])]
  );
}

#[tokio::test]
async fn words_that_cannot_be_translated_are_not_read_and_a_reading_follows_the_language_as_it_stands() {
  let owner = Owner::new(notices(), Some(VOICE)).await;
  let line = line_read_in_korean(&owner).await;
  let refused = sent(&owner, OWNER, brief(BriefKind::Summary, line, &words("foreign"), None, None)).await;

  assert!(refusal(&refused).contains(&words("foreign")), "{refused}");
  owner.session.let_go();
  owner.over(1).await;
  until("the translation asked", || !owner.standing.gate.translated.lock().unwrap().is_empty()).await;

  let (status, body) = reading_post(&owner, line).await;

  assert_eq!(
    (status, body["code"].as_str()),
    (StatusCode::BAD_GATEWAY, Some("untranslated")),
    "{body}"
  );
  assert!(owner.standing.voice.briefed().is_empty(), "nothing is read in another language");

  *owner.standing.gate.reading.lock().unwrap() = Some(words("written"));

  for _ in 0..2 {
    assert_eq!(reading_post(&owner, line).await.0, StatusCode::OK);
  }

  assert_eq!(owner.standing.voice.briefed().len(), 1, "a reading in the language stands");

  holds(&owner, [None, None, Some("en")]);
  assert_eq!(reading_post(&owner, line).await.0, StatusCode::OK);

  let read: Vec<_> =
    owner.standing.voice.briefed().into_iter().map(|one| (one.text, one.language)).collect();

  assert_eq!(
    read,
    [(words("written"), Some("ko".to_owned())), (words("foreign"), Some("en".to_owned()))]
  );
}

#[tokio::test]
async fn a_full_brief_replaces_a_standing_reading_in_another_language() {
  let owner = Owner::new(notices(), Some(VOICE)).await;
  let line = line_read_in_korean(&owner).await;

  for (language, script) in [("ko", words("written")), ("en", words("foreign"))] {
    holds(&owner, [None, None, Some(language)]);

    let made = sent(&owner, OWNER, brief(BriefKind::Full, line, &script, None, None)).await;

    assert!(made.get("refusal").is_none(), "{made}");
  }

  assert_eq!(owner.standing.voice.briefed().len(), 2);
  owner.session.let_go();
}

// Every telling that words were not said aloud, as its agent, lane and words.
async fn tellings(owner: &Owner) -> Vec<String> {
  owner
    .scratch
    .texts(
      r#"SELECT "agent" || '|' || "publisher" || '|' || COALESCE("lane", 'room') || '|' || "text"
         FROM "instructions" WHERE "kind" LIKE 'speech-unsaid:%' ORDER BY "id""#,
    )
    .await
}

#[tokio::test]
async fn an_agent_is_told_once_that_its_words_stayed_written_until_it_is_heard_again() {
  let owner = speaking_round().await;
  let engine = &owner.standing.voice;
  let fails = |state: &str, why: &str| {
    *engine.state.lock().unwrap() = state.to_owned();
    *engine.failure.lock().unwrap() = Some(why.to_owned());
  };

  fails("stopped", "");
  sent(&owner, OWNER, speak("Stopped before it was heard.", None)).await;
  assert!(tellings(&owner).await.is_empty(), "a stopped speech is nobody's failure");

  fails("failed", "The reader was not up.");
  sent(&owner, OWNER, speak("The first one left written.", None)).await;
  assert_eq!(texts(&owner).len(), 2, "the words are in the room");

  sent(&owner, OWNER, speak("The second one left written.", None)).await;

  let told = tellings(&owner).await;

  assert_eq!(told.len(), 1, "{told:#?}");
  assert!(told[0].starts_with(&format!("{AGENT}|voice|room|")), "{}", told[0]);
  assert!(told[0].contains("The reader was not up"), "{}", told[0]);

  *engine.state.lock().unwrap() = "done".to_owned();
  sent(&owner, OWNER, speak("Heard again.", None)).await;
  fails("failed", "The card stayed busy.");
  sent(&owner, OWNER, speak("Left written after being heard.", None)).await;

  let told = tellings(&owner).await;

  assert_eq!(told.len(), 2, "{told:#?}");
  assert!(told[1].contains("The card stayed busy"), "{}", told[1]);
  owner.session.let_go();
}

#[tokio::test]
async fn an_agent_in_a_live_talk_is_told_on_the_talks_lane_and_another_agents_telling_stays() {
  let owner = record_room().await;
  let receiver = owner.standing.receiver.clone();

  open_talk(&owner);
  tell_agent(&receiver, AGENT, ROOM, None, "the engine refused it").await;
  tell_agent(&receiver, "agent-b", ROOM, None, "the engine refused it").await;

  let told = owner
    .scratch
    .texts(
      r#"SELECT "agent" || ' ' || COALESCE("lane", 'room') FROM "instructions"
         WHERE "kind" LIKE 'speech-unsaid:%' AND "let_go" IS NULL ORDER BY "id""#,
    )
    .await;

  assert_eq!(told, [format!("{AGENT} live"), "agent-b room".to_owned()]);
  owner.session.let_go();
}

// The words handed over for a line, and the language they were named in.
type Said = (String, Option<String>);

fn handed(briefing: &NewBriefing) -> Said {
  (
    briefing.spoken.clone().unwrap_or_else(|| briefing.text.clone()),
    briefing.language.clone(),
  )
}

struct FourRoads {
  written: String,
  narrated: String,
  spoken: String,
}

fn four_roads() -> FourRoads {
  let fixture: toml::Table =
    include_str!("../fixtures/four-roads-korean.toml").parse().expect("the fixture is TOML");
  let read = |key: &str| fixture[key].as_str().expect("a string").to_owned();

  FourRoads {
    written: read("written"),
    narrated: read("narrated"),
    spoken: read("spoken"),
  }
}

// The line said with `speak`, in a live talk of the room or as a voice message, with how often the narrator was
// asked.
async fn said_with_speak(written: &str, narrator: &[&str], live: bool) -> (Said, usize) {
  let owner = speaking_round().await;

  narrating(&owner.standing, narrator);

  if live {
    talks_in(&owner.standing, OWNER, AGENT);
  }

  let answer = sent(&owner, OWNER, speak(written, None)).await;

  assert!(answer.get("refusal").is_none(), "{answer}");
  until("the speech taken", || !speeches(&owner).is_empty()).await;

  let said = handed(&speeches(&owner)[0]);

  owner.session.let_go();

  // A voice message's round ends in a summary of the same line, which asks the narrator nothing either.
  if !live {
    until("the round's summary handed over", || owner.standing.voice.briefed().len() == 2).await;
  }

  let asked = owner.standing.agency.narrated.lock().unwrap().len();

  (said, asked)
}

// The line said in a notice round nobody scripted, as its account's summary or read whole.
async fn said_in_a_notice_round(written: &str, narrator: &[&str], whole: bool) -> Said {
  let owner = held_notice_round(whole).await;

  narrating(&owner.standing, narrator);
  said(&owner, written).await;
  owner.session.let_go();
  owner.over(1).await;
  until("the line handed over", || !owner.standing.voice.briefed().is_empty()).await;

  handed(&owner.standing.voice.briefed()[0])
}

// The line read from its sound button: as the words asked for, and as the chip's full reading.
async fn said_by_the_button(written: &str, narrator: &[&str]) -> (Said, Said) {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let at = format!("/rooms/{ROOM}/messages/11/spoken-words");

  front.standing.agency.registering(vec![voiced(Some(VOICE))]);
  narrating(&front.standing, narrator);
  line(&scratch, 11, Some(AGENT), "Agent A").await;
  scratch
    .run(r#"UPDATE "messages" SET "text" = $1 WHERE "message_id" = 11"#, vec![written.into()])
    .await;

  let (status, body) = post(&front, &at, json!({})).await;

  assert_eq!(status, StatusCode::OK, "{body}");
  launch(&front, 11, 1).await;

  let words = (
    body["text"].as_str().expect("the words").to_owned(),
    body["language"].as_str().map(str::to_owned),
  );

  (words, handed(&front.standing.voice.briefed()[0]))
}

#[tokio::test]
async fn one_line_is_said_in_the_same_words_on_every_road_while_the_narrator_is_away() {
  let line = four_roads().written;
  let (live, _) = said_with_speak(&line, &[], true).await;
  let (note, _) = said_with_speak(&line, &[], false).await;
  let summary = said_in_a_notice_round(&line, &[], false).await;
  let whole = said_in_a_notice_round(&line, &[], true).await;
  let (button, reading) = said_by_the_button(&line, &[]).await;
  let every: [Said; 6] = std::array::from_fn(|_| (line.clone(), None));

  assert_eq!([live, note, summary, whole, reading, button], every);
}

#[tokio::test]
async fn only_the_roads_nobody_scripted_say_the_narrator_s_words() {
  let FourRoads {
    written, narrated, ..
  } = four_roads();
  // The button is asked twice, as the words and as the reading.
  let other = [narrated.as_str(), narrated.as_str()];
  let (live, live_asked) = said_with_speak(&written, &other, true).await;
  let (note, note_asked) = said_with_speak(&written, &other, false).await;
  let summary = said_in_a_notice_round(&written, &other, false).await;
  let whole = said_in_a_notice_round(&written, &other, true).await;
  let (button, reading) = said_by_the_button(&written, &other).await;
  let scripted: [Said; 2] = std::array::from_fn(|_| (written.clone(), None));
  let unscripted: [Said; 4] = std::array::from_fn(|_| (narrated.clone(), None));

  assert_eq!([live, note], scripted);
  assert_eq!(
    (live_asked, note_asked),
    (0, 0),
    "words said aloud already are not asked of the narrator"
  );
  assert_eq!([summary, whole, reading, button], unscripted);
}

#[tokio::test]
async fn a_line_already_said_keeps_the_language_it_was_said_in() {
  let owner = speaking_round().await;
  let answer = sent(&owner, OWNER, said_in(speak("Die Sicherung ist fertig.", None), "de")).await;

  assert!(answer.get("refusal").is_none(), "{answer}");
  owner.session.let_go();
  owner.over(1).await;

  until("the speech told its line", || !owner.standing.voice.lines().is_empty()).await;

  let message = owner.standing.voice.lines()[0].1;
  let words = spoken_words(&owner.standing.receiver, OWNER, message).await.expect("the line's words");

  assert_eq!(words.language.as_deref(), Some("de"));
  // The words are checked in that language before they are narrated, though they read as the rooms' does.
  let checked = owner.standing.voice.converted();
  assert!(!checked.is_empty());
  assert!(checked.iter().all(|one| one.language.as_deref() == Some("de")), "{checked:?}");
}

#[tokio::test]
async fn a_line_s_spoken_words_are_those_its_speech_kept_and_only_an_agent_s_line_has_any() {
  let FourRoads {
    written, spoken, ..
  } = four_roads();
  let owner = speaking_round().await;
  let answer = sent(&owner, OWNER, speak_as(&written, &spoken)).await;

  assert!(answer.get("refusal").is_none(), "{answer}");
  owner.session.let_go();
  owner.over(1).await;

  until("the round's summary handed over", || owner.standing.voice.briefed().len() == 2).await;

  let message = owner.standing.voice.lines()[0].1;
  let kept = spoken_words(&owner.standing.receiver, OWNER, message).await.expect("the kept words");

  assert_eq!(kept.text, spoken);
  assert!(owner.standing.agency.narrated.lock().unwrap().is_empty());

  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  front.standing.agency.registering(vec![voiced(Some(VOICE))]);
  line(&scratch, 12, None, "member").await;

  let (status, _) = post(&front, &format!("/rooms/{ROOM}/messages/12/spoken-words"), json!({})).await;

  assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_line_s_words_are_made_once_for_every_road_and_anew_once_it_is_edited() {
  const LINE: &str = "| disk | state |\n| --- | --- |\n| one | full |";

  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let at = format!("/rooms/{ROOM}/messages/11/spoken-words");
  let asked = || front.standing.agency.narrated.lock().unwrap().len();
  let written = |text: &'static str| {
    scratch.run(r#"UPDATE "messages" SET "text" = $1 WHERE "message_id" = 11"#, vec![text.into()])
  };

  front.standing.agency.registering(vec![voiced(Some(VOICE))]);
  narrating(&front.standing, &["Disk one is full.", "Disk two is full."]);
  line(&scratch, 11, Some(AGENT), "Agent A").await;
  written(LINE).await;

  let hurried = front.standing.receiver.clone().button_wording_within(Duration::from_millis(200));

  front.standing.agency.narrator_held.send_replace(true);

  let late = spoken_words(&hurried, ROOM, 11).await.expect("the line as written");

  assert_eq!(late.text, LINE);
  front.standing.agency.narrator_held.send_replace(false);

  let (_, first) = post(&front, &at, json!({})).await;
  let (_, again) = post(&front, &at, json!({})).await;

  launch(&front, 11, 1).await;

  assert_eq!(first["text"], json!("Disk one is full."));
  assert_eq!(again, first);
  assert_eq!(front.standing.voice.briefed()[0].text, "Disk one is full.");
  assert_eq!(asked(), 1, "the work the hurried press began went on");

  written("| disk | state |\n| --- | --- |\n| two | full |").await;

  let (_, edited) = post(&front, &at, json!({})).await;

  assert_eq!(edited["text"], json!("Disk two is full."));
}

#[tokio::test]
async fn words_left_unread_refuse_a_brief_and_a_voice_message_and_pass_in_a_live_talk() {
  const LINE: &str = "The v1.2.3 build is out.";

  let owner = speaking_round().await;
  let refusal = SendRefusal::SpeakUnread {
    words: "v1.2.3".to_owned(),
  };

  *owner.standing.voice.unread.lock().unwrap() = vec!["v1.2.3".to_owned()];

  let refused = sent(&owner, OWNER, speak(LINE, None)).await;

  assert_eq!(refused["refusal"], json!(refusal.to_string()), "{refused}");
  assert!(speeches(&owner).is_empty());

  talks_in(&owner.standing, OWNER, AGENT);

  let heard = sent(&owner, OWNER, speak(LINE, None)).await;

  assert!(heard.get("refusal").is_none(), "{heard}");
  until("the speech taken", || speeches(&owner).len() == 1).await;
  owner.session.let_go();

  let owner = held_notice_round(false).await;

  *owner.standing.voice.unread.lock().unwrap() = vec!["v1.2.3".to_owned()];

  let message = said(&owner, LINE).await;
  let refused = sent(&owner, OWNER, brief(BriefKind::Summary, message, LINE, None, None)).await;

  assert_eq!(refused["refusal"], json!(refusal.to_string()), "{refused}");
  assert!(owner.standing.voice.briefed().is_empty());
}

#[tokio::test]
async fn an_english_line_s_figures_left_as_written_refuse_nothing() {
  let owner = speaking_round().await;

  *owner.standing.voice.left_readable.lock().unwrap() = vec!["24".to_owned()];

  let answer = sent(&owner, OWNER, speak("There are 24 left.", None)).await;

  assert!(answer.get("refusal").is_none(), "{answer}");
}

#[tokio::test]
async fn a_line_said_with_no_words_of_its_own_is_not_worded_again() {
  let written = four_roads().written;
  let owner = speaking_round().await;
  let answer = sent(&owner, OWNER, speak(&written, None)).await;

  assert!(answer.get("refusal").is_none(), "{answer}");
  owner.session.let_go();
  until("the round's summary handed over", || owner.standing.voice.briefed().len() == 2).await;

  let message = owner.standing.voice.lines()[0].1;
  let words = spoken_words(&owner.standing.receiver, OWNER, message).await.expect("the line's words");

  assert_eq!(words.text, written);
  assert!(owner.standing.agency.narrated.lock().unwrap().is_empty());
}

// When a sound button last asked for words of the room's, as the store keeps it.
async fn asked_at(scratch: &Scratch) -> Vec<String> {
  scratch
    .texts(r#"SELECT "asked_at"::text FROM "spoken_line_words" WHERE "asked_at" IS NOT NULL"#)
    .await
}

#[tokio::test]
async fn a_press_is_noted_on_the_words_even_when_they_come_late_and_a_briefing_notes_none() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let kept = || scratch.texts(r#"SELECT "words" FROM "spoken_line_words""#);

  front.standing.agency.registering(vec![voiced(Some(VOICE))]);
  narrating(&front.standing, &["Disk one is full."]);
  line(&scratch, 11, Some(AGENT), "Agent A").await;
  launch(&front, 11, 1).await;

  assert_eq!(kept().await.len(), 1);
  assert!(asked_at(&scratch).await.is_empty());

  scratch.run(r#"DELETE FROM "spoken_line_words""#, vec![]).await;
  narrating(&front.standing, &["Disk one is full."]);
  front.standing.agency.narrator_held.send_replace(true);

  let hurried = front.standing.receiver.clone().button_wording_within(Duration::from_millis(200));

  spoken_words(&hurried, ROOM, 11).await.expect("the line as written");
  front.standing.agency.narrator_held.send_replace(false);

  noted(&scratch).await;
}

async fn noted(scratch: &Scratch) {
  tokio::time::timeout(Duration::from_secs(20), async {
    while asked_at(scratch).await.is_empty() {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  })
  .await
  .expect("the press noted");
}

#[tokio::test]
async fn a_new_line_s_words_are_made_ahead_in_a_room_the_button_was_pressed_in() {
  let owner = speaking_round().await;
  let narrated = || owner.standing.agency.narrated.lock().unwrap().len();

  narrating(&owner.standing, &["The first.", "The second."]);

  let first = said(&owner, "- one").await;

  spoken_words(&owner.standing.receiver, OWNER, first)
    .await
    .expect("the first line's words");
  noted(&owner.scratch).await;

  let second = said(&owner, "- two").await;

  until("the second line's words made", || narrated() == 2).await;

  let words = spoken_words(&owner.standing.receiver, OWNER, second).await.expect("the words made");

  assert_eq!(words.text, "The second.");
  assert_eq!(narrated(), 2);
  owner.session.let_go();
}

#[tokio::test]
async fn nothing_is_made_ahead_unpressed_long_after_a_press_or_while_a_talk_stands() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let narrated = || front.standing.agency.narrated.lock().unwrap().len();
  let ahead = || make_ahead(&front.standing.receiver, ROOM, 12);
  let pressed = |at: i64| {
    scratch.run(
      r#"UPDATE "spoken_line_words" SET "asked_at" = $1 WHERE "message_id" = 11"#,
      vec![at.into()],
    )
  };

  front.standing.agency.registering(vec![voiced(Some(VOICE))]);
  narrating(&front.standing, &["One.", "Two."]);
  line(&scratch, 11, Some(AGENT), "Agent A").await;
  line(&scratch, 12, Some(AGENT), "Agent A").await;
  launch(&front, 11, 1).await;
  ahead().await.unwrap();

  assert_eq!(narrated(), 1, "no press in the room");

  let day = 86_400_000;

  pressed(now_ms() - 15 * day).await;
  ahead().await.unwrap();

  assert_eq!(narrated(), 1, "pressed too long ago");

  pressed(now_ms() - day).await;
  talks_in(&front.standing, ROOM + 1, AGENT);
  ahead().await.unwrap();

  assert_eq!(narrated(), 1, "a talk stands");

  let receiver = &front.standing.receiver;
  let at_once = Spans {
    grace: 0,
    ..talk_lane::spans(receiver)
  };

  receiver.live_talks().close(ROOM + 1, 1, 42, false, at_once);
  ahead().await.unwrap();

  assert_eq!(narrated(), 2);
}

#[tokio::test]
async fn a_reading_stops_waiting_for_late_words_and_they_are_kept_once_they_come() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let kept = || scratch.texts(r#"SELECT "words" FROM "spoken_line_words""#);

  front.standing.agency.registering(vec![voiced(Some(VOICE))]);
  narrating(&front.standing, &["Disk one is full."]);
  line(&scratch, 11, Some(AGENT), "Agent A").await;
  front.standing.agency.narrator_held.send_replace(true);

  let hurried = front.standing.receiver.clone().wording_within(Duration::from_millis(200));

  reading(&hurried, ROOM, 11).await.expect("a reading of the line as written");

  assert_eq!(front.standing.voice.briefed()[0].text, "- The backup finished. Nothing else changed.");
  front.standing.agency.narrator_held.send_replace(false);

  tokio::time::timeout(Duration::from_secs(20), async {
    while kept().await != ["Disk one is full."] {
      tokio::time::sleep(Duration::from_millis(5)).await;
    }
  })
  .await
  .expect("the late words kept");

  assert_eq!(front.standing.agency.narrated.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn words_kept_under_the_earlier_rules_are_made_anew_and_their_row_stands() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  front.standing.agency.registering(vec![voiced(Some(VOICE))]);
  narrating(&front.standing, &["Disk one is full."]);
  line(&scratch, 11, Some(AGENT), "Agent A").await;
  scratch
    .run(r#"UPDATE "messages" SET "text" = '- disk one is full' WHERE "message_id" = 11"#, vec![])
    .await;

  // The hash of the text alone, under no language held, as words were first kept.
  let earlier: String = Sha256::digest("\0- disk one is full")
    .iter()
    .map(|byte| format!("{byte:02x}"))
    .collect();

  scratch
    .run(
      r#"INSERT INTO "spoken_line_words" ("chat_id", "message_id", "said_hash", "words", "at")
         SELECT "chat_id", "message_id", $1, 'Stale words.', 0 FROM "messages" WHERE "message_id" = 11"#,
      vec![earlier.into()],
    )
    .await;
  launch(&front, 11, 1).await;

  assert_eq!(front.standing.voice.briefed()[0].text, "Disk one is full.");
  assert_eq!(
    scratch.texts(r#"SELECT "words" FROM "spoken_line_words" ORDER BY "at""#).await,
    ["Stale words.", "Disk one is full."]
  );
}

// A line holding one word read two ways, under made-up readings.
async fn two_way_line(scratch: &Scratch) -> Front {
  let front = stood(scratch, OWNER).await;
  let voice = &front.standing.voice;

  front.standing.agency.registering(vec![voiced(Some(VOICE))]);
  line(scratch, 11, Some(AGENT), "Agent A").await;
  scratch
    .run(r#"UPDATE "messages" SET "text" = 'Zed 4qa.' WHERE "message_id" = 11"#, vec![])
    .await;
  *voice.unread.lock().unwrap() = vec!["4qa".to_owned()];
  voice
    .readings
    .lock()
    .unwrap()
    .insert("4qa".to_owned(), vec!["foru".to_owned(), "vieru".to_owned()]);

  front
}

#[tokio::test]
async fn a_press_waits_past_its_bound_for_the_readings_and_is_never_given_the_written_word() {
  let scratch = Scratch::new().await;
  let front = two_way_line(&scratch).await;
  let agency = &front.standing.agency;
  let hurried = front.standing.receiver.clone().button_wording_within(Duration::from_millis(10));

  agency.picks.lock().unwrap().push_back("1. vieru".to_owned());
  agency.picker_held.send_replace(true);

  let press = spoken_words(&hurried, ROOM, 11);

  tokio::pin!(press);

  assert!(tokio::time::timeout(Duration::from_millis(300), &mut press).await.is_err());
  agency.picker_held.send_replace(false);

  assert_eq!(press.await.expect("the picked words").text, "Zed vieru.");
}

#[tokio::test]
async fn words_with_a_reading_open_are_refused_as_undecided_and_not_kept() {
  let scratch = Scratch::new().await;
  let front = two_way_line(&scratch).await;
  let agency = &front.standing.agency;
  let undecided = (StatusCode::BAD_GATEWAY, Some("undecided"));

  agency.picker_held.send_replace(true);

  let hurried = front
    .standing
    .receiver
    .clone()
    .button_wording_within(Duration::from_millis(10))
    .settling_words_within(Duration::from_millis(100));
  let late = spoken_words(&hurried, ROOM, 11).await;

  assert!(matches!(late, Err(Unread::Refused(VoiceRefusal::Undecided))), "{late:?}");
  agency.picker_held.send_replace(false);

  for road in ["spoken-words", "reading"] {
    let (status, answer) = post(&front, &format!("/rooms/{ROOM}/messages/11/{road}"), json!({})).await;

    assert_eq!((status, answer["code"].as_str()), undecided, "{road}: {answer}");
  }

  assert!(front.standing.voice.briefed().is_empty());
  assert!(scratch.texts(r#"SELECT "words" FROM "spoken_line_words""#).await.is_empty());
}

#[tokio::test]
async fn a_summary_with_a_reading_open_is_not_handed_to_the_engine() {
  let scratch = Scratch::new().await;
  let front = two_way_line(&scratch).await;
  let summarise = |text: &'static str| speak_summary(&front.standing.receiver, AGENT, ROOM, 11, text, None);

  summarise("Zed 4qa.").await;
  until("the reading asked twice", || front.standing.agency.picked.lock().unwrap().len() == 2).await;
  summarise("All done.").await;
  until("the other summary taken", || !front.standing.voice.briefed().is_empty()).await;

  let briefed = front.standing.voice.briefed();

  assert_eq!(briefed.iter().map(|one| one.text.as_str()).collect::<Vec<_>>(), ["All done."]);
}

#[tokio::test]
async fn a_two_way_word_holds_a_live_talk_line_once_a_round_and_any_other_line_every_time() {
  const TWO_WAYS: &str = "Zed 4qa and 4qa.";
  const UNREAD: &str = "The v1.2.3 build is out.";

  let owner = speaking_round().await;
  let voice = &owner.standing.voice;
  let refusal = SendRefusal::SpeakUnread {
    words: "4qa (foru / vieru)".to_owned(),
  };

  // Readable to the engine, as a figure left with two readings may be.
  *voice.left_readable.lock().unwrap() = vec!["4qa".to_owned(), "4qa".to_owned()];
  voice
    .readings
    .lock()
    .unwrap()
    .insert("4qa".to_owned(), vec!["foru".to_owned(), "vieru".to_owned()]);
  *voice.unread.lock().unwrap() = vec!["v1.2.3".to_owned()];

  for _ in 0..2 {
    let refused = sent(&owner, OWNER, speak(TWO_WAYS, None)).await;

    assert_eq!(refused["refusal"], json!(refusal.to_string()), "{refused}");
  }

  talks_in(&owner.standing, OWNER, AGENT);

  let asked_at = |began: i64, text: &str| {
    let asker = Asker {
      room: Some(OWNER),
      via: Some("road-a".to_owned()),
      agent_name: Some(AGENT.to_owned()),
      by: Some(format!("chat:{OWNER}")),
      began: Some(began),
      ..Asker::default()
    };

    sent_with(&owner, asker, speak(text, None))
  };

  for (began, said_before) in [(1, 0), (2, 1)] {
    let refused = asked_at(began, TWO_WAYS).await;

    assert_eq!(refused["refusal"], json!(refusal.to_string()), "{refused}");
    assert_eq!(speeches(&owner).len(), said_before);

    let heard = asked_at(began, "Zed 4qa once more, and 4qa.").await;

    assert!(heard.get("refusal").is_none(), "{heard}");
    until("the second try taken", || speeches(&owner).len() == said_before + 1).await;
  }

  let heard = asked_at(3, UNREAD).await;

  assert!(heard.get("refusal").is_none(), "{heard}");
  until("the line with an unread word taken", || speeches(&owner).len() == 3).await;
  owner.session.let_go();
}
