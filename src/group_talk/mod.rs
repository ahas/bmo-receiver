//! A talk of several in one room (docs/messages.md, 「The talk of several」): its people and supervisors, each on a
//! seat only its own account changes, kept across a restart until no person sits in it.

pub mod addressed;
pub(crate) mod codec;
pub mod decode;
mod echo;
mod heard;
pub mod invites;
pub mod lines;
pub mod links;
pub mod meant;
pub mod mesh;
pub mod outside;
pub mod sound;
mod told;
pub mod turns;
pub mod udp;
pub(crate) mod voice;
mod words;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use receiver_policy::chat_round::CHAT_ROUND;
use sea_orm::DatabaseConnection;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::chat::lane::Lane;
use crate::chat::reply::OutgoingReply;
use crate::chat::{live, talk_floor, talk_lane, voices};
use crate::federation::outgoing::Outgoing;
use crate::receiver::wake::agents::{self, Designated};
use crate::receiver::{Inbound, Receiver, rows};
use crate::roads::Federated;
use crate::roads::providers::{Carried, Delivery, SaidBy};
use crate::{Fault, accounts, all, audience, events, now_ms, one, run};

pub use echo::{of_a_line, repeats};
pub use mesh::Far;
pub use told::{opening, told, took, unheard};
pub use voice::speech_length;
pub(crate) use words::words_of;
pub use words::{far_cut_line, rested, said, turn_line};

fn policy() -> &'static receiver_policy::chat_round::GroupLane {
  &CHAT_ROUND.group_lane
}

/// A person's or a supervisor's place in the talk.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Seat {
  pub id: u32,
  /// The person's account, or the account that owns the supervisor.
  pub account: Option<i64>,
  pub name: String,
  /// The supervisor's registration name; none for a person.
  pub agent: Option<String>,
  /// The shown name of the account that owns the supervisor.
  #[serde(default)]
  pub owner: Option<String>,
  pub muted: bool,
  /// A person who hears nothing of the talk, as they chose for their own seat.
  #[serde(default)]
  pub deafened: bool,
  /// A supervisor taken out, or a person who left.
  pub out: bool,
  /// Whether a supervisor is out because the person who owns it left, so it comes back with them.
  #[serde(default)]
  left: bool,
  /// The room's last line as a supervisor's session was last told the talk, and the lines after it handed to
  /// the session as words.
  #[serde(default)]
  heard: Option<i64>,
  #[serde(default)]
  handed: BTreeSet<i64>,
  /// How many of the talk's comings and goings the session has been told.
  #[serde(default)]
  events_heard: usize,
  /// The link a guest sits by; none for a person of the room or a supervisor.
  #[serde(default)]
  pub guest: Option<Guest>,
}

impl Seat {
  fn sits(&self) -> bool {
    !self.out
  }
}

/// A person with no account, seated by a link.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Guest {
  pub link: i64,
  /// The hash of what only this guest's browser holds.
  secret: String,
  /// The record number its words are kept under.
  sender: i64,
}

/// A supervisor of the room that was not seated, and why.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Absent {
  pub agent: String,
  pub reason: String,
}

/// An open talk as it is kept.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
  #[serde(skip)]
  pub id: i64,
  #[serde(skip)]
  pub room: i64,
  pub seats: Vec<Seat>,
  pub absent: Vec<Absent>,
  /// The room's last line as the talk opened.
  opened_after: Option<i64>,
  /// The sender of who opened it.
  opener: i64,
  /// Comings and goings, a line each.
  events: Vec<String>,
}

impl State {
  fn seat(&self, id: u32) -> Option<&Seat> {
    self.seats.iter().find(|seat| seat.id == id)
  }

  fn person(&self, account: i64) -> Option<&Seat> {
    self.seats.iter().find(|seat| seat.agent.is_none() && seat.account == Some(account))
  }

  fn supervisor(&self, agent: &str) -> Option<&Seat> {
    self.seats.iter().find(|seat| seat.agent.as_deref() == Some(agent))
  }

  fn supervisor_mut(&mut self, agent: &str) -> Option<&mut Seat> {
    self.seats.iter_mut().find(|seat| seat.agent.as_deref() == Some(agent))
  }

  fn people(&self) -> impl Iterator<Item = &Seat> {
    self.seats.iter().filter(|seat| seat.agent.is_none() && seat.sits())
  }

  // The people with an account, without whom the talk is over.
  fn hosts(&self) -> impl Iterator<Item = &Seat> {
    self.people().filter(|seat| seat.guest.is_none())
  }

  fn next_seat(&self) -> u32 {
    self.seats.iter().map(|seat| seat.id).max().map_or(1, |last| last + 1)
  }
}

// What a supervisor's session heard that no send has yet carried into it.
#[derive(Clone)]
struct Composed {
  mark: Option<i64>,
  lines: Vec<i64>,
  events: usize,
}

// An open talk and what of it a restart need not keep.
struct Group {
  state: State,
  // Held while a part is kept and judged, so the talk's words go in one at a time.
  order: Arc<tokio::sync::Mutex<()>>,
  // How many parts have come, by which a waiting turn learns that someone spoke on.
  parts: u64,
  words: words::Waiting,
  // What each supervisor's next send will have told it.
  composed: HashMap<String, Composed>,
  // Which leaving of each seat is the latest, so only that one empties it.
  leaving: HashMap<u32, u64>,
  // The people's seats waited for after their connection was lost.
  away: BTreeSet<u32>,
  // The people's seats left by no choice of theirs, whose person may still come back.
  returning: BTreeSet<u32>,
  // Who listens to each seat's ear, and the number of each seat's next frame.
  listeners: HashMap<u32, Arc<sound::Listener>>,
  frames: HashMap<u32, u32>,
  // This server's seats whose latest frame was marked as carrying a voice.
  voiced: BTreeSet<u32>,
  // Each seat's ear over UDP, and each speaker's sound turned between its two shapes.
  udp: HashMap<u32, udp::Ear>,
  converters: HashMap<u32, codec::Converter>,
  air: turns::Air,
  echoes: echo::Echoes,
  // What each person's seat here is saying now.
  saying: BTreeMap<u32, sound::Saying>,
  mesh: mesh::Mesh,
}

impl Group {
  fn of(state: State) -> Self {
    Group {
      state,
      order: Arc::default(),
      parts: 0,
      words: words::Waiting::default(),
      composed: HashMap::new(),
      leaving: HashMap::new(),
      away: BTreeSet::new(),
      returning: BTreeSet::new(),
      listeners: HashMap::new(),
      frames: HashMap::new(),
      voiced: BTreeSet::new(),
      udp: HashMap::new(),
      converters: HashMap::new(),
      air: turns::Air::default(),
      echoes: echo::Echoes::default(),
      saying: BTreeMap::new(),
      mesh: mesh::Mesh::default(),
    }
  }
}

/// Every room's talk of several, cloned freely.
#[derive(Clone, Default)]
pub struct Groups {
  open: Arc<Mutex<HashMap<i64, Group>>>,
  // Held across opening, joining and leaving, so two never make two talks or two seats of one person.
  changing: Arc<tokio::sync::Mutex<()>>,
}

impl Groups {
  fn held(&self) -> MutexGuard<'_, HashMap<i64, Group>> {
    self.open.lock().unwrap_or_else(PoisonError::into_inner)
  }

  fn with<T>(&self, room: i64, read: impl FnOnce(&mut Group) -> T) -> Option<T> {
    self.held().get_mut(&room).map(read)
  }

  pub fn state(&self, room: i64) -> Option<State> {
    self.held().get(&room).map(|group| group.state.clone())
  }

  pub fn stands(&self, room: i64) -> bool {
    self.held().contains_key(&room)
  }

  pub fn rooms(&self) -> Vec<i64> {
    self.held().keys().copied().collect()
  }

  /// Whether the room's talk still waits for someone who left it by no choice of theirs.
  pub fn may_come_back(&self, room: i64) -> bool {
    self.held().get(&room).is_some_and(|group| !group.returning.is_empty())
  }

  /// The rooms where a talk waits for someone whose connection was lost.
  pub fn awaited_rooms(&self) -> Vec<i64> {
    self
      .held()
      .iter()
      .filter(|(_, group)| !group.away.is_empty())
      .map(|(room, _)| *room)
      .collect()
  }

  /// The person's seat the talk name holds, none for a talk of one.
  pub fn seat_of(&self, room: i64, talk: &str) -> Option<u32> {
    let held = self.held();
    let state = &held.get(&room)?.state;

    state
      .people()
      .find(|seat| talk_name(room, state.id, seat.id) == talk)
      .map(|seat| seat.id)
  }

  /// Whether `agent` sits in the room's talk.
  pub fn seats(&self, room: i64, agent: &str) -> bool {
    self
      .held()
      .get(&room)
      .is_some_and(|group| group.state.supervisor(agent).is_some_and(Seat::sits))
  }

  /// The account that owns `agent` where it sits in the room's talk, none where it does not sit there.
  pub fn owner_of(&self, room: i64, agent: &str) -> Option<Option<i64>> {
    let held = self.held();
    let seat = held.get(&room)?.state.supervisor(agent)?;

    seat.sits().then_some(seat.account)
  }

  /// The seats other servers have in the room's talk.
  pub fn far(&self, room: i64) -> Vec<Far> {
    self.held().get(&room).map(|group| group.mesh.far()).unwrap_or_default()
  }

  /// Whether someone who came by a link sits in the room's talk now.
  pub fn guest_sits(&self, room: i64) -> bool {
    self
      .state(room)
      .is_some_and(|state| state.seats.iter().any(|seat| seat.guest.is_some() && seat.sits()))
  }

  /// Whether another server is carrying a line of the room's talk to the outside messenger now.
  pub fn carried_far(&self, room: i64) -> bool {
    self.with(room, |group| group.mesh.carrying()).unwrap_or_default()
  }

  pub fn forget(&self, room: i64) {
    self.held().remove(&room);
  }
}

/// The name a talk of several goes by, whoever sits where.
pub fn group_name(room: i64, talk: i64) -> String {
  format!("{room}-g{talk}")
}

/// The name a person's parts are posted under.
pub fn talk_name(room: i64, talk: i64, seat: u32) -> String {
  format!("{}-s{seat}", group_name(room, talk))
}

/// A talk's name without its seat: the same for every seat of a talk of several, a talk of one's as it is.
pub fn unseated_name(name: &str) -> &str {
  match name.rsplit_once("-s") {
    Some((talk, seat)) if holds_name(talk) && seat.parse::<u32>().is_ok() => talk,
    _ => name,
  }
}

/// Whether a talk's name is that of a talk of several.
pub fn holds_name(name: &str) -> bool {
  name.contains("-g")
}

/// Why something asked of a talk of several was not done.
#[derive(Debug)]
pub enum Refused {
  NotInRoom,
  /// A talk of one person stands in the room.
  TalkStanding,
  /// Nobody and one supervisor at most could sit beside the asker, who talks to it alone.
  Alone,
  Open,
  NoTalk,
  NoSeat,
  NotOwnSeat,
  /// Only a person seated in the talk invites into it.
  NotSeated,
  /// The link is closed, its talk over or never made.
  NoLink,
  Full,
  BadName,
  /// The room has an outside messenger to post a link into and no address to make it of.
  NoAddress,
  /// The talk is one no other server's person moves into.
  NoMove,
  Unread(String),
  Store(Fault),
}

impl From<Fault> for Refused {
  fn from(why: Fault) -> Self {
    Refused::Store(why)
  }
}

/// What a person who opened or joined a talk is given.
pub struct Joined {
  pub state: State,
  pub seat: u32,
  pub talk: String,
}

async fn save(db: &DatabaseConnection, state: &State) -> Result<(), Fault> {
  let kept = serde_json::to_string(state).map_err(|why| Fault::new(why.to_string()))?;

  run(
    db,
    r#"UPDATE "group_talks" SET "state" = $2 WHERE "id" = $1"#,
    vec![state.id.into(), kept.into()],
  )
  .await
  .map(drop)
}

/// The seat `agent` holds in the room's open talk as it is kept, where it holds one.
pub async fn kept_seat(db: &DatabaseConnection, room: i64, agent: &str) -> Result<Option<u32>, Fault> {
  let row = one(
    db,
    r#"SELECT "state" FROM "group_talks" WHERE "chat_id" = $1 AND "ended_at" IS NULL"#,
    vec![room.into()],
  )
  .await?;
  let Some(row) = row else { return Ok(None) };
  let kept: String = row.try_get("", "state")?;
  let state: State = serde_json::from_str(&kept).map_err(|why| Fault::new(why.to_string()))?;

  Ok(state.supervisor(agent).filter(|seat| seat.sits()).map(|seat| seat.id))
}

/// The talk session's answer, kept as a line of the room's talk before it is carried on. What the supervisor
/// says from any other session is a message like any other.
pub async fn answered(receiver: &Receiver, reply: &OutgoingReply, message_id: i64) {
  let room = reply.chat_id;
  let from_talk = reply
    .origin
    .as_ref()
    .is_some_and(|from| Lane::of_key(&from.round_lane).live_room() == Some(room));
  let Some(agent) = reply.agent.as_deref().filter(|_| from_talk) else { return };

  let kept = async {
    let Some(seat) = kept_seat(receiver.db(), room, agent).await? else { return Ok(()) };
    let line = lines::Line {
      seat,
      more: false,
      at: now_ms(),
      invite: None,
      guest: None,
    };

    lines::keep(receiver.db(), room, message_id, &line).await
  };

  if let Err(why) = kept.await {
    eprintln!("chat {room}: a line of the talk was not written down: {}", why.detail);
  }
}

/// The talk opened in the room by `account`, every supervisor of the room that can talk seated in it from the
/// start.
pub async fn start(receiver: &Receiver, room: i64, account: i64, name: &str) -> Result<Joined, Refused> {
  let groups = receiver.group_talks().clone();
  let _changing = groups.changing.lock().await;

  sits_in(receiver, room, account).await?;

  if groups.stands(room) {
    return Err(Refused::Open);
  }

  let (supervisors, absent) = seatable(receiver, room, account).await?;

  let speaking = accounts::speaker(receiver, account)
    .await
    .map_err(|why| Refused::Unread(why.to_string()))?;
  let opened_after = rows::mark_of(receiver.db(), room, None).await?;
  let mut state = State {
    id: 0,
    room,
    seats: Vec::new(),
    absent,
    opened_after,
    opener: speaking,
    events: Vec::new(),
  };

  for supervisor in supervisors {
    let owner = match supervisor.owner_account {
      Some(account) => Some(voices::name_of(receiver, account).await),
      None => None,
    };

    state.seats.push(Seat {
      owner,
      id: state.next_seat(),
      account: supervisor.owner_account,
      name: supervisor.call_names.first().unwrap_or(&supervisor.name).clone(),
      agent: Some(supervisor.name),
      muted: false,
      deafened: false,
      out: false,
      left: false,
      heard: opened_after,
      handed: BTreeSet::new(),
      events_heard: 0,
      guest: None,
    });
  }

  // A row left open with no talk standing on it would hold the room's one open talk for good.
  run(
    receiver.db(),
    r#"UPDATE "group_talks" SET "ended_at" = $2 WHERE "chat_id" = $1 AND "ended_at" IS NULL"#,
    vec![room.into(), now_ms().into()],
  )
  .await?;

  let kept = serde_json::to_string(&state).map_err(|why| Fault::new(why.to_string()))?;
  let row = one(
    receiver.db(),
    r#"INSERT INTO "group_talks" ("chat_id", "state", "opened_at") VALUES ($1, $2, $3) RETURNING "id""#,
    vec![room.into(), kept.into(), now_ms().into()],
  )
  .await?
  .ok_or_else(|| Fault::new("the talk was not written down"))?;

  state.id = row.try_get("", "id").map_err(Fault::from)?;
  groups.held().insert(room, Group::of(state.clone()));

  let joined = match sat(receiver, room, account, name).await {
    Ok(joined) => joined,
    Err(why) => {
      ended(receiver, room).await?;

      return Err(why);
    }
  };

  receiver.news().publish(&events::group_talk(room));
  idle_watch(receiver.clone(), room, state.id);
  mesh::opened(receiver, room).await?;

  for agent in state.seats.iter().filter_map(|seat| seat.agent.as_deref()) {
    talk_lane::seated(receiver, room, agent, state.id, speaking).await;
  }

  Ok(joined)
}

/// The supervisors a talk `account` opened in the room now would seat, and those it would not, or why none opens.
pub async fn seatable(
  receiver: &Receiver,
  room: i64,
  account: i64,
) -> Result<(Vec<Designated>, Vec<Absent>), Refused> {
  // A seat of an ended talk still winding down holds no room: the next talk takes its lane up again.
  if receiver.talk_lanes().stands_alone(room) || receiver.live_talks().held_in(room) {
    return Err(Refused::TalkStanding);
  }

  let (supervisors, absent) = supervisors_of(receiver, room).await?;

  if supervisors.len() < 2 && !others_sit(receiver, room, account).await? {
    return Err(Refused::Alone);
  }

  Ok((supervisors, absent))
}

/// `account` seated in the room's talk, on the seat it had where it had one.
pub async fn join(
  receiver: &Receiver,
  room: i64,
  talk: i64,
  account: i64,
  name: &str,
) -> Result<Joined, Refused> {
  let groups = receiver.group_talks().clone();
  let _changing = groups.changing.lock().await;

  sits_in(receiver, room, account).await?;
  standing_talk(&groups, room, talk)?;

  sat(receiver, room, account, name).await
}

// The person seated, the talk their parts are posted to held open.
async fn sat(receiver: &Receiver, room: i64, account: i64, name: &str) -> Result<Joined, Refused> {
  let groups = receiver.group_talks();
  let sender = accounts::speaker(receiver, account)
    .await
    .map_err(|why| Refused::Unread(why.to_string()))?;

  accounts::name_identity(receiver.db(), sender, name).await?;

  let returning = supervisors_brought(receiver, room, account).await?;
  let (state, seat, order, returned) = groups
    .with(room, |group| {
      let (seat, came) = match group.state.person(account).map(|seat| (seat.id, seat.out)) {
        Some((id, out)) => (id, out),
        None => (group.state.next_seat(), true),
      };

      if let Some(known) = group.state.seats.iter_mut().find(|one| one.id == seat) {
        known.out = false;
        name.clone_into(&mut known.name);
      } else {
        group.state.seats.push(Seat {
          id: seat,
          account: Some(account),
          name: name.to_owned(),
          agent: None,
          owner: None,
          muted: false,
          deafened: false,
          out: false,
          left: false,
          heard: None,
          handed: BTreeSet::new(),
          events_heard: 0,
          guest: None,
        });
      }

      if came {
        group
          .state
          .events
          .push(receiver_policy::fill_marks(&CHAT_ROUND.group_lane.joined, &[("name", name)]));
      }

      *group.leaving.entry(seat).or_default() += 1;
      group.away.remove(&seat);
      group.returning.remove(&seat);

      let returned = bring(&mut group.state, account, &returning);

      (group.state.clone(), seat, group.order.clone(), returned)
    })
    .ok_or(Refused::NoTalk)?;

  save(receiver.db(), &state).await?;
  outside::seat_all(receiver, room).await?;

  for agent in &returned {
    talk_lane::seated(receiver, room, agent, state.id, state.opener).await;
  }

  let talk = talk_name(room, state.id, seat);
  let called = called_in(receiver, &state).await;

  receiver.live_talks().open_grouped(
    &talk,
    live::Talk {
      key: talk.clone(),
      room,
      account,
      supervisor: String::new(),
      sender_id: sender,
      name: name.to_owned(),
      said_by: SaidBy::Account {
        account,
        name: name.to_owned(),
      },
      called,
      heard_last: None,
      order,
      floor: talk_floor::Floor::new(false),
    },
  );
  Ok(Joined { state, seat, talk })
}

// The supervisors of the room that are `account`'s, with the name each is shown by, and its owner's.
async fn supervisors_brought(
  receiver: &Receiver,
  room: i64,
  account: i64,
) -> Result<Vec<(Designated, String)>, Refused> {
  let (supervisors, _) = supervisors_of(receiver, room).await?;
  let owned: Vec<Designated> =
    supervisors.into_iter().filter(|one| one.owner_account == Some(account)).collect();

  if owned.is_empty() {
    return Ok(Vec::new());
  }

  let owner = voices::name_of(receiver, account).await;

  Ok(owned.into_iter().map(|one| (one, owner.clone())).collect())
}

// `account`'s supervisors seated beside it: those that left with it, and any the talk never had.
fn bring(state: &mut State, account: i64, brought: &[(Designated, String)]) -> Vec<String> {
  let mut came = Vec::new();

  for seat in state.seats.iter_mut().filter(|seat| seat.left && seat.account == Some(account)) {
    (seat.out, seat.left) = (false, false);
    came.extend(seat.agent.clone());
  }

  for (supervisor, owner) in brought {
    if state.supervisor(&supervisor.name).is_some() {
      continue;
    }

    state.seats.push(Seat {
      id: state.next_seat(),
      account: Some(account),
      name: supervisor.call_names.first().unwrap_or(&supervisor.name).clone(),
      agent: Some(supervisor.name.clone()),
      owner: Some(owner.clone()),
      muted: false,
      deafened: false,
      out: false,
      left: false,
      heard: state.opened_after,
      handed: BTreeSet::new(),
      events_heard: 0,
      guest: None,
    });
    came.push(supervisor.name.clone());
  }

  came
}

/// What the seated supervisors are called by.
pub async fn called_in(receiver: &Receiver, state: &State) -> Vec<String> {
  let mut called = Vec::new();

  for agent in state.seats.iter().filter(|seat| seat.sits()).filter_map(|seat| seat.agent.as_deref()) {
    if let Ok(Some(designated)) = agents::registered(receiver, agent).await {
      called.extend(designated.call_names);
    }
  }

  for far in receiver.group_talks().far(state.room) {
    called.extend(far.theirs.called);
  }

  called
}

fn standing_talk(groups: &Groups, room: i64, talk: i64) -> Result<State, Refused> {
  groups.state(room).filter(|state| state.id == talk).ok_or(Refused::NoTalk)
}

pub async fn sits_in(receiver: &Receiver, room: i64, account: i64) -> Result<(), Refused> {
  match audience::sits(receiver, room, account).await {
    Ok(true) => Ok(()),
    Ok(false) => Err(Refused::NotInRoom),
    Err(why) => Err(Refused::Unread(why)),
  }
}

// Whether someone beside `account` could sit in a talk of the room: a room of one person's own has nobody.
async fn others_sit(receiver: &Receiver, room: i64, account: i64) -> Result<bool, Refused> {
  audience::others_sit(receiver, room, account).await.map_err(Refused::Unread)
}

// The supervisors answering the room that can talk, and why each other one cannot.
async fn supervisors_of(receiver: &Receiver, room: i64) -> Result<(Vec<Designated>, Vec<Absent>), Refused> {
  let unread = |why: String| Refused::Unread(why);
  let facts = receiver.roads().room_facts(room).await.map_err(unread)?;
  let (answering, _) = agents::room_designated(receiver, room, facts, crate::listings::Asked::Wake)
    .await
    .map_err(|why| unread(why.to_string()))?;
  let listed = receiver.agents().await.map_err(|why| unread(why.to_string()))?;
  let (mut seated, mut absent) = (Vec::new(), Vec::new());

  for supervisor in answering {
    let row = listed.agents.iter().find(|one| one.name == supervisor.name).map(|one| &one.row);
    let on = row.and_then(|row| row.get("liveOn")).and_then(Value::as_bool) == Some(true);
    let voice = row.and_then(|row| row.get("voice")).and_then(Value::as_str);
    let reason = match (on, voice.is_some_and(|voice| !voice.trim().is_empty())) {
      (false, _) => Some("live-off"),
      (true, false) => Some("voiceless"),
      _ => None,
    };

    match reason {
      Some(reason) => absent.push(Absent {
        agent: supervisor.name,
        reason: reason.to_owned(),
      }),
      None => seated.push(supervisor),
    }
  }

  Ok((seated, absent))
}

/// A change to a supervisor's seat, or to a person's own muting or deafening of theirs.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct Change {
  pub muted: Option<bool>,
  pub deafened: Option<bool>,
  pub removed: Option<bool>,
}

/// The seat changed by the account it belongs to.
pub async fn change(
  receiver: &Receiver,
  room: i64,
  talk: i64,
  seat: u32,
  account: i64,
  change: Change,
) -> Result<State, Refused> {
  let groups = receiver.group_talks().clone();
  let _changing = groups.changing.lock().await;

  sits_in(receiver, room, account).await?;

  let before = standing_talk(&groups, room, talk)?;
  let held = before.seat(seat).ok_or(Refused::NoSeat)?.clone();

  if held.account != Some(account) {
    return Err(Refused::NotOwnSeat);
  }

  // A person leaves their seat; only a supervisor is taken out of one and put back.
  if change.removed.is_some() && held.agent.is_none() {
    return Err(Refused::NotOwnSeat);
  }

  // Only a person hears the talk's sound, so only theirs is deafened.
  if change.deafened.is_some() && held.agent.is_some() {
    return Err(Refused::NotOwnSeat);
  }

  let renewing = change.muted.is_none() && change.deafened.is_none() && change.removed.is_none();

  if renewing && held.agent.is_none() && receiver.live_talks().named(&talk_name(room, talk, seat)).is_none()
  {
    return Err(Refused::NoTalk);
  }

  let state = groups
    .with(room, |group| {
      if let Some(seat) = group.state.seats.iter_mut().find(|one| one.id == seat) {
        seat.muted = change.muted.unwrap_or(seat.muted);
        seat.deafened = change.deafened.unwrap_or(seat.deafened);
        seat.out = change.removed.unwrap_or(seat.out);
        seat.left &= change.removed.is_none();
      }

      if change.muted == Some(true) {
        sound::hush(group, seat);
      }

      group.state.clone()
    })
    .ok_or(Refused::NoTalk)?;

  save(receiver.db(), &state).await?;

  if let Some(agent) = &held.agent {
    if change.muted == Some(true) || change.removed == Some(true) {
      turns::silence(receiver, room, agent);
    }

    match change.removed {
      Some(true) if held.sits() => talk_lane::unseated(receiver, room, agent),
      Some(false) if held.out => {
        talk_lane::seated(receiver, room, agent, state.id, state.opener).await;
      }
      _ => {}
    }
  }

  Ok(state)
}

/// The seat of a supervisor gone from the room given up in the talk under way there, the others going on; its
/// person's return to the talk does not bring it back.
pub async fn gone(receiver: &Receiver, room: i64, agent: &str) {
  let groups = receiver.group_talks().clone();
  let _changing = groups.changing.lock().await;

  // A seat already given up with its person is kept from coming back with them too.
  let Some(Some(sat)) = groups.with(room, |group| group.state.supervisor(agent).map(Seat::sits)) else {
    return;
  };
  let Some(state) = groups.with(room, |group| {
    for seat in group.state.seats.iter_mut().filter(|seat| seat.agent.as_deref() == Some(agent)) {
      (seat.out, seat.left) = (true, false);
    }

    group.state.clone()
  }) else {
    return;
  };

  if let Err(why) = save(receiver.db(), &state).await {
    eprintln!("chat {room}: the talk was not written down: {}", why.detail);
  }

  if sat {
    turns::silence(receiver, room, agent);
    talk_lane::unseated(receiver, room, agent);
  }
}

/// The account's own seat left: at once, or, its connection `lost`, once it is waited for no longer. One `chosen`
/// by its person is not waited for to come back.
pub async fn leave(
  receiver: &Receiver,
  room: i64,
  talk: i64,
  seat: u32,
  account: i64,
  lost: bool,
  chosen: bool,
) -> Result<(), Refused> {
  let groups = receiver.group_talks().clone();
  let _changing = groups.changing.lock().await;
  let state = standing_talk(&groups, room, talk)?;
  let held = state.seat(seat).filter(|seat| seat.agent.is_none()).ok_or(Refused::NoSeat)?;

  if held.account != Some(account) {
    return Err(Refused::NotOwnSeat);
  }

  go(receiver, room, seat, lost, chosen).await
}

async fn go(receiver: &Receiver, room: i64, seat: u32, lost: bool, chosen: bool) -> Result<(), Refused> {
  let (grace, _) = receiver.talk_pace();
  // A lost connection is nobody's choice, whatever came with the word of it.
  let chosen = chosen && !lost;
  let away = if lost { receiver.talk_away() } else { Duration::ZERO };

  left(receiver, room, seat, away, grace, chosen);

  if !lost {
    emptied(receiver, room, seat).await?;
  }

  if chosen {
    end_if_over(receiver, room).await?;
  }

  Ok(())
}

// Whether nobody with an account sits in the talk, here or on another server, or may still come back to it.
fn over(group: &Group) -> bool {
  group.state.hosts().next().is_none()
    && group.returning.is_empty()
    && !group
      .mesh
      .far()
      .iter()
      .any(|far| far.theirs.agent.is_none() && far.theirs.account.is_some())
}

// Called with `changing` held.
async fn end_if_over(receiver: &Receiver, room: i64) -> Result<(), Fault> {
  match receiver.group_talks().with(room, |group| over(group)) {
    Some(true) => ended(receiver, room).await,
    _ => Ok(()),
  }
}

// The seat left once `away` passes with no return, and the talk over once `grace` passes with no person in it.
fn left(receiver: &Receiver, room: i64, seat: u32, away: Duration, grace: Duration, chosen: bool) {
  let groups = receiver.group_talks().clone();
  let Some((talk, leaving)) = groups.with(room, |group| {
    if !away.is_zero() {
      group.away.insert(seat);
    }

    // A seat given up already stays so: one leaving is told twice, in either order.
    if chosen {
      group.returning.remove(&seat);
    } else if group.state.hosts().any(|host| host.id == seat) {
      group.returning.insert(seat);
    }

    let count = group.leaving.entry(seat).or_default();

    *count += 1;
    (group.state.id, *count)
  }) else {
    return;
  };
  let receiver = receiver.clone();

  tokio::spawn(async move {
    tokio::time::sleep(away).await;

    let _changing = groups.changing.lock().await;
    // Seat numbers and leaving counts start anew with each talk.
    let still =
      groups.with(room, |group| group.state.id == talk && group.leaving.get(&seat) == Some(&leaving));

    if still != Some(true) {
      return;
    }

    if !away.is_zero()
      && let Err(why) = emptied(&receiver, room, seat).await
    {
      eprintln!("chat {room}: a seat left was not written down: {why:?}");
    }

    drop(_changing);
    tokio::time::sleep(grace).await;

    let _changing = groups.changing.lock().await;
    let over = groups.with(room, |group| {
      if group.state.id != talk {
        return false;
      }

      if group.leaving.get(&seat) == Some(&leaving) {
        group.returning.remove(&seat);
      }

      group.state.hosts().next().is_none()
    });

    if over == Some(true)
      && let Err(why) = ended(&receiver, room).await
    {
      eprintln!("chat {room}: the talk's end was not written down: {}", why.detail);
    }
  });
}

async fn emptied(receiver: &Receiver, room: i64, seat: u32) -> Result<(), Refused> {
  let Some((state, name, gone)) = receiver.group_talks().with(room, |group| {
    group.away.remove(&seat);

    let found = group.state.seats.iter_mut().find(|one| one.id == seat && one.sits());

    if let Some(found) = found {
      found.out = true;
      let line = receiver_policy::fill_marks(&CHAT_ROUND.group_lane.left, &[("name", &found.name)]);

      group.state.events.push(line);
      sound::hush(group, seat);
    }

    group.udp.remove(&seat);
    group.converters.remove(&seat);

    let account = group.state.seat(seat).and_then(|seat| seat.account);
    let mut gone = Vec::new();

    for held in group.state.seats.iter_mut().filter(|one| one.sits() && one.account == account) {
      if let Some(agent) = held.agent.clone().filter(|_| account.is_some()) {
        (held.out, held.left) = (true, true);
        gone.push(agent);
      }
    }

    (group.state.clone(), talk_name(room, group.state.id, seat), gone)
  }) else {
    return Ok(());
  };

  receiver.live_talks().drop_named(&name);

  for agent in &gone {
    turns::silence(receiver, room, agent);
    talk_lane::unseated(receiver, room, agent);
  }

  if let Some(listener) = receiver.group_talks().with(room, |group| group.listeners.remove(&seat)).flatten()
  {
    listener.close();
  }

  save(receiver.db(), &state).await?;

  Ok(())
}

async fn ended(receiver: &Receiver, room: i64) -> Result<(), Fault> {
  let Some(mut group) = receiver.group_talks().held().remove(&room) else {
    return Ok(());
  };

  for listener in group.listeners.values() {
    listener.close();
  }

  group.mesh.end();

  for seat in &group.state.seats {
    match &seat.agent {
      Some(agent) => talk_lane::unseated(receiver, room, agent),
      None => receiver.live_talks().drop_named(&talk_name(room, group.state.id, seat.id)),
    }
  }

  // Told before anything is written, as the talk is over even where a write fails.
  receiver.news().publish(&events::group_talk(room));
  crate::federation::store::unbind(receiver.db(), room).await?;
  run(
    receiver.db(),
    r#"UPDATE "group_talks" SET "ended_at" = $2 WHERE "id" = $1"#,
    vec![group.state.id.into(), now_ms().into()],
  )
  .await
  .map(drop)
}

// A talk nobody's web has said anything of for as long as a quiet talk of one is held is over.
fn idle_watch(receiver: Receiver, room: i64, talk: i64) {
  let (_, idle) = receiver.talk_pace();

  tokio::spawn(async move {
    loop {
      tokio::time::sleep(idle).await;

      let groups = receiver.group_talks().clone();
      let _changing = groups.changing.lock().await;
      let Some(state) = groups.state(room).filter(|state| state.id == talk) else { return };
      let since = now_ms() - i64::try_from(idle.as_millis()).unwrap_or(i64::MAX);
      let heard = state
        .hosts()
        .filter_map(|seat| receiver.live_talks().touched(&talk_name(room, talk, seat.id)))
        .any(|at| at >= since);

      if !heard && groups.awaited_rooms().iter().all(|awaited| *awaited != room) {
        if let Err(why) = ended(&receiver, room).await {
          eprintln!("chat {room}: the talk's end was not written down: {}", why.detail);
        }

        return;
      }
    }
  });
}

/// The talks a stopped process left open, every person in them awaited as one whose connection was lost.
pub async fn recover(receiver: &Receiver) -> Result<(), Fault> {
  let rows = all(
    receiver.db(),
    r#"SELECT "id", "chat_id", "state" FROM "group_talks" WHERE "ended_at" IS NULL"#,
    vec![],
  )
  .await?;
  let (grace, _) = receiver.talk_pace();

  for row in &rows {
    let kept: String = row.try_get("", "state")?;
    let mut state: State = match serde_json::from_str(&kept) {
      Ok(state) => state,
      Err(why) => {
        eprintln!("bmo-receiver: a talk of several could not be read: {why}");
        continue;
      }
    };

    state.id = row.try_get("", "id")?;
    state.room = row.try_get("", "chat_id")?;

    let room = state.room;
    let people: Vec<u32> = state.people().map(|seat| seat.id).collect();

    let talk = state.id;

    receiver.group_talks().held().insert(room, Group::of(state));
    idle_watch(receiver.clone(), room, talk);
    mesh::opened(receiver, room).await?;

    for seat in people {
      left(receiver, room, seat, receiver.talk_away(), grace, false);
    }
  }

  Ok(())
}

/// A part a person here said, carried to the other servers of a federated room as an encrypted message, and to no
/// other provider of the room. One nobody made out has no words to carry.
pub async fn carried(receiver: &Receiver, seat: u32, kept: &Inbound, said_by: &SaidBy, more: bool) {
  let Some(words) = kept.transcript.as_deref() else { return };
  let mut line = lines::Line {
    seat,
    more,
    at: kept.sent_at,
    invite: None,
    guest: None,
  };
  let mut said_by = said_by.clone();

  // A guest is no member of a federated room: its words go as the link maker's, marked with the guest's name.
  if let Some((maker, name)) = links::sitting(receiver, kept.chat_id, seat) {
    line.guest = Some(name.clone());
    said_by = SaidBy::Account {
      account: maker,
      name,
    };
  }

  shared(receiver, (kept.chat_id, kept.message_id), said_by, words, line, true).await;
}

// A line of the talk sent to the other servers, where the room is shared with any.
async fn shared(
  receiver: &Receiver,
  (room, message_id): (i64, i64),
  said_by: SaidBy,
  words: &str,
  line: lines::Line,
  aloud: bool,
) {
  let Some(federation) = receiver.federation() else { return };

  match crate::federation::store::talk_room_of(receiver.db(), room).await {
    Ok(Some(_)) => {}
    Ok(None) => return,
    Err(why) => return eprintln!("chat {room}: whether the room is shared was not read: {}", why.detail),
  }

  if let Err(why) = lines::keep(receiver.db(), room, message_id, &line).await {
    return eprintln!("chat {room}: a line of the talk was not written down: {}", why.detail);
  }

  let outgoing = Outgoing {
    db: receiver.db().clone(),
    federation: federation.clone(),
  };
  let delivery = Delivery {
    chat_id: room,
    message_id,
    reply_to: None,
    said_by,
    standing: Vec::new(),
    barred: Vec::new(),
    carried: Carried::words(words),
    prefix: None,
    quoted_passage: None,
    aloud,
  };
  let carriage = outgoing.deliver(&delivery).await;

  if let Some(why) = carriage.why_not_carried() {
    eprintln!("chat {room}: message {message_id} did not reach the talk's other servers: {why}");
  }
}
