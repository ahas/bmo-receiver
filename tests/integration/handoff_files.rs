//! The handoff file a send names in `files`, so the agency can lay it for a session on an account of its own
//! (docs/unified-bmo.md, 「Replacing the session」): the closing send and a fresh session's first send, never a path
//! a person said.

use std::sync::Arc;

use bmo_receiver::chat::around::Around;
use bmo_receiver::chat::runner::Runner;
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::receiver::{Inbound, Room};
use bmo_receiver::roads::own_program;
use serde_json::json;

use crate::integration::common::Scratch;
use crate::integration::common::helpers::{owner_said, timings, until};
use crate::integration::common::session::{StandInSession, session_words, writing_handoff};
use crate::integration::common::units::{
  ADDRESS, AGENT, OWNER, StandInChat, Standing, deployment, registration, unrun, woken,
};
use crate::integration::talk_lanes::{HELD, ROOM, answering, talking};

// A group room that keeps a program of its own, and that room's lane.
const OWN: i64 = -5;
const OWN_LANE: &str = "agent-a@own--5";

/// A supervisor across its rooms, its words said in one room.
struct Ground {
  scratch: Scratch,
  data: tempfile::TempDir,
  standing: Standing,
  session: Arc<StandInSession>,
  runner: Runner,
  room: i64,
}

impl Ground {
  async fn in_room(room: i64, session: StandInSession) -> Self {
    let scratch = Scratch::new().await;

    crate::integration::common::session::no_stages(scratch.db()).await;

    let data = tempfile::tempdir().unwrap();
    let chat = Arc::new(StandInChat::new("road-a").owners(OWNER).holding(&[OWN]));
    let standing = woken(unrun(scratch.db(), DataRoot::new(data.path()), vec![chat], deployment()));
    let session = Arc::new(session);
    let receiver = standing.receiver.clone();
    let runner = Runner::new(receiver.clone(), Arc::new(Around::new(receiver.clone())), timings(), AGENT);
    let mut agent = registration(AGENT, "Agent A", vec![ADDRESS], None);

    agent.row.insert("sessionScope".to_owned(), json!("agent"));
    standing.agency.registering(vec![agent]);
    standing.agency.carrying_on(session.clone());
    receiver.hold_runner(Arc::new(runner.clone()));
    own_program::set(receiver.db(), OWN, true, 1).await.unwrap();
    receiver.launches().lock().await.rooms.extend([OWNER, OWN]);

    Ground {
      scratch,
      data,
      standing,
      session,
      runner,
      room,
    }
  }

  // The words said in the ground's room, and the round they open run to its end.
  async fn round(&self, message_id: i64, text: &str) {
    let before = self.session.prompts().len();
    let message = Inbound {
      chat_id: self.room,
      ..owner_said(message_id, text)
    };
    let room = Room {
      identity: None,
      private_to: (self.room == OWNER).then_some(OWNER),
      sealed: false,
    };

    bmo_receiver::receiver::Runner::hand(&self.runner, AGENT, &[], &message, room, false, false).await;
    until("the round's end", || {
      self.session.prompts().len() > before && self.runner.idle() && !self.session.working()
    })
    .await;
  }

  // Words naming handoff files of others and one of the lane's own that no line of the receiver's names.
  fn paths_said(&self, lane: &str) -> String {
    let other = if lane == AGENT { OWN_LANE } else { AGENT };
    let at = |folder: &str| self.data.path().join("handoffs").join(folder).join("12.md");

    format!("open {} {} {} please", at("agent-b").display(), at(other).display(), at(lane).display())
  }

  fn files(&self) -> Vec<Vec<String>> {
    self.session.sends.lock().unwrap().iter().map(|send| send.files.clone()).collect()
  }
}

fn opened_on(prompt: &str) -> String {
  session_words(prompt)
    .and_then(|words| words.strip_prefix("new session, handoff "))
    .unwrap_or_else(|| panic!("no file is named: {prompt}"))
    .to_owned()
}

async fn a_replacement_names_the_handoff_in_both_sends(room: i64, lane: &str) {
  let session = StandInSession::new(lane, "Answered.").acting(writing_handoff("where the work stands"));
  let ground = Ground::in_room(room, session).await;
  let said = ground.paths_said(lane);

  ground.round(1, &said).await;
  ground.session.prefix_changed("reload: a prompt document");
  ground.round(2, "the second words").await;
  ground.round(3, &said).await;

  let prompts = ground.session.prompts();

  assert_eq!(prompts.len(), 4, "{prompts:?}");
  assert!(prompts[0].contains(&said) && prompts[3].contains(&said), "{prompts:?}");

  let path = opened_on(&prompts[3]);
  let folder = ground.data.path().join("handoffs").join(lane);

  assert!(path.starts_with(&format!("{}/", folder.display())), "{path}");

  let handed = vec![path];

  assert_eq!(ground.files(), [vec![], vec![], handed.clone(), handed]);
}

#[tokio::test]
async fn only_a_numbered_file_of_the_lane_s_own_folder_is_named() {
  let ground = Ground::in_room(OWNER, StandInSession::new(AGENT, "Answered.")).await;
  let handoffs = ground.data.path().join("handoffs");
  let named = |lane: &str, relative: &str| {
    let words = format!("handoff to {} please", handoffs.join(relative).display());

    bmo_receiver::chat::handoff_files::named(&ground.standing.receiver, lane, Some(&words))
  };

  for (lane, own) in [(AGENT, "agent-a/12.md"), (OWN_LANE, "agent-a@own--5/12.md")] {
    assert_eq!(named(lane, own), [handoffs.join(own).display().to_string()]);
  }

  for (lane, other) in [
    (AGENT, "agent-b/12.md"),
    (AGENT, "agent-a@own--5/12.md"),
    (OWN_LANE, "agent-a/12.md"),
    (AGENT, "agent-a/latest.md"),
    (AGENT, "agent-a/.md"),
    (AGENT, "agent-a/notes.md"),
    (AGENT, "agent-a/12x.md"),
    (AGENT, "agent-a/x12.md"),
    (AGENT, "agent-a/12.mdx"),
    (AGENT, "agent-a/12.md/../13.txt"),
    (AGENT, "agent-a/../agent-b/12.md"),
    (AGENT, "agent-a/../agent-a/12.md"),
  ] {
    assert!(named(lane, other).is_empty(), "{lane}: {other}");
  }
}

#[tokio::test]
async fn a_session_across_rooms_is_handed_its_handoff_file_and_no_path_a_person_said() {
  a_replacement_names_the_handoff_in_both_sends(OWNER, AGENT).await;
}

#[tokio::test]
async fn an_own_room_s_session_is_handed_its_handoff_file_and_no_path_a_person_said() {
  a_replacement_names_the_handoff_in_both_sends(OWN, OWN_LANE).await;
}

#[tokio::test]
async fn a_file_the_receiver_wrote_of_the_rooms_is_named_in_the_first_send() {
  let ground = Ground::in_room(OWNER, StandInSession::new(AGENT, "Answered.")).await;

  ground.round(1, "the first words").await;
  bmo_receiver::chat::situation::write(ground.scratch.db(), OWNER, "a reply is owed", None)
    .await
    .unwrap();
  ground
    .scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via")
         VALUES ($1, 9, 11, 'tester', 1760000000000, 'words about the fence', 'road-a')"#,
      vec![OWNER.into()],
    )
    .await;
  ground.session.handoff_lost(true);
  ground.session.handoff_skipped(true);
  ground.round(2, "the second words").await;

  let path = opened_on(ground.session.prompts().last().unwrap());

  assert!(std::path::Path::new(&path).is_file(), "{path}");
  assert_eq!(ground.files().last(), Some(&vec![path]));
  assert!(ground.standing.agency.ended().is_empty(), "the agency let the old session go itself");
}

#[tokio::test]
async fn a_talk_s_note_quoting_a_person_s_path_names_no_file() {
  let talk = talking(answering(), json!({ "liveAnswer": "separate" }), HELD, HELD).await;
  let lane = format!("{AGENT}@live-{ROOM}");
  let path = talk
    .front
    .standing
    .receiver
    .data_root()
    .path()
    .join("handoffs")
    .join(&lane)
    .join("12.md");
  let said = format!("open {} please", path.display());

  talk
    .scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via")
         VALUES ($1, 9, 11, 'tester', 1760000000000, $2, 'road-a')"#,
      vec![ROOM.into(), said.clone().into()],
    )
    .await;
  talk.open().await;
  until("the talk's opening", || {
    talk.session.carried().iter().any(|(session, _)| *session == lane)
  })
  .await;

  let sends = talk.session.sends.lock().unwrap();
  let opening = sends.iter().find(|send| send.session == lane).expect("an opening");

  assert!(opening.prompt.contains(&said), "{}", opening.prompt);
  assert!(opening.files.is_empty(), "{:?}", opening.files);
}
