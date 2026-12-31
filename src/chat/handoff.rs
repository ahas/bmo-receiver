//! The handoff a replaced session leaves its successor (docs/unified-bmo.md, 「Replacing the session」): before the
//! agent's one session is ended it is asked one more round to write its handoff file under the data root, and the
//! new session's first round opens on that file, on the receiver's transcript of the old session where it wrote
//! nothing, and on the word that nothing was recovered only where neither stands, the owner told so once. A session
//! the agency let go without asking it is followed by one opening on a file the receiver writes of its rooms.
//! A session closed clean is asked one more round that consolidates its brain and folds with no handoff, and its
//! successor's first round opens on no note at all.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use receiver_codes::{HandoverCause, HealthFact, SessionReason};
use receiver_policy::fill_marks;
use receiver_policy::handover::HANDOVER;
use receiver_ports::agency::{Events, FileUse, SendAsk, SendRoom};
use receiver_ports::http::PortFailure;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::time::MissedTickBehavior;

use super::attach::{answered_within, unreachable};
use super::doing::Doing;
use super::loops::Looping;
use super::notices::{self, Voiced};
use super::overtime::moment;
use super::progress::RunProgress;
use super::shape::Reading;
use super::situation;
use crate::receiver::{Receiver, rows};
use crate::roads::program_room;
use crate::{Fault, now_ms, rounds};

/// What the agency's asking for a handoff names (docs/api.md, 「Handoffs」): the room whose session is asked and
/// whose line is told, the cause and the asker's account the line names, and whether the session closes clean,
/// writing no handoff, so the fresh session opens on no note.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
  pub room: Option<i64>,
  pub cause: HandoverCause,
  pub by: Option<i64>,
  pub clean: bool,
}

/// A handoff file a closing session wrote: where it stands and its whole text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handoff {
  pub path: PathBuf,
  pub text: String,
}

/// What a new session's first round opens on: its predecessor's handoff, the receiver's transcript of it, or
/// nothing recovered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
  Handed(Handoff),
  Carried(String),
  Lost,
}

/// The folder an agent's handoffs are kept in, under the data root.
pub fn folder(root: &Path, agent: &str) -> PathBuf {
  root.join(fill_marks(&HANDOVER.folder, &[("agent", agent)]))
}

/// The instruction a closing session writes its handoff to `path` by.
pub fn instruction(path: &Path) -> String {
  let path = path.display().to_string();
  let chat = &HANDOVER.chat;

  super::instructions::plain(&chat.tag, &fill_marks(&chat.ask, &[("path", &path)]), now_ms())
}

/// The handoff written at `path`, where it stands and is not empty, copied to the newest beside it.
pub fn read(path: &Path) -> Option<Handoff> {
  let text = std::fs::read_to_string(path).ok()?;

  if text.trim().is_empty() {
    return None;
  }

  if let Some(folder) = path.parent()
    && let Err(why) = std::fs::copy(path, folder.join(&HANDOVER.latest))
  {
    eprintln!("the newest handoff was not copied beside {}: {why}", path.display());
  }

  Some(Handoff {
    path: path.to_owned(),
    text,
  })
}

/// Whether the agency answered that the session is in a run and takes no other until it ends.
pub fn busy(why: &PortFailure) -> bool {
  why.status() == Some(409)
}

/// The session's send ended, as the agency's stream says, whether or not it was this asking's own; false
/// where the stream ended first.
async fn waited(events: &mut Events, session: &str) -> bool {
  while let Some(read) = events.next().await {
    match read {
      Ok(event)
        if event.kind == "session.changed"
          && event.data.get("session").and_then(serde_json::Value::as_str) == Some(session)
          && event.data.get("end").is_some() =>
      {
        return true;
      }
      Ok(_) => {}
      Err(why) => {
        eprintln!("the agency's events failed while a handoff waited for {session}'s send: {why}");

        return false;
      }
    }
  }

  false
}

/// The instruction a session about to be closed clean consolidates and folds by: one line of the system's own.
pub fn clean_instruction() -> String {
  super::instructions::plain(&HANDOVER.chat.tag, &HANDOVER.chat.clean, now_ms())
}

/// The closing session asked one more send to write its handoff file, waited on until the send ends however long
/// it takes; the file it wrote, where it stands and is not empty. A send the session is already in is waited out on
/// the agency's stream and the asking made again, so a handoff is not lost to a session that was working. A send
/// that fails leaves whatever the file holds. The send answers `chat_id`, carrying that room's block as every send
/// of a session across rooms does. A session on a node writes the file where it opens it there, and what it wrote
/// is brought back; one the agency gives no place is closed clean instead.
pub async fn ask(receiver: &Receiver, agent: &str, session: &str, chat_id: i64) -> Option<Handoff> {
  let folder = folder(receiver.data_root().path(), agent);

  if let Err(why) = std::fs::create_dir_all(&folder) {
    eprintln!("{agent}: the handoffs' folder {} could not be made: {why}", folder.display());

    return None;
  }

  let path = folder.join(format!("{}.md", now_ms()));

  let Some(there) = writing_place(receiver, agent, session, &path).await else {
    close_clean(receiver, agent, session, chat_id).await;

    return None;
  };

  closing_send(receiver, agent, session, chat_id, instruction(&there)).await;

  if there != path {
    bring_back(receiver, agent, session, &path).await;
  }

  let handed = read(&path);

  if handed.is_none() {
    eprintln!("{agent}: session {session} wrote no handoff at {}", path.display());
  }

  handed
}

// Where the closing session is to write its handoff for `path`, a file of this machine; none where the agency gives
// it no place. A call the agency does not answer as asked leaves the path as it is.
async fn writing_place(receiver: &Receiver, agent: &str, session: &str, path: &Path) -> Option<PathBuf> {
  let said = path.display().to_string();

  match receiver.units().agency.place_file(session, &said, FileUse::Write).await {
    Ok(Ok(there)) => Some(PathBuf::from(there)),
    Ok(Err(why)) => {
      eprintln!(
        "{agent}: session {session} is asked no handoff, since it has no place to write {said}: {why}"
      );

      None
    }
    Err(why) => {
      eprintln!("{agent}: where session {session} writes {said} was not told, so it is asked there: {why}");

      Some(path.to_owned())
    }
  }
}

// What the session wrote at its node's place for `path` put at `path` whole; where it cannot be had, said.
async fn bring_back(receiver: &Receiver, agent: &str, session: &str, path: &Path) {
  let said = path.display().to_string();
  let why = match receiver.units().agency.fetch_file(session, &said).await {
    Ok(Ok(text)) => {
      let beside = path.with_extension("fetching");

      match std::fs::write(&beside, text).and_then(|()| std::fs::rename(&beside, path)) {
        Ok(()) => return,
        Err(why) => why.to_string(),
      }
    }
    Ok(Err(why)) => why,
    Err(why) => why.to_string(),
  };

  eprintln!("{agent}: the handoff session {session} wrote for {said} was not brought back: {why}");
}

/// The closing session asked one more send to consolidate its brain and tell it of the fold exactly as the handoff
/// send does, writing no handoff (docs/unified-bmo.md, 「Replacing the session」), waited on as that send is.
pub async fn close_clean(receiver: &Receiver, agent: &str, session: &str, chat_id: i64) {
  closing_send(receiver, agent, session, chat_id, clean_instruction()).await;
}

// One more send of a closing session, answering `chat_id`, waited on until it ends however
// long it takes: a send the session is already in is waited out on the agency's stream and the asking made again.
async fn closing_send(receiver: &Receiver, agent: &str, session: &str, chat_id: i64, prompt: String) {
  let began = now_ms();
  let send = SendAsk {
    session: session.to_owned(),
    prompt,
    room: Some(SendRoom { chat_id }),
    via: None,
    answers: vec![],
    began: Some(began),
    round: Some(rounds::of_round(chat_id)),
    files: vec![],
    key: None,
    handoff: true,
  };
  let agency = receiver.units().agency.clone();
  // Whoever holds the agent's round for this handoff waits on the agency from here on.
  let _at_agency = receiver.waits_on_agency(agent);
  // And the handoff's own send does, so an asking made from inside it is told apart from one in line.
  let _handing = receiver.handoff_waits_on_agency(agent);
  // It folds every room's work into its note, so no room is told it as its own.
  let looping = super::loops::begin(receiver, &super::lane::Lane::of_key(agent), chat_id, true);
  let mark = ClosingSend {
    room: chat_id,
    began,
  };

  mark.keep(receiver, session).await;

  // The stream is opened before the send is tried: a send that refuses this one ends after the refusal, and its
  // end is what the asking waits on.
  let mut ended = match agency.events(&["session.changed"]).await {
    Ok(ended) => Some(ended),
    Err(why) => {
      eprintln!("{agent}: the agency's events were not read for the closing send: {why}");

      None
    }
  };

  loop {
    // The run the session stands on before the send is another's.
    let earlier = answered_within(receiver.answer_within(), "the run's output", agency.output(session))
      .await
      .ok()
      .map(|output| output.run);

    match watched(receiver, session, earlier, &looping, agency.send(&send)).await {
      Ok(_) => break,
      Err(why) if busy(&why) => {
        eprintln!("{agent}: session {session} is in a run; the closing send waits for it to end");

        let Some(ended) = ended.as_mut() else {
          eprintln!("{agent}: the closing send of session {session} was not waited on: no events are read");

          break;
        };

        if !waited(ended, session).await {
          eprintln!(
            "{agent}: the closing send of session {session} was not waited on: the stream ended first"
          );

          break;
        }
      }
      Err(why) => {
        eprintln!("{agent}: the closing send of session {session} failed: {why}");

        break;
      }
    }
  }
}

// A send waited on while the loop is told what its run does, read every look off the session's run and open block;
// a read that fails, or goes unanswered past the bound, leaves the picture until the next.
async fn watched<T>(
  receiver: &Receiver,
  session: &str,
  earlier: Option<String>,
  looping: &Looping,
  sending: impl Future<Output = T>,
) -> T {
  let agency = receiver.units().agency.clone();
  let bound = receiver.answer_within();
  let mut sending = std::pin::pin!(sending);
  let mut look = tokio::time::interval(receiver.loop_pace().look.max(Duration::from_millis(1)));
  let mut picture = RunProgress::default();
  let mut after = 0;

  look.set_missed_tick_behavior(MissedTickBehavior::Delay);

  loop {
    tokio::select! {
      answer = &mut sending => return answer,
      _ = look.tick() => {}
    }

    let Ok(output) = answered_within(bound, "the run's output", agency.output(session)).await else {
      continue;
    };

    if !output.running || earlier.as_ref() == Some(&output.run) {
      continue;
    }

    let since = (after != 0).then_some(after);
    let call = agency.run_log(&output.run, since);
    let Ok(lines) = answered_within(bound, "the run's log", call).await else { continue };

    for line in lines {
      let id = line.get("id").and_then(serde_json::Value::as_i64);

      if after != 0 && id.is_some_and(|id| id <= after) {
        continue;
      }

      if let Some(read) = picture.logged(&line) {
        picture = read;
      }

      after = id.unwrap_or(after);
    }

    let open = answered_within(bound, "the open block", agency.open_block(session))
      .await
      .ok()
      .flatten();

    picture = picture.with_open(open.as_ref().map(|block| (block.kind.as_str(), block.bytes)));
    looping.saw(Doing::of(&picture, open.as_ref().map(|block| block.kind.as_str())));
  }
}

/// The first line of a fresh session's first round, one of the system's own, and what it has that session open on.
pub struct FirstLine {
  pub line: String,
  pub on: String,
}

/// The first line of `session`'s first round on `note`: a handoff is named by the path that session opens it at,
/// neither it nor a transcript pasted. Where the agency gives it no place, what is recorded of `kept_room` stands in
/// as where none was written. It fails only where the agency does not answer.
pub async fn first_line(
  receiver: &Receiver,
  agent: &str,
  session: &str,
  kept_room: Option<i64>,
  note: &Note,
  reason: SessionReason,
) -> Result<FirstLine, PortFailure> {
  let Note::Handed(handoff) = note else { return Ok(unhanded_line(note)) };
  let path = handoff.path.display().to_string();
  let why = match receiver.units().agency.place_file(session, &path, FileUse::Read).await {
    Ok(Ok(there)) => {
      let words = fill_marks(&HANDOVER.chat.handed, &[("path", &there)]);

      return Ok(FirstLine {
        line: system_line(&words),
        on: there,
      });
    }
    Ok(Err(why)) => why,
    Err(why) if unreachable(&why) => return Err(why),
    Err(why) => why.to_string(),
  };

  eprintln!(
    "{agent}: session {session} is not told of the handoff at {path}, which it cannot be given: {why}"
  );

  Ok(unhanded_line(&fallback(receiver, agent, kept_room, reason).await))
}

// The first line of a session handed no file: on the transcript kept, or on nothing recovered.
fn unhanded_line(note: &Note) -> FirstLine {
  let (words, on) = match note {
    Note::Carried(_) => (&HANDOVER.chat.carried, "the transcript"),
    Note::Handed(_) | Note::Lost => (&HANDOVER.chat.lost, "nothing recovered"),
  };

  FirstLine {
    line: system_line(words),
    on: on.to_owned(),
  }
}

fn system_line(words: &str) -> String {
  super::instructions::plain(&HANDOVER.chat.tag, words, now_ms())
}

/// What the receiver keeps of a replaced session: the transcript of what the agent answered — a room's own answers
/// for a room's own session — or, where none is kept, that nothing was recovered.
pub async fn recorded(receiver: &Receiver, agent: &str, room: Option<i64>) -> Note {
  let db = receiver.db();
  let kept = match room {
    Some(chat_id) => super::cache::room_transcript(db, agent, chat_id).await,
    None => super::cache::transcript(db, agent).await,
  };

  match kept {
    Ok(Some(kept)) => Note::Carried(kept),
    Ok(None) | Err(_) => Note::Lost,
  }
}

/// The note a fresh session opens on where the agency let `session` go without asking it for a handoff: the file the
/// receiver writes of each room's situation note and latest messages — of `room` and the rooms linked to it for a
/// room's session, else of the rooms the session has answered in — or, where there is nothing to write or it cannot be written, the
/// recorded note of `kept_room`.
pub async fn reopened(
  receiver: &Receiver,
  agent: &str,
  session: &str,
  room: Option<i64>,
  kept_room: Option<i64>,
) -> Note {
  match write_reopened(receiver, agent, session, room).await {
    Ok(Some(written)) => Note::Handed(written),
    Ok(None) => recorded(receiver, agent, kept_room).await,
    Err(why) => {
      eprintln!("{agent}: the file its fresh session was to open on was not written: {why}");

      recorded(receiver, agent, kept_room).await
    }
  }
}

async fn write_reopened(
  receiver: &Receiver,
  agent: &str,
  session: &str,
  room: Option<i64>,
) -> Result<Option<Handoff>, String> {
  let text = rooms_text(receiver, session, room).await.map_err(|why| why.detail)?;

  if text.is_empty() {
    return Ok(None);
  }

  let folder = folder(receiver.data_root().path(), agent);
  let path = folder.join(format!("{}.md", now_ms()));

  std::fs::create_dir_all(&folder)
    .and_then(|()| std::fs::write(&path, text))
    .map_err(|why| format!("{}: {why}", path.display()))?;

  Ok(read(&path))
}

// Each room's part under its heading, a room with neither a note nor a message left out.
async fn rooms_text(receiver: &Receiver, session: &str, room: Option<i64>) -> Result<String, Fault> {
  let db = receiver.db();
  let said = &HANDOVER.reopened;
  let (rooms, count) = carried_rooms(db, session, room).await?;
  let mut parts = Vec::new();

  for chat_id in rooms {
    let mut part = Vec::new();

    if let Some((note, at)) = situation::read_at(db, chat_id, &receiver.deployment().words).await? {
      part.push(fill_marks(&said.situation, &[("at", &moment(at))]));
      part.push(note);
    }

    let messages = rows::recent_messages(db, chat_id, count, "").await?;

    if !messages.is_empty() {
      part.push(said.recent.clone());
      part.extend(Reading { receiver }.lines(&messages).await?);
    }

    if !part.is_empty() {
      let heading = fill_marks(&said.room, &[("chat", &chat_id.to_string())]);

      parts.push(format!("{heading}\n{}\n", part.join("\n")));
    }
  }

  Ok(parts.join("\n"))
}

// The rooms the file carries, and how many of each one's latest messages. A room's session serves that room and
// the rooms linked to it that it has answered in.
async fn carried_rooms(
  db: &sea_orm::DatabaseConnection,
  session: &str,
  room: Option<i64>,
) -> Result<(Vec<i64>, u64), Fault> {
  let said = &HANDOVER.reopened;
  let Some(home) = room else {
    return Ok((rows::rooms_spoken_last(db, session, said.rooms).await?, said.messages_each));
  };
  let linked = program_room::linked_to(db, home).await?;
  let mut rooms = rows::rooms_spoken_last(db, session, u64::MAX).await?;

  rooms.retain(|chat_id| linked.contains(chat_id));
  rooms.truncate(said.rooms.saturating_sub(1) as usize);

  let count = if rooms.is_empty() { said.one_room_messages } else { said.messages_each };

  rooms.insert(0, home);

  Ok((rooms, count))
}

/// The note a fresh session opens on where the session it replaced left no handoff: the recorded one, the owner told
/// once where nothing was recovered (docs/unified-bmo.md, 「Replacing the session」).
pub async fn fallback(receiver: &Receiver, agent: &str, room: Option<i64>, reason: SessionReason) -> Note {
  let note = recorded(receiver, agent, room).await;

  if matches!(note, Note::Lost) {
    tell_lost(receiver, agent, reason).await;
  }

  note
}

/// The person the supervisor concerns told, once in their private room, that nothing of a replaced session could be
/// carried over.
pub async fn tell_lost(receiver: &Receiver, agent: &str, reason: SessionReason) {
  let said = &HANDOVER.lost_notice;
  let notice = Voiced {
    fact: HealthFact::HandoffLost {
      agent: super::lane::agent_of(agent),
      reason: reason.to_string(),
    }
    .to_string(),
    kind: Some(said.kind.clone()),
    events: vec![],
    rides: false,
  };

  let concerned = crate::accounts::concerned_with(receiver, agent).await;
  let Some(room) = crate::accounts::concerned_room(receiver, concerned, "a lost handoff").await else {
    return;
  };

  if let Err(why) = notices::queue_notice(receiver, room, &notice).await {
    eprintln!("{agent}: {concerned} was not told the handoff was lost: {why}");
  }
}

/// The settings key a handoff written ahead of a fresh session the agency opens is kept under, until that session's
/// first round carries it (docs/unified-bmo.md, 「Replacing the session」).
pub fn pending_key(agent: &str) -> String {
  format!("{agent}_handoff_pending")
}

// The agents whose handoff is being asked for now.
type Locks = std::collections::HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>;

static UNDER_WAY: std::sync::LazyLock<std::sync::Mutex<Locks>> = std::sync::LazyLock::new(Default::default);

/// An agent's handoff being asked for, held so a second asking for the same agent waits in line behind it, however
/// long it takes. Dropped, it lets the next asking go.
pub struct Asking {
  _held: tokio::sync::OwnedMutexGuard<()>,
}

impl Asking {
  /// Whether an asking for the agent's handoff holds the line now.
  pub fn under_way(agent: &str) -> bool {
    let line = UNDER_WAY.lock().unwrap_or_else(std::sync::PoisonError::into_inner);

    line.get(agent).is_some_and(|line| line.try_lock().is_err())
  }

  /// The agent's round to ask, once every asking for it ahead of this one has ended; none where an asking ahead
  /// holds the line while its handoff send waits on the agency, since the asking then comes from inside the very
  /// handoff send the one ahead waits on, and waiting in line behind it would never end.
  pub async fn begin(receiver: &Receiver, agent: &str) -> Option<Self> {
    let line = UNDER_WAY
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner)
      .entry(agent.to_owned())
      .or_default()
      .clone();

    if let Ok(held) = line.clone().try_lock_owned() {
      return Some(Asking { _held: held });
    }

    tokio::select! {
      held = line.lock_owned() => Some(Asking { _held: held }),
      () = receiver.handoff_at_agency(agent) => None,
    }
  }
}

/// The settings key the transcript of a session replaced while its agent was quiet is kept under where it wrote no
/// handoff, until the fresh session's first round carries it (docs/unified-bmo.md, 「Replacing the session」).
pub fn carried_key(agent: &str) -> String {
  format!("{agent}_transcript_pending")
}

/// The settings key the word that nothing of a replaced session was recovered is kept under, until the fresh
/// session's first round opens on it.
pub fn lost_key(agent: &str) -> String {
  format!("{agent}_handoff_lost")
}

/// The settings key the mark that an agent's session was asked to start clean is kept under, until the fresh
/// session's first round takes it: the agent's one session, or its session of `room` (docs/unified-bmo.md,
/// 「Replacing the session」).
pub fn clean_key(agent: &str, room: Option<i64>) -> String {
  match room {
    Some(chat_id) => format!("{agent}_handoff_clean:{chat_id}"),
    None => format!("{agent}_handoff_clean"),
  }
}

/// The send that closes a session, told apart from the session's others by when it began: what it says into the
/// room it is attached to is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosingSend {
  pub room: i64,
  pub began: i64,
}

impl ClosingSend {
  fn key(session: &str) -> String {
    format!("closing_send:{session}")
  }

  async fn keep(self, receiver: &Receiver, session: &str) {
    let kept = json!(self).to_string();

    if let Err(why) = crate::store::settings::set(receiver.db(), &Self::key(session), &kept).await {
      eprintln!("session {session}: its closing send was not marked: {}", why.detail);
    }
  }

  /// The mark of the send that last closed `session`, none where no send of it did.
  pub async fn of(receiver: &Receiver, session: &str) -> Result<Option<Self>, String> {
    let kept = crate::store::settings::get(receiver.db(), &Self::key(session))
      .await
      .map_err(|why| why.detail)?;

    kept.map(|kept| serde_json::from_str(&kept).map_err(|why| why.to_string())).transpose()
  }
}

/// The agent's next fresh session made to start clean: whatever was kept for it let go, and the mark kept that its
/// first round opens on no note — the agent's one session's, or its session of `room`'s.
pub async fn keep_clean(receiver: &Receiver, agent: &str, room: Option<i64>) {
  let db = receiver.db();

  for key in [pending_key(agent), carried_key(agent), lost_key(agent)] {
    if let Err(why) = crate::store::settings::take(db, &key).await {
      eprintln!("{agent}: what was kept for its fresh session was not let go: {}", why.detail);
    }
  }

  if let Err(why) = crate::store::settings::set(db, &clean_key(agent, room), "clean").await {
    eprintln!("{agent}: the mark to start its fresh session clean was not kept: {}", why.detail);
  }

  mark_unsent(receiver, agent, room).await;
}

// Where the mark that the session has taken no send since something was kept for the next fresh session stands. A
// note kept while a send is out is not taken by it, so the note alone does not say the session was told nothing.
fn unsent_key(agent: &str, room: Option<i64>) -> String {
  match room {
    Some(chat_id) => format!("{agent}_handoff_unsent:{chat_id}"),
    None => format!("{agent}_handoff_unsent"),
  }
}

/// Something kept just now for the agent's next fresh session: its one session, or its session of `room`.
pub async fn mark_unsent(receiver: &Receiver, agent: &str, room: Option<i64>) {
  let key = unsent_key(agent, room);

  if let Err(why) = crate::store::settings::set(receiver.db(), &key, "unsent").await {
    eprintln!("{agent}: the mark that nothing was sent since was not kept: {}", why.detail);
  }
}

/// A send of the agent's was taken by its one session or its session of `room`, however it ended.
pub async fn sent(receiver: &Receiver, agent: &str, room: i64) {
  for key in [unsent_key(agent, None), unsent_key(agent, Some(room))] {
    if let Err(why) = crate::store::settings::take(receiver.db(), &key).await {
      eprintln!("{agent}: the mark that nothing was sent since was not let go: {}", why.detail);
    }
  }
}

/// Whether something is kept for the agent's next fresh session with no send delivered since: the word to start
/// clean, or, for the one session across rooms (`room` none), its handoff, the transcript or the word that nothing was
/// recovered. Those three are kept by agent alone, so they say nothing of a room's own session.
pub async fn kept_for_next(receiver: &Receiver, agent: &str, room: Option<i64>) -> bool {
  let db = receiver.db();
  let held = async |key: String| crate::store::settings::get(db, &key).await.ok().flatten().is_some();

  if !held(unsent_key(agent, room)).await {
    return false;
  }

  if held(clean_key(agent, room)).await {
    return true;
  }

  room.is_none()
    && (kept(receiver, agent).await.is_some()
      || held(carried_key(agent)).await
      || held(lost_key(agent)).await)
}

/// Whether the agent's session — its one session, or its session of `room` — was asked to start clean, the mark
/// taken either way, so a session the agency resumed lets it go.
pub async fn take_clean(receiver: &Receiver, agent: &str, room: Option<i64>) -> bool {
  crate::store::settings::take(receiver.db(), &clean_key(agent, room))
    .await
    .ok()
    .flatten()
    .is_some()
}

/// The note kept for an agent's next fresh session taken: the handoff where its file still stands, else the
/// transcript kept for it, where the session the round goes on is a fresh one; none otherwise. Taken either way, so a
/// session the agency resumed lets it go.
pub async fn take_pending(receiver: &Receiver, agent: &str, fresh: bool) -> Option<Note> {
  let db = receiver.db();
  let path = crate::store::settings::take(db, &pending_key(agent)).await.ok().flatten();
  let carried = crate::store::settings::take(db, &carried_key(agent)).await.ok().flatten();
  let lost = crate::store::settings::take(db, &lost_key(agent)).await.ok().flatten();

  if !fresh {
    return None;
  }

  let handed = path.and_then(|path| {
    let text = std::fs::read_to_string(&path).ok().filter(|text| !text.trim().is_empty())?;

    Some(Note::Handed(Handoff {
      path: PathBuf::from(path),
      text,
    }))
  });

  handed
    .or_else(|| carried.filter(|kept| !kept.trim().is_empty()).map(Note::Carried))
    .or_else(|| lost.map(|_| Note::Lost))
}

/// The note a session replaced while its agent was quiet left kept for the fresh session's first round: the handoff's
/// path, or the transcript where it wrote none. Nothing recovered leaves nothing to keep.
pub async fn keep_pending(receiver: &Receiver, agent: &str, note: &Note) {
  let db = receiver.db();
  let kept = match note {
    Note::Handed(handed) => {
      crate::store::settings::set(db, &pending_key(agent), &handed.path.display().to_string()).await
    }
    Note::Carried(kept) => crate::store::settings::set(db, &carried_key(agent), kept).await,
    Note::Lost => crate::store::settings::set(db, &lost_key(agent), "lost").await,
  };

  if let Err(why) = kept {
    eprintln!("{agent}: the note for its fresh session was not kept: {}", why.detail);
  }

  mark_unsent(receiver, agent, None).await;
}

/// The last asking of one kind for an agent: when it was made, and how many have come in a row since within the
/// handover policy's span (docs/unified-bmo.md, 「Replacing the session」).
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Last {
  at: i64,
  times: u32,
}

fn last_key(agent: &str, kind: &str) -> String {
  format!("{agent}_last_{kind}")
}

/// How many askings of `kind` for an agent have come in a row within the span of the last one made, this one
/// counted; none where this one comes outside it, which is then written down as the last made. `moves` has an
/// asking within the span count as made too, so the span runs from it.
pub async fn in_a_row(receiver: &Receiver, agent: &str, kind: &str, moves: bool) -> Option<u32> {
  let db = receiver.db();
  let key = last_key(agent, kind);
  let now = now_ms();
  let span = HANDOVER.again_minutes * 60_000;
  let last = crate::store::settings::get(db, &key)
    .await
    .ok()
    .flatten()
    .and_then(|held| serde_json::from_str::<Last>(&held).ok());
  let (next, counted) = match last {
    Some(last) if now - last.at < span => {
      let times = last.times + 1;

      (
        Last {
          at: if moves { now } else { last.at },
          times,
        },
        Some(times),
      )
    }
    _ => (Last { at: now, times: 1 }, None),
  };

  if let Err(why) =
    crate::store::settings::set(db, &key, &serde_json::to_string(&next).unwrap_or_default()).await
  {
    eprintln!("{agent}: the last {kind} was not written down: {}", why.detail);
  }

  counted
}

/// The handoff kept for an agent's next fresh session, where its file still stands, without taking it.
pub async fn kept(receiver: &Receiver, agent: &str) -> Option<Handoff> {
  let path = crate::store::settings::get(receiver.db(), &pending_key(agent)).await.ok().flatten()?;
  let text = std::fs::read_to_string(&path).ok().filter(|text| !text.trim().is_empty())?;

  Some(Handoff {
    path: PathBuf::from(path),
    text,
  })
}
