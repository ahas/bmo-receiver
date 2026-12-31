//! A talk of several shared between the servers of a federated room (docs/messages.md, 「The talk of several」):
//! every two of them connected, none above the others. Each tells the rest of its own seats alone, and the
//! connected server whose name comes first says who answers and whose supervisor speaks next.

mod road;

pub use road::Step;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use ::federation::crypto::RoomKey;
use ::federation::ids::{RoomId, ServerName};
use ::federation::keys::{PublicKey, SealingKey, ServerSecret};
use ::federation::resolve::resolve;
use ::federation::talk::{Grant, Opener, Way, seal_frame};
use futures_util::{SinkExt, StreamExt};
use receiver_policy::chat_round::{CHAT_ROUND, GroupLane};
use receiver_policy::fill_marks;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::sound::{self, Listener, Out, Paced, Piece};
use super::{Group, words};
use crate::chat::live;
use crate::federation::keys::drawn;
use crate::federation::talks::{self, Pipe, Wire};
use crate::federation::{Federation, store};
use crate::group_talk::links;
use crate::receiver::wake::agents;
use crate::receiver::{Inbound, Receiver, Room};
use crate::roads::providers;
use crate::{Fault, all, now_ms};

fn policy() -> &'static GroupLane {
  &CHAT_ROUND.group_lane
}

// Where the numbers of other servers' seats start here, above any this server gives its own.
const COPIES_MOST: usize = 8;
const FAR_SEATS: u32 = 1 << 20;
// The lines and turns of the talk remembered.
const REMEMBERED: usize = 64;

// Whether a server has a line waiting and one playing, and the leave it last used.
type Airing = (bool, bool, Option<(ServerName, u64)>);

/// A line by the server it was said on and its number there.
pub type LineName = (ServerName, i64);

/// A server's word on one of its own seats.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Theirs {
  pub seat: u32,
  pub name: String,
  pub account: Option<i64>,
  /// The supervisor's registration name there; none for a person.
  pub agent: Option<String>,
  pub owner: Option<String>,
  pub called: Vec<String>,
  pub forwardness: Option<String>,
  pub muted: bool,
  /// False where the server's word carries none.
  #[serde(default)]
  pub deafened: bool,
  /// Whether the supervisor's talk there cannot answer now; absent from a server of an earlier release.
  #[serde(default)]
  pub unable: bool,
}

/// The words a person of the sending server is saying now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Words {
  pub seat: u32,
  pub words: String,
}

/// How far the sending server's own line has sounded, in whole seconds, and its length once that is known.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sounded {
  pub seat: u32,
  pub line: i64,
  pub at_ms: u64,
  pub of_ms: Option<u64>,
}

/// What one server of the talk tells another. Each speaks of the sender's own seats alone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "note", rename_all = "snake_case")]
pub enum Note {
  State {
    seats: Vec<Theirs>,
    /// The people's seats being heard.
    hearing: Vec<u32>,
    /// The seats whose sound carries a voice, sent before the first frame of a change; none from a server that
    /// marks no frame.
    #[serde(default)]
    voiced: Option<Vec<u32>>,
    #[serde(default)]
    words: Vec<Words>,
    /// Whose supervisor may speak, as the sender sees it; heeded from the deciding server alone.
    floor: Option<(ServerName, u64)>,
    wants: bool,
    playing: bool,
    used: Option<(ServerName, u64)>,
    /// The sender's line sounding now; none from a server that tells no place.
    #[serde(default)]
    sounded: Option<Sounded>,
    /// Whether the sender takes sound over UDP, and so may be told `Udp`.
    #[serde(default)]
    udp: bool,
  },
  /// Of the connection over UDP, told only to a server that says it takes one.
  Udp { word: Step },
  Turn {
    line: LineName,
    earlier: Vec<LineName>,
    to: ServerName,
    seat: u32,
    chance: bool,
  },
  Sounding {
    seat: u32,
    line: i64,
    words: String,
    on: bool,
    /// Off because it gave way to a person, to be said again from its start.
    #[serde(default)]
    made_way: bool,
    /// Off because it was said to its end.
    #[serde(default)]
    whole: bool,
  },
  Cut {
    began_ago: i64,
    ended_ago: i64,
    /// The supervisor's line the words stopped, and its seat as the server owning the line numbers it.
    #[serde(default)]
    stops: Option<(LineName, u32)>,
    /// The number of the words on the sender, told once they are kept, for the server that decides.
    #[serde(default)]
    words: Option<i64>,
  },
  Rested {
    seat: u32,
    /// The number of the last line carried, which the word may overtake.
    line: i64,
  },
  /// The numbers the outside messenger gave the sender's copy of a line.
  Copied {
    /// The server the line was said on, and its number there.
    origin: ServerName,
    line: i64,
    copies: Vec<(String, i64)>,
  },
}

struct Link {
  out: Arc<Listener>,
  opener: Option<Opener>,
  ticket: String,
  signing: PublicKey,
  sealing: SealingKey,
  way: road::Way,
}

#[derive(Default)]
struct Peer {
  seats: Vec<Theirs>,
  hearing: Vec<u32>,
  voiced: Option<Vec<u32>>,
  // What its people are saying, by their seats' numbers there.
  words: BTreeMap<u32, String>,
  wants: bool,
  playing: bool,
  used: Option<(ServerName, u64)>,
  lost: Option<Instant>,
  paced: BTreeMap<u32, Paced>,
}

impl Peer {
  // A server that marks no frame has its heard seats taken for the voiced ones.
  fn voiced(&self) -> &[u32] {
    self.voiced.as_deref().unwrap_or(&self.hearing)
  }
}

/// A line of the talk as it is kept here.
#[derive(Clone)]
pub(super) struct Kept {
  pub name: LineName,
  /// Its speaker's seat as numbered here.
  pub seat: u32,
  pub message: Inbound,
}

// A cut of a line whose words have not come, and the number of the words that made it.
struct Unmarked {
  line: LineName,
  words: i64,
  seconds: f64,
}

struct Resting {
  line: LineName,
  seat: u32,
  since: Instant,
}

struct Pending {
  from: ServerName,
  line: LineName,
  earlier: Vec<LineName>,
  seat: u32,
  chance: bool,
  since: Instant,
}

#[derive(Clone)]
struct FarPlaying {
  server: ServerName,
  seat: u32,
  line: i64,
  words: String,
  since: Option<i64>,
  made_way: bool,
  // How much of its sound has come since it last began.
  sent_ms: i64,
  // What the seats here were last told of its place: its number here, how far and how long.
  told: Option<(Option<i64>, u64, Option<u64>)>,
}

impl FarPlaying {
  // How far it has come here and its length, none where its server has told no place.
  fn reach(&self) -> Option<(u64, Option<u64>)> {
    self.told.map(|(_, _, of_ms)| (self.sent_ms as u64, of_ms))
  }

  // Whether all of the length its server has told has come.
  fn all_came(&self) -> bool {
    let of_ms = self.told.and_then(|(_, _, of_ms)| of_ms);

    of_ms.is_some_and(|of_ms| self.sent_ms as u64 >= of_ms)
  }
}

/// A talk's share with other servers: nothing where its room is this server's alone.
#[derive(Default)]
pub(super) struct Mesh {
  me: Option<(RoomId, ServerName)>,
  secret: Option<Arc<ServerSecret>>,
  links: BTreeMap<ServerName, Link>,
  peers: BTreeMap<ServerName, Peer>,
  key: Option<RoomKey>,
  generation: u32,
  number: u64,
  aliases: BTreeMap<(ServerName, u32), u32>,
  lines: VecDeque<Kept>,
  pending: Vec<Pending>,
  resting: Vec<Resting>,
  given: VecDeque<(LineName, u32)>,
  unmarked: VecDeque<Unmarked>,
  floor: Option<(ServerName, u64)>,
  floors: u64,
  queue: Vec<ServerName>,
  used: Option<(ServerName, u64)>,
  playing: Option<FarPlaying>,
  // This server's own line sounding, told with its state.
  sounded: Option<Sounded>,
  dialling: HashSet<ServerName>,
  // The lines other servers are carrying to the outside messenger, until their numbers there are told.
  carrying: HashMap<LineName, Carrying>,
  // Numbers told before the line they are of came in.
  early: HashMap<LineName, (Instant, Vec<Telling>)>,
  // This server's copies there already told.
  copied: HashSet<(i64, String, i64)>,
  // The state last told to the servers connected, and when.
  told: Option<(Note, Instant)>,
}

/// Another server's seat as this server shows and judges it.
#[derive(Clone, Debug)]
pub struct Far {
  pub server: ServerName,
  /// Its number here.
  pub seat: u32,
  pub theirs: Theirs,
  /// Whether its server is connected: one waited for is shown, and given no turn.
  pub linked: bool,
}

impl Far {
  /// What the seat is known by where supervisors are told apart by name.
  pub fn key(&self) -> String {
    format!("{}/{}", self.server, self.theirs.seat)
  }
}

impl Mesh {
  fn alias(&mut self, server: &ServerName, seat: u32) -> u32 {
    let next = FAR_SEATS + self.aliases.len() as u32;

    *self.aliases.entry((server.clone(), seat)).or_insert(next)
  }

  pub(super) fn me(&self) -> Option<&ServerName> {
    self.me.as_ref().map(|(_, me)| me)
  }

  /// The connected server whose name comes first, which decides; this one where it is alone.
  fn decider(&self) -> Option<&ServerName> {
    let me = self.me()?;

    Some(self.links.keys().next().filter(|first| *first < me).unwrap_or(me))
  }

  pub(super) fn decides(&self) -> bool {
    self.decider() == self.me()
  }

  pub(super) fn far(&self) -> Vec<Far> {
    self
      .peers
      .iter()
      .flat_map(|(server, peer)| {
        peer.seats.iter().filter_map(move |theirs| {
          Some(Far {
            server: server.clone(),
            seat: *self.aliases.get(&(server.clone(), theirs.seat))?,
            theirs: theirs.clone(),
            linked: self.links.contains_key(server),
          })
        })
      })
      .collect()
  }

  /// The other servers' people being heard, by their numbers here.
  pub(super) fn far_heard(&self) -> Vec<u32> {
    self
      .peers
      .iter()
      .flat_map(|(server, peer)| {
        peer
          .hearing
          .iter()
          .filter_map(|seat| self.aliases.get(&(server.clone(), *seat)).copied())
      })
      .collect()
  }

  /// The other servers' seats whose sound carries a voice, by their numbers here.
  pub(super) fn far_voiced(&self) -> Vec<u32> {
    self
      .peers
      .iter()
      .flat_map(|(server, peer)| {
        peer
          .voiced()
          .iter()
          .filter(|&&seat| peer.seats.iter().any(|one| one.seat == seat && !one.muted))
          .filter_map(|seat| self.aliases.get(&(server.clone(), *seat)).copied())
      })
      .collect()
  }

  // The state last told, told again where the voiced seats are no longer those it names.
  pub(super) fn marked(&mut self, now: Vec<u32>) {
    let Some((note @ Note::State { .. }, at)) = &mut self.told else { return };
    let Note::State {
      voiced, sounded, ..
    } = note
    else {
      return;
    };

    if voiced.as_ref() == Some(&now) {
      return;
    }

    *voiced = Some(now);
    sounded.clone_from(&self.sounded);
    *at = Instant::now();

    let note = note.clone();

    self.note(&note);
  }

  pub(super) fn far_hears(&self) -> bool {
    self.peers.values().any(|peer| !peer.hearing.is_empty())
  }

  /// The line `from`, a seat here, is heard on at each server its sound reaches over UDP now, each told of a
  /// line that carries it from now.
  pub(super) fn roads(&mut self, from: u32, seated: impl Fn(u32) -> bool) -> Vec<(ServerName, usize)> {
    let mut roads = Vec::new();
    let mut fresh = Vec::new();

    for (server, link) in &mut self.links {
      let Some(road) = link.way.road.as_mut().filter(|road| road.takes()) else { continue };
      let Some((at, new)) = road.lines.of(from, &seated) else { continue };

      if new {
        fresh.push((server.clone(), road.lines.number(at)));
      }

      if road.settled(at, new) {
        roads.push((server.clone(), at));
      }
    }

    for (server, line) in fresh {
      let word = Step::Line { line, seat: from };

      self.note_to(&server, &Note::Udp { word });
    }

    roads
  }

  pub(super) fn write(
    &mut self,
    roads: &[(ServerName, usize)],
    source: Option<u64>,
    length: u64,
    opus: &Arc<[u8]>,
  ) {
    for (server, at) in roads {
      let road = self.links.get_mut(server).and_then(|link| link.way.road.as_mut());

      if let Some(road) = road {
        road.send(*at, source, length, opus.clone());
      }
    }
  }

  /// Whether a server is left that takes a frame over its websocket, `roads` taking theirs over UDP.
  pub(super) fn framed(&self, roads: &[(ServerName, usize)]) -> bool {
    self.links.keys().any(|server| !roads.iter().any(|(taken, _)| taken == server))
  }

  /// A frame of this server's `seat` sent over the websocket to every server but those of `roads`.
  pub(super) fn spread(
    &mut self,
    roads: &[(ServerName, usize)],
    seat: u32,
    rate: u32,
    samples: &[u8],
    millis: u64,
  ) {
    let plain = [&rate.to_le_bytes(), samples].concat();

    self.send(seat, millis, &plain, |server| !roads.iter().any(|(taken, _)| taken == server));
  }

  // Sealed once for every link it goes to, its number never given again.
  fn send(&mut self, seat: u32, millis: u64, plain: &[u8], to: impl Fn(&ServerName) -> bool) {
    let (Some((room, me)), Some(key)) = (&self.me, &self.key) else { return };

    if self.links.is_empty() {
      return;
    }

    self.number += 1;

    match seal_frame(*room, me, key, self.generation, seat, self.number, plain) {
      Ok(frame) => {
        for (_, link) in self.links.iter().filter(|(server, _)| to(server)) {
          link.out.hear(seat, millis, Out::Sound(frame.clone()));
        }
      }
      Err(why) => eprintln!("bmo-receiver: a talk frame was not sealed: {why}"),
    }
  }

  fn note(&mut self, note: &Note) {
    self.noted_to(note, |_| true);
  }

  fn note_to(&mut self, server: &ServerName, note: &Note) {
    self.noted_to(note, |one| one == server);
  }

  fn noted_to(&mut self, note: &Note, to: impl Fn(&ServerName) -> bool) {
    match serde_json::to_vec(note) {
      Ok(plain) => self.send(0, 0, &plain, to),
      Err(why) => eprintln!("bmo-receiver: a talk note was not written: {why}"),
    }
  }

  // A key of its own for the servers now connected, sent to each before anything sealed under it.
  fn rekey(&mut self) {
    let (Some((room, me)), Some(secret)) = (&self.me, &self.secret) else { return };
    let key = RoomKey(drawn());

    self.generation += 1;

    let mut servers: BTreeSet<ServerName> = self.links.keys().cloned().collect();

    servers.insert(me.clone());

    for (server, link) in &self.links {
      let way = Way {
        room: *room,
        from: me,
        to: server,
        link: &link.ticket,
      };
      let grant = Grant::new(way, self.generation, servers.clone(), &key, &link.sealing, drawn(), secret);

      match grant.map(|grant| serde_json::to_string(&grant)) {
        Ok(Ok(written)) => link.out.hear(0, 0, Out::Note(written)),
        _ => eprintln!("bmo-receiver: the talk's key was not sealed to {server}"),
      }
    }

    self.key = Some(key);
  }

  pub(super) fn carrying(&mut self) -> bool {
    let wait = Duration::from_millis(policy().turn_wait_ms);

    self.carrying.retain(|_, line| line.since.elapsed() < wait);
    self.early.retain(|_, (since, _)| since.elapsed() < wait);

    self.carrying.values().any(|line| !line.told)
  }

  pub(super) fn keep(&mut self, line: Kept) {
    self.lines.push_back(line);

    while self.lines.len() > REMEMBERED {
      self.lines.pop_front();
    }
  }

  pub(super) fn named(&self, name: &LineName) -> Option<&Kept> {
    self.lines.iter().find(|line| line.name == *name)
  }

  /// The name of the line kept here as `message`.
  pub(super) fn name_of(&self, message: i64) -> Option<LineName> {
    self
      .lines
      .iter()
      .rev()
      .find(|line| line.message.message_id == message)
      .map(|line| line.name.clone())
  }

  /// The seat that said the line and the number it is kept under here.
  pub(super) fn spoken(&self, name: &LineName) -> Option<(u32, i64)> {
    self.named(name).map(|line| (line.seat, line.message.message_id))
  }

  // Each server is told no seat is left here before its link closes, so none waits on a lost link for them.
  pub(super) fn end(&mut self) {
    self.note(&Note::State {
      seats: Vec::new(),
      hearing: Vec::new(),
      voiced: Some(Vec::new()),
      words: Vec::new(),
      floor: None,
      wants: false,
      playing: false,
      used: self.used.clone(),
      sounded: None,
      udp: false,
    });

    for link in self.links.values() {
      link.out.end();
    }
  }

  /// When the seat numbered `seat` here last said a line after the one kept as `after`.
  pub(super) fn said_after(&self, seat: u32, after: i64) -> Option<i64> {
    let from = self
      .lines
      .iter()
      .position(|line| line.message.message_id == after)
      .map_or(0, |at| at + 1);

    self
      .lines
      .iter()
      .skip(from)
      .rev()
      .find(|line| line.seat == seat)
      .map(|line| line.message.sent_at)
  }

  pub(super) fn latest_of(&self, seats: &[u32]) -> Option<(u32, i64)> {
    self
      .lines
      .iter()
      .rev()
      .find(|line| seats.contains(&line.seat))
      .map(|line| (line.seat, line.message.sent_at))
  }

  /// Whether this server's supervisor may begin a line now, the leave to do so spent where it may.
  pub(super) fn takes_floor(&mut self) -> bool {
    let Some(me) = self.me().cloned() else { return true };

    if self.links.is_empty() {
      return true;
    }

    match self.floor.clone() {
      Some(floor) if floor.0 == me && self.used.as_ref() != Some(&floor) => {
        self.used = Some(floor);

        true
      }
      _ => false,
    }
  }

  // Whose supervisor speaks next, settled by the deciding server alone: the holder until its line is over, then
  // the longest waiting.
  fn settle_floor(&mut self, wants: bool, playing: bool) {
    let Some(me) = self.me().cloned() else { return };

    if !self.decides() || self.links.is_empty() {
      return;
    }

    let mut states: BTreeMap<ServerName, Airing> = self
      .links
      .keys()
      .filter_map(|server| {
        let peer = self.peers.get(server)?;

        Some((server.clone(), (peer.wants, peer.playing, peer.used.clone())))
      })
      .collect();

    states.insert(me.clone(), (wants, playing, self.used.clone()));

    if let Some(floor) = self.floor.clone() {
      let done = states
        .get(&floor.0)
        .is_none_or(|(wants, playing, used)| !playing && (used.as_ref() == Some(&floor) || !wants));

      if done || floor.0 == me && self.used.as_ref() == Some(&floor) && !playing {
        self.floor = None;
      }
    }

    self.queue.retain(|server| states.get(server).is_some_and(|state| state.0));

    for (server, state) in &states {
      if state.0 && !self.queue.contains(server) {
        self.queue.push(server.clone());
      }
    }

    // One still heard from an earlier deciding server's leave is waited out.
    if self.floor.is_none() && !states.values().any(|state| state.1) && !self.queue.is_empty() {
      self.floors = self.floors.max(u64::try_from(now_ms()).unwrap_or_default()) + 1;
      self.floor = Some((self.queue.remove(0), self.floors));
    }
  }
}

fn federation(receiver: &Receiver) -> Option<Arc<Federation>> {
  receiver.federation().cloned()
}

/// The room's talk shared from now with the other servers of its federated room, where it is one.
pub async fn opened(receiver: &Receiver, chat: i64) -> Result<(), Fault> {
  let Some(federation) = federation(receiver) else { return Ok(()) };
  let Some(room) = store::talk_room_of(receiver.db(), chat).await? else { return Ok(()) };
  let secret = federation.keys()?.current();
  let talk = receiver.group_talks().with(chat, |group| {
    group.mesh.me = Some((room, federation.name.clone()));
    group.mesh.secret = Some(Arc::new(secret));

    group.state.id
  });

  if let Some(talk) = talk {
    tokio::spawn(run(receiver.clone(), chat, room, talk));
  }

  Ok(())
}

/// Whether another server's people are in the room.
pub async fn shared(receiver: &Receiver, chat: i64) -> Result<bool, Fault> {
  let Some(room) = store::talk_room_of(receiver.db(), chat).await? else {
    return Ok(false);
  };

  Ok(servers(receiver, room).await.is_some_and(|servers| servers.len() > 1))
}

/// Whether the talk `server` numbers `talk` still stands there for the room.
pub async fn stands_at(receiver: &Receiver, chat: i64, server: &str, talk: i64) -> Result<bool, Fault> {
  let (Some(federation), Ok(server)) = (federation(receiver), server.parse::<ServerName>()) else {
    return Ok(false);
  };
  let Some(room) = store::talk_room_of(receiver.db(), chat).await? else {
    return Ok(false);
  };
  let found = talks::standing(&federation, room, &server).await;

  Ok(found.map_err(|why| Fault::new(why.to_string()))? == Some(talk))
}

/// The room number of the talk standing here for a federated room.
pub async fn standing(receiver: &Receiver, room: RoomId) -> Result<Option<i64>, Fault> {
  let chat = store::talk_chat_of(receiver.db(), room).await?;

  Ok(chat.filter(|chat| receiver.group_talks().stands(*chat)))
}

// The servers of the room now and the keys each is known by there.
async fn servers(
  receiver: &Receiver,
  room: RoomId,
) -> Option<BTreeMap<ServerName, (PublicKey, SealingKey)>> {
  let events = store::events(receiver.db(), room).await.ok()?;
  let known = resolve(room, &events).ok()?;

  Some(
    known
      .state
      .current_servers()
      .into_iter()
      .filter_map(|server| {
        let keys = known.state.servers.get(server)?;

        Some((server.clone(), (keys.signing, keys.sealing)))
      })
      .collect(),
  )
}

async fn run(receiver: Receiver, chat: i64, room: RoomId, talk: i64) {
  let look = Duration::from_millis(policy().mesh_look_ms);
  let mut dialled: Option<Instant> = None;
  let since = now_ms();

  loop {
    let stands = receiver.group_talks().state(chat).is_some_and(|state| state.id == talk);

    if !stands || receiver.stopping() {
      return;
    }

    if dialled.is_none_or(|at| at.elapsed() >= Duration::from_millis(policy().mesh_dial_ms)) {
      dialled = Some(Instant::now());
      dial(&receiver, chat, room).await;
    }

    expire(&receiver, chat).await;
    tell(&receiver, chat).await;
    road::due(&receiver, chat, talk);
    due(&receiver, chat).await;
    tell_copies(&receiver, chat, since - i64::try_from(policy().turn_wait_ms).unwrap_or_default()).await;
    tokio::time::sleep(look).await;
  }
}

// Every server of the room not yet connected, asked whether the talk is open there.
async fn dial(receiver: &Receiver, chat: i64, room: RoomId) {
  let Some(federation) = federation(receiver) else { return };
  let Some(servers) = servers(receiver, room).await else { return };
  let wanted = receiver.group_talks().with(chat, |group| {
    // Closing one draws the next key, so a server put out of the room reads nothing sent after.
    for (_, link) in group.mesh.links.iter().filter(|(server, _)| !servers.contains_key(*server)) {
      link.out.close();
    }

    servers
      .into_keys()
      .filter(|server| federation.name < *server && !group.mesh.links.contains_key(server))
      .filter(|server| group.mesh.dialling.insert(server.clone()))
      .collect::<Vec<_>>()
  });

  for server in wanted.unwrap_or_default() {
    let (receiver, federation) = (receiver.clone(), federation.clone());

    tokio::spawn(async move {
      let found = talks::dial(&federation, room, &server).await;

      receiver.group_talks().with(chat, |group| group.mesh.dialling.remove(&server));

      if let Ok(Some((ticket, pipe))) = found {
        linked(&receiver, chat, server, ticket, pipe).await;
      }
    });
  }
}

/// One connection with `server` for the room's talk, carried until it ends.
pub async fn linked(receiver: &Receiver, chat: i64, server: ServerName, ticket: String, pipe: Pipe) {
  let Some(federation) = federation(receiver) else { return };
  let Ok(Some(room)) = store::talk_room_of(receiver.db(), chat).await else { return };
  let Some((signing, sealing)) = servers(receiver, room).await.and_then(|mut all| all.remove(&server))
  else {
    return;
  };
  let out = Arc::new(Listener::default());
  let link = Link {
    out: out.clone(),
    opener: None,
    ticket,
    signing,
    sealing,
    way: road::Way::default(),
  };
  let joined = receiver.group_talks().with(chat, |group| {
    if let Some(before) = group.mesh.links.insert(server.clone(), link) {
      before.out.close();
    }

    group.mesh.peers.entry(server.clone()).or_default().lost = None;
    group.mesh.rekey();
  });

  if joined.is_none() {
    return;
  }

  let Pipe { mut to, mut from } = pipe;
  let writes = async {
    while let Some(next) = out.next().await {
      let wire = match next {
        Out::Note(text) => Wire::Text(text),
        Out::Sound(frame) => Wire::Binary(frame),
      };

      if to.send(wire).await.is_err() {
        break;
      }
    }

    let _ = to.close().await;
  };
  let reads = async {
    let silent = Duration::from_millis(policy().link_silent_ms);

    while let Ok(Some(wire)) = tokio::time::timeout(silent, from.next()).await {
      if !took(receiver, &federation, chat, room, &server, &out, wire).await {
        break;
      }
    }
  };

  tokio::select! {
    () = writes => {}
    () = reads => {}
    () = receiver.stopped() => {}
  }

  out.close();
  receiver.group_talks().with(chat, |group| {
    let mesh = &mut group.mesh;

    if !mesh.links.get(&server).is_some_and(|link| Arc::ptr_eq(&link.out, &out)) {
      return;
    }

    mesh.links.remove(&server);

    if let Some(peer) = mesh.peers.get_mut(&server) {
      peer.lost = Some(Instant::now());
      peer.hearing.clear();
      peer.voiced = None;
      (peer.wants, peer.playing) = (false, false);
    }

    words_noted(group, &server, BTreeMap::new());

    let mesh = &mut group.mesh;

    if mesh.playing.as_ref().is_some_and(|playing| playing.server == server) {
      mesh.playing = None;
    }

    mesh.rekey();
  });
}

// What came over a connection; whether to go on with it.
async fn took(
  receiver: &Receiver,
  federation: &Federation,
  chat: i64,
  room: RoomId,
  server: &ServerName,
  out: &Arc<Listener>,
  wire: Wire,
) -> bool {
  let secret = match &wire {
    Wire::Text(_) => federation.keys().ok().map(|held| held.current()),
    Wire::Binary(_) => None,
  };
  let opened = receiver.group_talks().with(chat, |group| {
    let link = group.mesh.links.get_mut(server).filter(|link| Arc::ptr_eq(&link.out, out))?;

    match wire {
      Wire::Text(text) => {
        let grant: Grant = serde_json::from_str(&text).ok()?;
        let way = Way {
          room,
          from: server,
          to: &federation.name,
          link: &link.ticket,
        };
        let key = grant.open(way, &link.signing, secret.as_ref()?).ok()?;

        link.opener = Some(Opener::new(room, server.clone(), grant.generation, key));

        Some(None)
      }
      Wire::Binary(frame) => link.opener.as_mut()?.open(&frame).ok().map(Some),
    }
  });

  match opened.flatten() {
    None => false,
    Some(None) => true,
    Some(Some((0, plain))) => match serde_json::from_slice::<Note>(&plain) {
      Ok(note) => {
        noted(receiver, chat, server, note).await;

        true
      }
      Err(_) => false,
    },
    Some(Some((seat, plain))) => {
      let Some((head, samples)) = plain.split_first_chunk::<4>() else { return true };
      let piece = Piece::Samples {
        rate: u32::from_le_bytes(*head),
        samples,
      };

      receiver.group_talks().with(chat, |group| heard_frame(group, server, seat, piece));

      true
    }
  }
}

// A frame of another server's seat, played to this server's listeners alone.
fn heard_frame(group: &mut Group, server: &ServerName, seat: u32, piece: Piece) {
  let Some(peer) = group.mesh.peers.get_mut(server) else { return };
  let Some(theirs) = peer.seats.iter().find(|one| one.seat == seat && !one.muted) else {
    return;
  };
  let supervisor = theirs.agent.is_some();
  let lasting = match &piece {
    Piece::Samples { rate, samples } => sound::framed(*rate, samples),
    Piece::Opus { opus, .. } => sound::lasting(opus),
  };
  let Some(millis) = lasting else { return };

  if !supervisor && !peer.paced.entry(seat).or_default().admits(millis) {
    return;
  }

  let Some(alias) = group.mesh.aliases.get(&(server.clone(), seat)).copied() else {
    return;
  };

  if let Some(playing) = group.mesh.playing.as_mut()
    && playing.server == *server
    && playing.seat == seat
  {
    let now = now_ms();
    let since = *playing.since.get_or_insert(now);

    playing.sent_ms += millis as i64;

    group.echoes.line(
      echo_of(alias, playing.line),
      (alias, &playing.words),
      &playing.words,
      since,
      now + millis as i64,
    );
  }

  let voiced = !supervisor && peer.voiced().contains(&seat);

  sound::shared(group, alias, piece, voiced);
}

// Another server's line among the echoes, under a number none of this room's messages has.
fn echo_of(seat: u32, line: i64) -> i64 {
  -((i64::from(seat) << 40) | (line & ((1 << 40) - 1)))
}

/// What `server` told of its own seats, its turns and its speaking.
pub async fn noted(receiver: &Receiver, chat: i64, server: &ServerName, note: Note) {
  match note {
    Note::State {
      mut seats,
      hearing,
      voiced,
      words,
      floor,
      wants,
      playing,
      used,
      sounded,
      udp,
    } => {
      seats.truncate(policy().far_seats_most);

      for seat in &mut seats {
        seat.name = seat.name.chars().take(policy().far_name_most).collect();
      }

      receiver
        .group_talks()
        .with(chat, |group| state_noted(group, server, seats, hearing, voiced, words));
      receiver.group_talks().with(chat, |group| {
        let decides = group.mesh.decider() == Some(server);

        if let Some(peer) = group.mesh.peers.get_mut(server) {
          (peer.wants, peer.playing, peer.used) = (wants, playing, used);
        }

        if decides {
          group.mesh.floor = floor;
        }

        if let Some(sounded) = sounded {
          sounded_noted(group, server, sounded);
        }
        if let Some(link) = group.mesh.links.get_mut(server) {
          link.way.offered = udp;
        }
      });
      ends_if_over(receiver, chat);
    }
    Note::Udp { word } => road::noted(receiver, chat, server, word),
    Note::Turn {
      line,
      earlier,
      to,
      seat,
      chance,
    } => {
      receiver.group_talks().with(chat, |group| {
        if group.mesh.decider() != Some(server) {
          return;
        }

        let pending = Pending {
          from: server.clone(),
          line,
          earlier,
          seat,
          chance,
          since: Instant::now(),
        };

        if group.mesh.me() == Some(&to) {
          group.mesh.pending.push(pending);

          if group.mesh.pending.len() > REMEMBERED {
            group.mesh.pending.remove(0);
          }
        } else if !chance {
          let key = format!("{to}/{seat}");

          words::talked_with(group, &key, &pending.line);
        }
      });
      due(receiver, chat).await;
    }
    Note::Sounding {
      seat,
      line,
      words,
      on,
      made_way,
      whole,
    } => {
      receiver.group_talks().with(chat, |group| {
        if made_way {
          made_way_noted(group, server, seat, line);
        } else {
          sounding_noted(group, server, (seat, line), words, (on, whole));
        }
      });
    }
    Note::Cut {
      began_ago,
      ended_ago,
      stops,
      words,
    } => {
      let now = now_ms();
      let span = (now - began_ago.max(0), now - ended_ago.max(0));

      match stops {
        Some(stops) => match words {
          Some(number) => words::stopped_elsewhere(receiver, chat, (server.clone(), number), &stops).await,
          None => stopped_noted(receiver, chat, &stops, span).await,
        },
        // A server that names no line stops the one sounding when the person began.
        None => drop(super::turns::cut_here(receiver, chat, None, span)),
      }
    }
    Note::Rested { seat, line } => {
      receiver.group_talks().with(chat, |group| {
        let Some(alias) = group.mesh.aliases.get(&(server.clone(), seat)).copied() else {
          return;
        };

        group.mesh.resting.push(Resting {
          line: (server.clone(), line),
          seat: alias,
          since: Instant::now(),
        });

        if group.mesh.resting.len() > REMEMBERED {
          group.mesh.resting.remove(0);
        }
      });
      due(receiver, chat).await;
    }
    Note::Copied {
      origin,
      line,
      copies,
    } => copied(receiver, chat, server, (origin, line), copies).await,
  }
}

// On a task of its own: ending the talk closes the link this word came over, which would drop a wait on it.
fn ends_if_over(receiver: &Receiver, chat: i64) {
  let groups = receiver.group_talks().clone();
  let Some((talk, true)) = groups.with(chat, |group| (group.state.id, super::over(group))) else {
    return;
  };
  let receiver = receiver.clone();

  tokio::spawn(async move {
    let _changing = groups.changing.lock().await;

    if groups.with(chat, |group| group.state.id) == Some(talk)
      && let Err(why) = super::end_if_over(&receiver, chat).await
    {
      eprintln!("chat {chat}: the talk's end was not written down: {}", why.detail);
    }
  });
}

/// The numbers `teller` says a copy of a line has on the outside messenger, so it is not taken for a new message
/// when it comes back; each telling is kept, also one that comes before its line.
pub async fn copied(
  receiver: &Receiver,
  chat: i64,
  teller: &ServerName,
  line: LineName,
  copies: Vec<(String, i64)>,
) {
  if !matches!(store::bound_room(receiver.db(), chat).await, Ok(Some(_))) {
    return;
  }

  let messengers = links::messengers(receiver, chat).await.unwrap_or_default();
  let copies: Vec<(String, i64)> = copies
    .into_iter()
    .filter(|(provider, _)| messengers.contains(provider))
    .take(COPIES_MOST)
    .collect();
  let message = receiver
    .group_talks()
    .with(chat, |group| match group.mesh.carrying.get_mut(&line) {
      Some(carrying) if carrying.takes(teller, &line.0) => {
        carrying.told = true;

        Some(carrying.message)
      }
      Some(_) => None,
      None => {
        if group.mesh.early.len() < REMEMBERED || group.mesh.early.contains_key(&line) {
          let (_, told) = group.mesh.early.entry(line.clone()).or_insert((Instant::now(), vec![]));

          if told.len() < COPIES_MOST {
            told.push((teller.clone(), copies.clone()));
          }
        }

        None
      }
    })
    .flatten();

  if let Some(message) = message {
    stood(receiver, chat, message, &copies).await;
  }
}

async fn stood(receiver: &Receiver, chat: i64, message: i64, copies: &[(String, i64)]) {
  for (provider, number) in copies {
    let kept = providers::stood(receiver.db(), chat, message, provider, Some(*number)).await;

    if let Err(why) = kept {
      eprintln!("chat {chat}: a copy another server carried was not written down: {}", why.detail);
    }
  }
}

/// Another server is carrying `line`, kept here as `message`, to the outside messenger: the server that said it
/// where `by_origin`, else one that did not.
pub async fn carries(receiver: &Receiver, chat: i64, line: LineName, message: i64, by_origin: bool) {
  let early = receiver
    .group_talks()
    .with(chat, |group| {
      let mut carrying = Carrying {
        since: Instant::now(),
        message,
        by_origin,
        told: false,
      };
      let early: Vec<(String, i64)> = group
        .mesh
        .early
        .remove(&line)
        .map(|(_, told)| told)
        .unwrap_or_default()
        .into_iter()
        .filter(|(teller, _)| carrying.takes(teller, &line.0))
        .flat_map(|(_, copies)| copies)
        .collect();

      carrying.told = !early.is_empty();

      group.mesh.carrying.insert(line.clone(), carrying);

      early
    })
    .unwrap_or_default();

  stood(receiver, chat, message, &early).await;
}

/// This server carried another's `line`, kept here as `message`: the numbers of its copies, told to the others.
pub async fn carried_for(receiver: &Receiver, chat: i64, (origin, line): LineName, message: i64) {
  let sql = r#"SELECT "provider", "provider_message_id" FROM "room_deliveries"
    WHERE "chat_id" = $1 AND "message_id" = $2 AND "provider_message_id" IS NOT NULL"#;
  let rows = match all(receiver.db(), sql, vec![chat.into(), message.into()]).await {
    Ok(rows) => rows,
    Err(why) => return eprintln!("chat {chat}: the talk's copies were not read: {}", why.detail),
  };
  let copies = rows
    .iter()
    .filter_map(|row| {
      Some((row.try_get("", "provider").ok()?, row.try_get("", "provider_message_id").ok()?))
    })
    .collect();

  receiver.group_talks().with(chat, |group| {
    group.mesh.note(&Note::Copied {
      origin,
      line,
      copies,
    })
  });
}

// The numbers the outside messenger gave this server's copies of the talk's lines, or that it took none, told to
// the other servers.
async fn tell_copies(receiver: &Receiver, chat: i64, since: i64) {
  if !matches!(store::bound_room(receiver.db(), chat).await, Ok(Some(_))) {
    return;
  }

  let sql = r#"SELECT "l"."message_id", "d"."provider", "d"."provider_message_id" FROM "group_talk_lines" "l"
    JOIN "room_deliveries" "d" ON "d"."chat_id" = "l"."chat_id" AND "d"."message_id" = "l"."message_id"
    WHERE "l"."chat_id" = $1 AND "l"."said_at" >= $2
      AND ("d"."provider_message_id" IS NOT NULL OR "d"."outcome" <> 'taken')"#;
  let rows = match all(receiver.db(), sql, vec![chat.into(), since.into()]).await {
    Ok(rows) => rows,
    Err(why) => return eprintln!("chat {chat}: the talk's copies were not read: {}", why.detail),
  };
  let mut fresh: BTreeMap<i64, Vec<(String, i64)>> = BTreeMap::new();

  receiver.group_talks().with(chat, |group| {
    let Some(me) = group.mesh.me().cloned() else { return };

    for row in &rows {
      let (Ok(message), Ok(provider)) =
        (row.try_get::<i64>("", "message_id"), row.try_get::<String>("", "provider"))
      else {
        continue;
      };
      let number = row.try_get::<i64>("", "provider_message_id").ok();

      if group.mesh.copied.insert((message, provider.clone(), number.unwrap_or_default())) {
        fresh.entry(message).or_default().extend(number.map(|number| (provider, number)));
      }
    }

    for (line, copies) in &fresh {
      group.mesh.note(&Note::Copied {
        origin: me.clone(),
        line: *line,
        copies: copies.clone(),
      });
    }
  });
}

// One telling of a line's copy numbers: the server that told and the numbers.
type Telling = (ServerName, Vec<(String, i64)>);

// A line another server carries to the outside messenger, kept for every telling of its numbers until the wait is
// over.
struct Carrying {
  since: Instant,
  message: i64,
  by_origin: bool,
  told: bool,
}

impl Carrying {
  fn takes(&self, teller: &ServerName, origin: &ServerName) -> bool {
    (teller == origin) == self.by_origin
  }
}

// What `server`'s people are saying from now, each change told to the seats here.
fn words_noted(group: &mut Group, server: &ServerName, words: BTreeMap<u32, String>) {
  let Some(peer) = group.mesh.peers.get_mut(server) else { return };
  let before = std::mem::replace(&mut peer.words, words.clone());
  let seats: BTreeSet<u32> = before.keys().chain(words.keys()).copied().collect();

  for seat in seats.into_iter().filter(|seat| before.get(seat) != words.get(seat)) {
    let alias = group.mesh.alias(server, seat);

    sound::show(group, alias, words.get(&seat).map_or("", String::as_str));
  }
}

fn state_noted(
  group: &mut Group,
  server: &ServerName,
  seats: Vec<Theirs>,
  hearing: Vec<u32>,
  voiced: Option<Vec<u32>>,
  words: Vec<Words>,
) {
  if !group.mesh.links.contains_key(server) {
    return;
  }

  for seat in &seats {
    group.mesh.alias(server, seat.seat);
  }

  let Some(peer) = group.mesh.peers.get_mut(server) else { return };
  let came: Vec<String> = people_beside(&seats, &peer.seats);
  let went: Vec<String> = people_beside(&peer.seats, &seats);

  for seat in peer.seats.iter().filter(|one| !seats.iter().any(|now| now.seat == one.seat)) {
    if let Some(alias) = group.mesh.aliases.get(&(server.clone(), seat.seat)) {
      group.converters.remove(alias);
    }
  }

  let seated = |seat: &u32| seats.iter().any(|one| one.seat == *seat);

  peer.hearing = hearing.into_iter().filter(seated).collect();
  peer.voiced = voiced.map(|voiced| voiced.into_iter().filter(seated).collect());
  peer.seats = seats;

  let words = words
    .into_iter()
    .filter(|said| peer.seats.iter().any(|one| one.seat == said.seat && one.agent.is_none() && !one.muted))
    .map(|said| (said.seat, sound::shown(&said.words)))
    .filter(|(_, words)| !words.is_empty())
    .collect();

  words_noted(group, server, words);

  for (said, names) in [(&policy().joined, came), (&policy().left, went)] {
    for name in names {
      group.state.events.push(fill_marks(said, &[("name", &name)]));
    }
  }
}

// The people of `seats` that `other` does not seat.
fn people_beside(seats: &[Theirs], other: &[Theirs]) -> Vec<String> {
  seats
    .iter()
    .filter(|seat| seat.agent.is_none() && !other.iter().any(|one| one.seat == seat.seat))
    .map(|seat| seat.name.clone())
    .collect()
}

fn sounding_noted(
  group: &mut Group,
  server: &ServerName,
  (seat, line): (u32, i64),
  words: String,
  (on, whole): (bool, bool),
) {
  let supervisor = group
    .mesh
    .peers
    .get(server)
    .is_some_and(|peer| peer.seats.iter().any(|one| one.seat == seat && one.agent.is_some()));

  if !supervisor {
    return;
  }

  let alias = group.mesh.alias(server, seat);
  let message = group.mesh.named(&(server.clone(), line)).map(|line| line.message.message_id);

  let mut reach = None;

  if on {
    // A line said again after giving way was counted as it first sounded.
    let again = group
      .mesh
      .playing
      .as_ref()
      .is_some_and(|playing| playing.server == *server && playing.line == line);

    if !again {
      group.air.heard_one();
    }

    group.mesh.playing = Some(FarPlaying {
      server: server.clone(),
      seat,
      line,
      words,
      since: None,
      made_way: false,
      sent_ms: 0,
      told: None,
    });
  } else {
    // Each server's words come over its own link, so this may follow the start of another's line.
    let over = group.mesh.playing.take_if(|over| over.server == *server && over.line == line);

    reach = over.and_then(|over| over.reach());
  }

  sound::told(group, &sound::line_note(alias, message, on, reach, (!on).then_some(whole)));
}

// How far another server's sounding line has come, told to the seats here where that is news.
fn sounded_noted(group: &mut Group, server: &ServerName, at: Sounded) {
  let message = group.mesh.named(&(server.clone(), at.line)).map(|line| line.message.message_id);
  let Some(playing) = group.mesh.playing.as_mut().filter(|playing| {
    playing.server == *server && playing.seat == at.seat && playing.line == at.line && !playing.made_way
  }) else {
    return;
  };
  let told = Some((message, at.at_ms, at.of_ms));

  if playing.told == told {
    return;
  }

  playing.told = told;

  let alias = group.mesh.alias(server, at.seat);

  sound::told(group, &sound::line_note(alias, message, true, Some((at.at_ms, at.of_ms)), None));
}

/// The number this room keeps another server's line under, `of` being its number among the echoes.
pub(super) fn kept_as(group: &Group, of: i64) -> Option<i64> {
  let line = group.mesh.lines.iter().find(|line| echo_of(line.seat, line.name.1) == of)?;

  Some(line.message.message_id)
}

/// Another server's line waiting to be said again, under its number among the echoes.
pub(super) fn given_way(group: &Group) -> Option<i64> {
  let playing = group.mesh.playing.as_ref().filter(|playing| playing.made_way)?;
  let alias = group.mesh.aliases.get(&(playing.server.clone(), playing.seat))?;

  Some(echo_of(*alias, playing.line))
}

/// Another server's line begun by `by` with sound of it yet to come, under its number among the echoes.
pub(super) fn still_said(group: &Group, by: i64) -> Option<i64> {
  let playing = group.mesh.playing.as_ref().filter(|playing| !playing.all_came())?;
  let alias = group.mesh.aliases.get(&(playing.server.clone(), playing.seat))?;

  playing.since.filter(|since| *since <= by).map(|_| echo_of(*alias, playing.line))
}

// Another server's line that gave way to a person: silent to the seats here, and still the one playing.
fn made_way_noted(group: &mut Group, server: &ServerName, seat: u32, line: i64) {
  let Some(playing) = group.mesh.playing.as_mut() else { return };

  if playing.server != *server || playing.seat != seat || playing.line != line {
    return;
  }

  playing.made_way = true;

  let reach = playing.reach();

  playing.told = None;

  let alias = group.mesh.alias(server, seat);
  let message = group.mesh.named(&(server.clone(), line)).map(|line| line.message.message_id);

  sound::told(group, &sound::line_note(alias, message, false, reach, Some(false)));
}

/// This server's own line starting, told to the others with its words.
pub(super) fn sounding(receiver: &Receiver, chat: i64, seat: u32, line: i64, words: &str) {
  receiver.group_talks().with(chat, |group| {
    group.mesh.note(&Note::Sounding {
      seat,
      line,
      words: words.to_owned(),
      on: true,
      made_way: false,
      whole: false,
    });
  });
}

/// How far this server's own line has sounded, which its next state tells the others.
pub(super) fn sounded(receiver: &Receiver, chat: i64, sounded: Sounded) {
  receiver.group_talks().with(chat, |group| group.mesh.sounded = Some(sounded));
}

/// This server's own line is over, `whole` where it was said to its end, told to the others.
pub(super) fn silenced(receiver: &Receiver, chat: i64, seat: u32, line: i64, whole: bool) {
  receiver.group_talks().with(chat, |group| {
    group.mesh.sounded = None;
    group.mesh.note(&Note::Sounding {
      seat,
      line,
      words: String::new(),
      on: false,
      made_way: false,
      whole,
    });
  });
}

/// This server's own line gave way to a person, told to the others.
pub(super) fn gave_way(receiver: &Receiver, chat: i64, seat: u32, line: i64) {
  receiver.group_talks().with(chat, |group| {
    group.mesh.sounded = None;
    group.mesh.note(&Note::Sounding {
      seat,
      line,
      words: String::new(),
      on: false,
      made_way: true,
      whole: false,
    });
  });
}

/// Another server's line a person here spoke over.
pub(super) struct FarCut {
  pub line: LineName,
  /// How far it was heard.
  pub seconds: f64,
  /// The number this room keeps it under and its words, none where they have not come.
  pub kept: Option<(i64, String)>,
}

/// The line `of` another server is playing, as a person here spoke over it: how far it was, for that server to
/// stop it once told.
pub(super) fn cut(receiver: &Receiver, chat: i64, of: i64, began: i64) -> Option<FarCut> {
  let cut = receiver.group_talks().with(chat, |group| {
    let playing = group.mesh.playing.as_ref()?;
    let alias = *group.mesh.aliases.get(&(playing.server.clone(), playing.seat))?;
    let since = playing.since.filter(|_| echo_of(alias, playing.line) == of)?;
    let line = (playing.server.clone(), playing.line);
    let heard_ms = if playing.made_way { 0 } else { (began - since).clamp(0, playing.sent_ms) };
    let kept = group.mesh.named(&line).map(|kept| (kept.message.message_id, kept.message.text.clone()));

    Some(FarCut {
      line,
      seconds: heard_ms as f64 / 1000.0,
      kept,
    })
  });

  cut.flatten()
}

/// The words `words`, which cut `line` before its own words came, to be marked with the cut once they have.
pub(super) fn awaits_text(group: &mut Group, line: LineName, words: i64, seconds: f64) {
  group.mesh.unmarked.push_back(Unmarked {
    line,
    words,
    seconds,
  });

  while group.mesh.unmarked.len() > REMEMBERED {
    group.mesh.unmarked.pop_front();
  }
}

/// The cuts whose line's words have come kept with the words that made them.
pub(super) async fn mark_cuts(receiver: &Receiver, chat: i64) {
  let ready = receiver.group_talks().with(chat, |group| {
    let mut ready = Vec::new();

    for unmarked in std::mem::take(&mut group.mesh.unmarked) {
      let Some(line) = group.mesh.named(&unmarked.line) else {
        group.mesh.unmarked.push_back(unmarked);
        continue;
      };
      let cut = live::Cut {
        message_id: line.message.message_id,
        seconds: unmarked.seconds,
        at: None,
      };

      ready.push((unmarked.words, cut, line.message.text.clone()));
    }

    ready
  });

  for (words, cut, text) in ready.unwrap_or_default() {
    let cut = live::placed(receiver.db(), chat, cut, &text, None).await;

    match live::keep_cut(receiver.db(), (chat, words), &cut).await {
      Ok(()) => receiver.news().publish(&crate::events::message_changed(chat, words)),
      Err(why) => eprintln!("chat {chat}: the cut of a line spoken over was not kept: {}", why.detail),
    }
  }
}

/// The line numbered `of` among the echoes, as every server names it, and its supervisor's seat there.
pub(super) fn stops_of(group: &Group, of: i64) -> Option<(LineName, u32)> {
  // This room numbers its own lines either way from zero; only another server's stands this far below.
  if of > -(i64::from(FAR_SEATS) << 40) {
    let (by, _) = group.echoes.said_of(of)?;

    return Some(((group.mesh.me()?.clone(), of), by));
  }

  // Read off the number itself, so a line over or never kept here is still named.
  let alias = u32::try_from(-of >> 40).ok()?;
  let ((server, seat), _) = group.mesh.aliases.iter().find(|(_, one)| **one == alias)?;

  // The number's sign is given back from the highest of the bits kept.
  Some(((server.clone(), (-of << 24) >> 24), *seat))
}

/// A person's words here stopped `stops`: every other server told, first as they are judged so that the one playing
/// it stops it, then with the number they were kept under so that the deciding one knows whom they stopped.
pub(super) fn stopped(
  group: &mut Group,
  stops: &(LineName, u32),
  (began, ended): (i64, i64),
  words: Option<i64>,
) {
  let now = now_ms();

  group.mesh.note(&Note::Cut {
    began_ago: now - began,
    ended_ago: now - ended,
    stops: Some(stops.clone()),
    words,
  });
}

// Another server's person stopped a line: cut here where it is this server's.
async fn stopped_noted(receiver: &Receiver, chat: i64, (line, by): &(LineName, u32), span: (i64, i64)) {
  let agent = receiver.group_talks().with(chat, |group| {
    let mine = group.mesh.me() == Some(&line.0);

    group.state.seat(*by).filter(|_| mine).and_then(|seat| seat.agent.clone())
  });

  if let Some(Some(agent)) = agent {
    super::turns::stop(receiver, chat, &agent, line.1, span).await;
  }
}

/// A part with more to come was the last one of a person here: told to the deciding server.
pub(super) fn rested(group: &mut Group, seat: u32) {
  let carried = group
    .mesh
    .lines
    .iter()
    .rev()
    .find(|line| line.seat == seat && line.message.transcript.is_some());

  if let Some(line) = carried.map(|line| line.message.message_id) {
    group.mesh.note(&Note::Rested { seat, line });
  }
}

/// A turn given by this server, told to every other.
pub(super) fn turned(
  group: &mut Group,
  (to, seat): (ServerName, u32),
  message: i64,
  earlier: &[i64],
  chance: bool,
) {
  let Some(me) = group.mesh.me().cloned() else { return };
  let name = |message: i64| group.mesh.name_of(message).unwrap_or_else(|| (me.clone(), message));
  let note = Note::Turn {
    line: name(message),
    earlier: earlier.iter().map(|message| name(*message)).collect(),
    to,
    seat,
    chance,
  };

  group.mesh.note(&note);
}

// The seats of a server connected no longer than it is waited for are emptied.
async fn expire(receiver: &Receiver, chat: i64) {
  let away = receiver.talk_away();

  receiver.group_talks().with(chat, |group| {
    let gone: Vec<ServerName> = group
      .mesh
      .peers
      .iter()
      .filter(|(_, peer)| peer.lost.is_some_and(|lost| lost.elapsed() >= away))
      .map(|(server, _)| server.clone())
      .collect();

    for server in gone {
      let Some(peer) = group.mesh.peers.remove(&server) else { continue };

      for seat in &peer.seats {
        if let Some(alias) = group.mesh.aliases.get(&(server.clone(), seat.seat)) {
          group.converters.remove(alias);
        }
      }

      for name in people_beside(&peer.seats, &[]) {
        group.state.events.push(fill_marks(&policy().left, &[("name", &name)]));
      }
    }
  });
}

// This server's own seats as they stand, told when they change and now and then besides.
async fn tell(receiver: &Receiver, chat: i64) {
  let Some(state) = receiver.group_talks().state(chat) else { return };
  let alone = receiver.group_talks().with(chat, |group| {
    let alone = group.mesh.links.is_empty();

    if alone {
      group.mesh.told = None;
    }

    alone
  });

  if alone != Some(false) {
    return;
  }

  let mut seats = Vec::new();

  for seat in state.seats.iter().filter(|seat| seat.sits()) {
    let designated = match &seat.agent {
      Some(agent) => agents::registered(receiver, agent).await.ok().flatten(),
      None => None,
    };
    let forwardness = match &seat.agent {
      Some(agent) => Some(words::forwardness_of(receiver, agent).await.word().to_owned()),
      None => None,
    };

    seats.push(Theirs {
      seat: seat.id,
      name: seat.name.clone(),
      account: seat.account,
      agent: seat.agent.clone(),
      owner: seat.owner.clone(),
      called: designated.map(|one| one.call_names).unwrap_or_default(),
      forwardness,
      muted: seat.muted,
      deafened: seat.deafened,
      unable: seat.agent.as_ref().is_some_and(|agent| receiver.talk_lanes().unable(chat, agent)),
    });
  }

  let talks = receiver.live_talks();
  let hearing: Vec<u32> = state
    .people()
    .filter(|seat| !seat.muted)
    .filter(|seat| {
      talks
        .named(&super::talk_name(chat, state.id, seat.id))
        .is_some_and(|talk| talk.floor.speaks_since().is_some())
    })
    .map(|seat| seat.id)
    .collect();

  receiver.group_talks().with(chat, |group| {
    let wants = !hearing.is_empty() || group.mesh.far_hears();
    let wants = !wants && group.air.wants();
    let playing = group.air.plays();

    group.mesh.settle_floor(wants, playing);

    let words = group
      .saying
      .iter()
      .filter(|(_, one)| !one.words.is_empty())
      .map(|(&seat, one)| Words {
        seat,
        words: one.words.clone(),
      })
      .collect();
    let note = Note::State {
      seats,
      hearing,
      voiced: Some(sound::own_voiced(group)),
      words,
      floor: group.mesh.floor.clone(),
      wants,
      playing,
      used: group.mesh.used.clone(),
      sounded: group.mesh.sounded.clone(),
      udp: receiver.sound_udp().is_some(),
    };
    let beat = Duration::from_millis(policy().mesh_beat_ms);

    if group
      .mesh
      .told
      .as_ref()
      .is_none_or(|(before, at)| *before != note || at.elapsed() >= beat)
    {
      group.mesh.note(&note);
      group.mesh.told = Some((note, Instant::now()));
    }
  });
}

// The turns given to this server whose lines have now arrived; those whose lines never do are let go.
async fn due(receiver: &Receiver, chat: i64) {
  let order = receiver.group_talks().with(chat, |group| group.order.clone());
  let Some(order) = order else { return };
  let rested = {
    // A line is kept and judged under this lock, so none is taken for judged while it still waits.
    let _ordered = order.lock().await;

    receiver.group_talks().with(chat, |group| {
      let mesh = &mut group.mesh;
      let wait = Duration::from_millis(policy().turn_wait_ms);
      let mut rested = Vec::new();

      for resting in std::mem::take(&mut mesh.resting) {
        if mesh.named(&resting.line).is_some() {
          rested.push(resting.seat);
        } else if resting.since.elapsed() < wait {
          mesh.resting.push(resting);
        }
      }

      rested
    })
  };

  for seat in rested.unwrap_or_default() {
    let _ordered = order.lock().await;

    words::rested(receiver, chat, seat).await;
  }

  let due = receiver.group_talks().with(chat, |group| {
    let mesh = &mut group.mesh;
    let wait = Duration::from_millis(policy().turn_wait_ms);
    let mut due = Vec::new();

    for pending in std::mem::take(&mut mesh.pending) {
      let Some(line) = mesh.named(&pending.line).cloned() else {
        if pending.since.elapsed() < wait {
          mesh.pending.push(pending);
        }

        continue;
      };
      let once = (pending.line.clone(), pending.seat);

      if mesh.given.contains(&once) {
        continue;
      }

      mesh.given.push_back(once);

      while mesh.given.len() > REMEMBERED {
        mesh.given.pop_front();
      }

      let earlier: Vec<Inbound> = pending
        .earlier
        .iter()
        .filter_map(|name| mesh.named(name).map(|line| line.message.clone()))
        .collect();

      due.push((pending, line, earlier));
    }

    due
  });

  for (turn, line, earlier) in due.unwrap_or_default() {
    let Some(federation) = federation(receiver) else { return };
    let allowed = federation.rates.take(
      &format!("turns:{}:{chat}", turn.from),
      policy().remote_turns_per_min,
      now_ms(),
    );

    if !allowed {
      continue;
    }

    let Ok(facts) = receiver.roads().room_facts(chat).await else { continue };

    words::given(receiver, chat, turn.seat, turn.chance, (&line, &earlier), facts).await;
  }
}

/// A line another server's person or supervisor said into the talk, as this server kept it.
pub struct Arrived {
  pub server: ServerName,
  pub seat: u32,
  pub number: i64,
  pub more: bool,
  pub supervisor: bool,
  pub message: Inbound,
}

/// Another server's line kept in the room: nothing where no talk stands here.
pub async fn heard(receiver: &Receiver, chat: i64, arrived: Arrived, facts: Room) {
  let order = receiver.group_talks().with(chat, |group| group.order.clone());
  let Some(order) = order else { return };
  let _ordered = order.lock().await;
  let Arrived {
    server,
    seat,
    number,
    more,
    supervisor,
    message,
  } = arrived;
  let kept = receiver.group_talks().with(chat, |group| {
    let alias = group.mesh.alias(&server, seat);

    group.mesh.keep(Kept {
      name: (server.clone(), number),
      seat: alias,
      message: message.clone(),
    });

    if supervisor {
      let at = message.sent_at;

      group.echoes.line(echo_of(alias, number), (alias, &message.text), &message.text, at, at);
    }

    // Its own side judges the words of a server this one is cut from, though they still arrive.
    (alias, group.mesh.links.contains_key(&server))
  });

  // A part's recording follows its words as a line with none, and is no part to answer.
  if let Some((alias, true)) = kept
    && !supervisor
    && !message.text.is_empty()
  {
    words::said(receiver, chat, alias, (message, None), facts, more).await;
  }

  drop(_ordered);
  mark_cuts(receiver, chat).await;
  due(receiver, chat).await;
}
