//! A console talk held in a room (docs/api.md, 「Talks」): the agent answering the room takes it on the room's own
//! session and hands the answer back, and a room nobody can answer now refuses it, with no agent in its place.

use std::sync::Arc;

use bmo_receiver::chat::around::Around;
use bmo_receiver::chat::conversation::{Answering, Talking};
use bmo_receiver::chat::lane::Lane;
use bmo_receiver::chat::runner::Runner;
use bmo_receiver::chat::talk::{TalkFailure, TalkRequest, TalkRoom};
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::receiver::wake::{agents, room_answerer};
use bmo_receiver::receiver::{Receiver, rows};
use bmo_receiver::roads::{archived, own_program};
use receiver_ports::agency::Scope;

use crate::integration::common::Scratch;
use crate::integration::common::helpers::{timings, until};
use crate::integration::common::session::{StandInSession, no_stages};
use crate::integration::common::units::{
  ADDRESS, AGENT, OWNER, StandInChat, Standing, deployment, registration, unrun, woken,
};

const ROOM: i64 = -5;
// No account of its own, so it has no private room a talk could fall back on.
const NAMED: &str = "agent-b";
const SPEAKER: i64 = 55;

struct Stood {
  _data: tempfile::TempDir,
  standing: Standing,
  session: Arc<StandInSession>,
  runner: Runner,
}

impl Stood {
  // A listened room that names `NAMED`, awake or not, beside the default answerer.
  async fn on(scratch: &Scratch, awake: bool) -> Self {
    no_stages(scratch.db()).await;

    let data = tempfile::tempdir().unwrap();
    let chat = Arc::new(StandInChat::new("road-a").owners(OWNER).holding(&[ROOM]));
    let standing = woken(unrun(scratch.db(), DataRoot::new(data.path()), vec![chat], deployment()));
    let session = Arc::new(StandInSession::new("agent-b@own--5", "Answered.").holding_the_first());
    let receiver = standing.receiver.clone();
    let runner = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings(), AGENT);
    let mut named = registration(NAMED, "Agent B", vec![NAMED], None);

    named.awake = awake;
    standing
      .agency
      .registering(vec![registration(AGENT, "Agent A", vec![ADDRESS], None), named]);
    standing.agency.carrying_on(session.clone());
    receiver.hold_runner(Arc::new(runner.clone()));
    rows::add_supervisor(receiver.db(), ROOM, NAMED).await.unwrap();
    own_program::set(receiver.db(), ROOM, true, 1).await.unwrap();
    receiver.launches().lock().await.rooms.extend([ROOM]);

    Stood {
      _data: data,
      standing,
      session,
      runner,
    }
  }

  fn receiver(&self) -> &Receiver {
    &self.standing.receiver
  }

  async fn answerer(&self) -> Option<String> {
    room_answerer(self.receiver(), ROOM).await.unwrap()
  }
}

fn talk_in_the_room() -> TalkRequest {
  TalkRequest {
    head: vec!["A subject".to_owned()],
    messages: vec![],
    said: "what does this say".to_owned(),
    room: Some(TalkRoom {
      room: ROOM,
      speaker: SPEAKER,
    }),
  }
}

#[tokio::test]
async fn a_room_is_answered_by_its_named_agent_until_it_is_turned_off_or_the_room_archived() {
  let scratch = Scratch::new().await;
  let stood = Stood::on(&scratch, true).await;
  let db = stood.receiver().db();

  assert_eq!(stood.answerer().await.as_deref(), Some(NAMED));

  agents::turn(db, ROOM, NAMED, false).await.unwrap();
  assert_eq!(stood.answerer().await, None, "turned off in the room");
  agents::turn(db, ROOM, NAMED, true).await.unwrap();

  archived::set(db, ROOM, "90", true, 2).await.unwrap();
  assert_eq!(stood.answerer().await, None, "the room is archived");
}

#[tokio::test]
async fn a_room_s_talk_goes_to_its_own_session_as_the_speaker_s_words_and_leaves_no_message() {
  let scratch = Scratch::new().await;
  let stood = Stood::on(&scratch, true).await;
  let runner = stood.runner.clone();
  let talk = tokio::spawn(async move { runner.talk(&talk_in_the_room()).await });

  until("the talk's send", || stood.session.working()).await;

  let lane = stood.runner.standing(&Lane::own(NAMED, ROOM).key()).expect("the room's own lane");

  assert_eq!(lane.answering(), Some(Answering::of(ROOM).holding([SPEAKER])));

  stood.session.let_go();

  assert_eq!(talk.await.unwrap(), Ok(Some("Answered.".to_owned())));
  assert_eq!(stood.session.rooms(), [Some(ROOM)]);
  assert!(
    stood
      .session
      .starts
      .lock()
      .unwrap()
      .iter()
      .all(|scope| *scope == Scope::OwnRoom { room: ROOM }),
    "the default answerer's session is never started"
  );
  let said = scratch
    .count(r#"SELECT COUNT(*) FROM "messages" WHERE "chat_id" = $1"#, vec![ROOM.into()])
    .await;

  assert_eq!(said, 0, "nothing of the talk is said in the room");
}

#[tokio::test]
async fn a_talk_in_a_room_whose_agent_is_asleep_is_refused_with_no_send() {
  let scratch = Scratch::new().await;
  let stood = Stood::on(&scratch, false).await;

  assert_eq!(stood.runner.talk(&talk_in_the_room()).await, Err(TalkFailure::NoAnswerer));
  assert!(stood.session.prompts().is_empty(), "no other agent answered in its place");
}
