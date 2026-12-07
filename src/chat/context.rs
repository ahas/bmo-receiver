//! A turn's prompt opened on its way out (the gate's reference selection; docs/unified-
//! bmo.md, 「The system prompt and the room switch」): each reference document wrapped once goes in full, or as
//! the line saying the session already holds that version; the room's block goes in full, by its mark where the
//! session holds this version from earlier, or not at all where the session read this very block last; and once
//! the turn is answered, what the session that took it now holds is written down under it.

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::js::bun_hash;
use receiver_ports::agency::Load;
use receiver_ports::http::PortFailure;
use regex::Regex;
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};

use super::room::RoomContext;
use super::thread::{ThreadMark, remember_mark};
use crate::receiver::Receiver;
use crate::{Fault, one, run};
use receiver_policy::chat_line::CHAT_LINE;
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::fill_marks;

// The wrapping a document rides in until the session it goes to is settled (`window::once_block`).
const BLOCK_OPEN: &str = "\u{e000}REFERENCE-ONCE ";

static BLOCK: LazyLock<Regex> = LazyLock::new(|| {
  Regex::new(r"\x{e000}REFERENCE-ONCE (\{[^\n]*\})\n((?s:.*?))\n\x{e000}END REFERENCE-ONCE")
    .expect("a wrapped document")
});

#[derive(Deserialize)]
struct Head {
  path: String,
  chat: i64,
  version: String,
  #[serde(default)]
  holds: Option<String>,
  // Read only so a head naming a person by anything but a number is no head.
  #[serde(default, rename = "person")]
  _person: Option<i64>,
}

/// How a turn restates its room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoomSend {
  None,
  Mark,
  Full,
}

/// How a document of the turn went in, as the turn's log says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
  Held,
  Attached,
}

/// The version of a room's block: the block itself, whatever the mark beside it says.
pub fn fingerprint(room: &RoomContext) -> String {
  #[derive(Serialize)]
  #[serde(rename_all = "camelCase")]
  struct Versioned<'a> {
    chat_id: i64,
    text: &'a str,
  }

  bun_hash(
    &serde_json::to_string(&Versioned {
      chat_id: room.chat_id,
      text: &room.text,
    })
    .unwrap_or_default(),
  )
  .to_string()
}

// Where a room's block stands in the session's record of what it was sent in full.
const ROOM_PATHS: &str = "room-context/";

// Where a room's brief stands in the session's record of what it read.
const BRIEF_PATHS: &str = "room-brief/";

// The version of a room's brief a session holds where it read none, and of a room with none.
const NO_BRIEF: &str = "none";

fn brief_path(chat_id: i64) -> String {
  format!("{BRIEF_PATHS}{chat_id}")
}

/// The version of a room's brief as a session's loads keep it: `none` for a room with none.
pub fn brief_version(brief: Option<&str>) -> String {
  match brief {
    Some(brief) => bun_hash(brief).to_string(),
    None => NO_BRIEF.to_owned(),
  }
}

/// What a turn says of its room's brief (docs/bmo-window.md, 「What every turn carries」): the brief whole where the
/// room's block goes in full, the line that it changed or was taken away where the session holds another version
/// of it, nothing otherwise. `loaded` is what the session holds.
pub fn brief_said(room: &RoomContext, send: RoomSend, loaded: &HashMap<String, String>) -> Option<String> {
  let said = &CHAT_LINE.room;
  let quoted = |brief: &str| serde_json::to_string(brief).unwrap_or_default();

  if send == RoomSend::Full {
    return room.brief.as_deref().map(|brief| fill_marks(&said.brief, &[("brief", &quoted(brief))]));
  }

  let held = loaded.get(&brief_path(room.chat_id)).map_or(NO_BRIEF, String::as_str);

  if held == brief_version(room.brief.as_deref()) {
    return None;
  }

  Some(match room.brief.as_deref() {
    Some(brief) => fill_marks(&said.brief_changed, &[("brief", &quoted(brief))]),
    None => said.brief_cleared.clone(),
  })
}

fn room_path(chat_id: i64) -> String {
  format!("{ROOM_PATHS}{chat_id}")
}

/// Whether a path the session holds is a room's block rather than a document.
pub fn room_block(path: &str) -> bool {
  path.starts_with(ROOM_PATHS)
}

// Why the agency's record of what a session holds could not be read or written.
fn unrecorded(why: PortFailure) -> Fault {
  Fault::new(format!("the agency's record of what the session holds: {why}"))
}

/// What a session holds of what was sent in full, as the agency keeps it: each path with the version it holds.
pub async fn loaded_in(
  receiver: &Receiver,
  session: Option<&str>,
) -> Result<HashMap<String, String>, Fault> {
  let Some(session) = session else { return Ok(HashMap::new()) };
  let loads = receiver.units().agency.loads(session).await.map_err(unrecorded)?;

  Ok(loads.into_iter().map(|load| (load.path, load.version)).collect())
}

/// How the turn restates its room: not at all where the session read this very block last, by its mark where it
/// holds this version from earlier, in full otherwise. A turn that continues no session holds nothing.
pub async fn room_send(
  receiver: &Receiver,
  session: Option<&str>,
  room: &RoomContext,
) -> Result<RoomSend, Fault> {
  let Some(session) = session else { return Ok(RoomSend::Full) };
  let version = fingerprint(room);

  let read = one(
    receiver.db(),
    r#"SELECT "fingerprint" FROM "bmo_room_contexts" WHERE "session_id" = $1"#,
    vec![session.into()],
  )
  .await?
  .and_then(|row| row.try_get::<String>("", "fingerprint").ok());

  if read.as_deref() == Some(version.as_str()) {
    return Ok(RoomSend::None);
  }

  Ok(
    if loaded_in(receiver, Some(session)).await?.get(&room_path(room.chat_id)) == Some(&version) {
      RoomSend::Mark
    } else {
      RoomSend::Full
    },
  )
}

// Each wrapped document of a prompt, and whether the session already holds that very version.
fn once_entries(prompt: &str, loaded: &HashMap<String, String>) -> Vec<(Head, bool)> {
  if !prompt.contains(BLOCK_OPEN) {
    return vec![];
  }

  BLOCK
    .captures_iter(prompt)
    .filter_map(|found| serde_json::from_str::<Head>(&found[1]).ok())
    .map(|head| {
      let held = loaded.get(&head.path) == Some(&head.version);

      (head, held)
    })
    .collect()
}

/// Each wrapped document opened: its text where the session does not hold its version, the line saying it does
/// where it does. Only the body gives way: the heading names the path.
pub fn opened(prompt: &str, loaded: &HashMap<String, String>) -> String {
  if !prompt.contains(BLOCK_OPEN) {
    return prompt.to_owned();
  }

  let mut sent: Vec<(String, bool, i64)> = vec![];
  let text = BLOCK
    .replace_all(prompt, |found: &regex::Captures| match serde_json::from_str::<Head>(&found[1]) {
      Ok(head) => {
        let held = loaded.get(&head.path) == Some(&head.version);

        sent.push((head.path.clone(), held, head.chat));

        if held { format!("[{}] (already loaded)", head.path) } else { found[2].to_owned() }
      }
      Err(_) => found[2].to_owned(),
    })
    .into_owned();

  if let Some((_, _, chat)) = sent.first() {
    let paths = |held: bool| {
      let named: Vec<&str> = sent.iter().filter(|one| one.1 == held).map(|one| one.0.as_str()).collect();

      if named.is_empty() { "none".to_owned() } else { named.join(", ") }
    };

    println!("reference: chat {chat} in full: {}; already loaded: {}", paths(false), paths(true));
  }

  // A reference block whose every document the session holds already brings nothing new, so it goes out of the
  // turn whole, its heading and its end with it (docs/bmo-window.md, 「What every turn carries」).
  if !sent.is_empty() && sent.iter().all(|one| one.1) {
    return without_block(
      &text,
      &fill_marks(&CHAT_ROUND.blocks.reference, &[("count", &sent.len().to_string())]),
    );
  }

  text
}

// The text with the reference block that opens on its heading taken out, through its end line, and the blank line
// before it with it.
fn without_block(text: &str, heading: &str) -> String {
  let lines: Vec<&str> = text.split('\n').collect();
  let Some(start) = lines.iter().position(|line| *line == heading) else {
    return text.to_owned();
  };
  let Some(end) = lines[start..].iter().position(|line| *line == CHAT_ROUND.blocks.reference_end) else {
    return text.to_owned();
  };
  let from = if start > 0 && lines[start - 1].is_empty() { start - 1 } else { start };
  let mut kept: Vec<&str> = lines[..from].to_vec();

  kept.extend_from_slice(&lines[start + end + 1..]);
  kept.join("\n")
}

/// What the turn was handed, each reference document marked with how it goes in: the same comparison the
/// prompt is opened by.
pub fn states(prompt: &str, loaded: &HashMap<String, String>) -> HashMap<String, State> {
  once_entries(prompt, loaded)
    .into_iter()
    .map(|(head, held)| (head.path, if held { State::Held } else { State::Attached }))
    .collect()
}

/// What each wrapped document of a prompt holds, where its head names it: by its path.
pub fn core_names(prompt: &str) -> HashMap<String, String> {
  once_entries(prompt, &HashMap::new())
    .into_iter()
    .filter_map(|(head, _)| head.holds.map(|holds| (head.path, holds)))
    .collect()
}

/// The prompt a turn goes out with: each wrapped document opened, and the room restated as the session needs it.
/// A turn whose room is restated has the session's record of the block let go first, since a turn that fails may
/// still have taken the new room.
pub async fn sent_prompt(
  receiver: &Receiver,
  session: Option<&str>,
  room: Option<&RoomContext>,
  restates: bool,
  agent: &str,
  prompt: &str,
) -> Result<(String, Option<RoomSend>, Vec<super::situation::NoteMark>), Fault> {
  let loaded = loaded_in(receiver, session).await?;
  let prompt = opened(prompt, &loaded);
  let (prompt, notes) = super::situation::resolve(receiver.db(), session, &prompt).await;
  let Some(room) = room.filter(|_| restates) else { return Ok((prompt, None, notes)) };
  let send = room_send(receiver, session, room).await?;
  // The room's brief rides this room's turn alone, after the block where it goes in full, else as one line where
  // the session read another version of it.
  let brief = brief_said(room, send, &loaded);

  match send {
    RoomSend::None => match brief {
      Some(brief) => Ok((format!("{brief}\n\n{prompt}"), Some(send), notes)),
      None => Ok((prompt, Some(send), notes)),
    },
    RoomSend::Mark | RoomSend::Full => {
      forget_room(receiver.db(), session).await?;

      // The brain's index rides the room's block only when the block goes in full, which is the session's
      // opening on this room; after that the mark keeps the block in force and the counts are not fresh.
      let said = if send == RoomSend::Full {
        let index =
          super::window::opening_index(receiver, room.chat_id, session, &super::lane::agent_of(agent))
            .await;
        let parts = [room.text.clone(), brief.unwrap_or_default(), index];

        parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n")
      } else {
        match brief {
          Some(brief) => format!("{}\n\n{brief}", room.mark),
          None => room.mark.clone(),
        }
      };

      Ok((format!("{said}\n\n{prompt}"), Some(send), notes))
    }
  }
}

/// The session's record of the room's block let go, so the next turn restates it.
pub async fn forget_room(db: &DatabaseConnection, session: Option<&str>) -> Result<(), Fault> {
  if let Some(session) = session {
    run(db, r#"DELETE FROM "bmo_room_contexts" WHERE "session_id" = $1"#, vec![session.into()]).await?;
  }

  Ok(())
}

/// Everything sent once let go of a session that folds: it keeps its name and loses the detail.
pub async fn forget_documents(receiver: &Receiver, session: Option<&str>) -> Result<(), Fault> {
  if let Some(session) = session {
    receiver.units().agency.forget_loads(session).await.map_err(unrecorded)?;
  }

  Ok(())
}

/// What a session now holds of what the turn was built with, written under the session that took it: the room's
/// block where it went in full or the session it continued took it, the room as one it has seen, and every
/// reference document that went in full. `prompt` is the turn's prompt before it was opened.
pub async fn remember_held(
  receiver: &Receiver,
  resumed: Option<&str>,
  session: &str,
  room: Option<&RoomContext>,
  restates: bool,
  prompt: &str,
  thread_mark: Option<ThreadMark>,
) -> Result<(), Fault> {
  let db = receiver.db();
  let mut loaded: Vec<(String, String)> = vec![];

  if let Some(mark) = thread_mark {
    remember_mark(db, mark).await?;
  }

  if let Some(room) = room.filter(|_| restates) {
    // Asked before anything below is written, it answers what the send decided.
    if room_send(receiver, resumed, room).await? == RoomSend::Full || Some(session) == resumed {
      let version = fingerprint(room);

      run(
        db,
        r#"INSERT INTO "bmo_room_contexts" VALUES ($1, $2) ON CONFLICT ("session_id") DO UPDATE SET "fingerprint" = excluded."fingerprint""#,
        vec![session.into(), version.clone().into()],
      )
      .await?;

      loaded.push((room_path(room.chat_id), version));
    }

    run(
      db,
      r#"INSERT INTO "bmo_session_rooms" VALUES ($1, $2) ON CONFLICT DO NOTHING"#,
      vec![session.into(), room.chat_id.into()],
    )
    .await?;
  }

  let held = loaded_in(receiver, resumed).await?;

  // The session that took the turn now holds the room's brief as it stands, which the turn carried where it held
  // another.
  if let Some(room) = room.filter(|_| restates) {
    let version = brief_version(room.brief.as_deref());
    let taken = if resumed == Some(session) {
      held.clone()
    } else {
      loaded_in(receiver, Some(session)).await?
    };

    if taken.get(&brief_path(room.chat_id)).map_or(NO_BRIEF, String::as_str) != version {
      loaded.push((brief_path(room.chat_id), version));
    }
  }

  loaded.extend(
    once_entries(prompt, &held)
      .into_iter()
      .filter(|(_, held)| !held)
      .map(|(head, _)| (head.path, head.version)),
  );

  if loaded.is_empty() {
    return Ok(());
  }

  // A keep replaces every load the session holds, so the turn's are laid over the ones it held, by path.
  let mut holds = if resumed == Some(session) { held } else { loaded_in(receiver, Some(session)).await? };

  holds.extend(loaded);

  let mut loads: Vec<Load> = holds.into_iter().map(|(path, version)| Load { path, version }).collect();

  loads.sort_by(|one, other| one.path.cmp(&other.path));

  receiver.units().agency.keep_loads(session, &loads).await.map_err(unrecorded)
}
