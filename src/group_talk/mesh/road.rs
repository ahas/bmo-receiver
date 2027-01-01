//! The sound between this server and another of the talk over UDP (`crate::sound_udp`), its offer and answer told
//! in sealed notes: each server's seats written to lines of their own, the other told which seat a line carries.
//! The server that dialled offers. While nothing of the other's comes, its frames go over the websocket.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use ::federation::ids::ServerName;
use receiver_policy::chat_round::CHAT_ROUND;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior};

use super::{Link, Note, federation, heard_frame, policy};
use crate::group_talk::sound::Piece;
use crate::group_talk::udp::Lines;
use crate::receiver::Receiver;
use crate::sound_udp::{self, Heard, Owner, Reach};

// The lines a connection carries seats on; one more carries only what says this side is there.
const SEATS: usize = 7;
// A packet of Opus silence.
const SILENCE: [u8; 3] = [0xf8, 0xff, 0xfe];

/// What the two servers tell each other of their connection over UDP.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum Step {
  Offer {
    sdp: String,
  },
  Answer {
    sdp: String,
  },
  /// The seat of the sender's that its line `line` carries from now.
  Line {
    line: usize,
    seat: u32,
  },
}

/// What a websocket connection with another server knows of the UDP one.
#[derive(Default)]
pub(super) struct Way {
  /// Whether the other server says it has a UDP road.
  pub offered: bool,
  making: bool,
  tried: Option<Instant>,
  pub road: Option<Road>,
}

pub(super) struct Road {
  link: sound_udp::Link,
  pub lines: Lines,
  // When the other side was told what each line of this one's carries, by the line's place among them.
  told: HashMap<usize, Instant>,
  // The seat of theirs each line of theirs carries.
  theirs: HashMap<usize, u32>,
  connected: bool,
  born: Instant,
  mark: Arc<()>,
}

impl Road {
  /// Whether sound goes this way now.
  pub(super) fn takes(&self) -> bool {
    self.connected && self.link.heard_within(Duration::from_millis(CHAT_ROUND.group_lane.udp_heard_ms))
  }

  /// Whether the line `at` may be written: the word of what it carries goes by the websocket, which packets
  /// overtake, so it is given a while to arrive, the sound going by the websocket behind it until then. `new`
  /// says the word is being sent now.
  pub(super) fn settled(&mut self, at: usize, new: bool) -> bool {
    if new {
      self.told.insert(at, Instant::now());
    }

    self
      .told
      .get(&at)
      .is_some_and(|told| told.elapsed() >= Duration::from_millis(policy().udp_heard_ms))
  }

  pub(super) fn send(&mut self, at: usize, source: Option<u64>, length: u64, opus: Arc<[u8]>) {
    let (number, time) = self.lines.timed(at, source, length);

    self.link.write(number, time, opus);
  }
}

// A connection as this side holds it, to be told apart from the ones before and after.
struct Held {
  chat: i64,
  server: ServerName,
  mark: Arc<()>,
}

fn link<'a>(
  links: &'a mut std::collections::BTreeMap<ServerName, Link>,
  held: &Held,
) -> Option<&'a mut Link> {
  links
    .get_mut(&held.server)
    .filter(|link| link.way.road.as_ref().is_some_and(|road| Arc::ptr_eq(&road.mark, &held.mark)))
}

fn owner(chat: i64, talk: i64, server: &ServerName) -> Owner {
  Owner {
    talk: format!("mesh-{chat}-{talk}"),
    seat: server.to_string(),
    server: true,
  }
}

fn reach(receiver: &Receiver) -> Reach {
  if federation(receiver).is_some_and(|federation| federation.client.private_peers()) {
    Reach::Member
  } else {
    Reach::Outsider
  }
}

/// An offer made to every server this one dialled that has a road and no connection, again after a while where
/// one failed.
pub(super) fn due(receiver: &Receiver, chat: i64, talk: i64) {
  if receiver.sound_udp().is_none() {
    return;
  }

  let again = Duration::from_millis(policy().udp_again_ms);
  let wanted = receiver.group_talks().with(chat, |group| {
    let Some(me) = group.mesh.me().cloned() else { return Vec::new() };

    group
      .mesh
      .links
      .iter_mut()
      .filter(|(server, link)| {
        me < **server
          && link.way.offered
          && !link.way.making
          && link.way.road.is_none()
          && link.way.tried.is_none_or(|at| at.elapsed() >= again)
      })
      .map(|(server, link)| {
        link.way.making = true;
        link.way.tried = Some(Instant::now());

        (server.clone(), link.out.clone())
      })
      .collect()
  });

  for (server, out) in wanted.unwrap_or_default() {
    let receiver = receiver.clone();

    tokio::spawn(async move {
      let Some(udp) = receiver.sound_udp() else { return };
      let made = udp.offer(owner(chat, talk, &server), reach(&receiver), SEATS + 1).await;
      let (offer, road) = match made {
        Ok(made) => (Some(made.offer), Some((made.link, (0..SEATS).collect(), made.heard))),
        Err(why) => {
          eprintln!("bmo-receiver: no sound over UDP is offered to {server}: {why}");
          (None, None)
        }
      };
      let step = offer.map(|sdp| Step::Offer { sdp });

      kept(&receiver, chat, server, &out, road, step);
    });
  }
}

type Made = (sound_udp::Link, Vec<usize>, mpsc::Receiver<Heard>);

// The connection made kept with the websocket one it was made for, and the other side told of it.
fn kept(
  receiver: &Receiver,
  chat: i64,
  server: ServerName,
  out: &Arc<crate::group_talk::sound::Listener>,
  made: Option<Made>,
  step: Option<Step>,
) {
  let heard = receiver.group_talks().with(chat, |group| {
    let link = group.mesh.links.get_mut(&server).filter(|link| Arc::ptr_eq(&link.out, out))?;

    link.way.making = false;

    let (link_udp, lines, heard) = made?;
    let mark = Arc::new(());

    link.way.road = Some(Road {
      link: link_udp,
      lines: Lines::new(lines),
      told: HashMap::new(),
      theirs: HashMap::new(),
      connected: false,
      born: Instant::now(),
      mark: mark.clone(),
    });

    if let Some(step) = step {
      group.mesh.note_to(&server, &Note::Udp { word: step });
    }

    Some((mark, heard))
  });

  if let Some(Some((mark, heard))) = heard {
    tokio::spawn(hear(receiver.clone(), Held { chat, server, mark }, heard));
  }
}

/// What `server` told of the connection.
pub(super) fn noted(receiver: &Receiver, chat: i64, server: &ServerName, step: Step) {
  match step {
    Step::Offer { sdp } => answer(receiver, chat, server.clone(), sdp),
    Step::Answer { sdp } => {
      receiver.group_talks().with(chat, |group| {
        let dialled = group.mesh.me().is_some_and(|me| me < server);

        if dialled && let Some(road) = group.mesh.links.get(server).and_then(|link| link.way.road.as_ref())
        {
          road.link.answered(&sdp);
        }
      });
    }
    Step::Line { line, seat } => {
      receiver.group_talks().with(chat, |group| {
        let road = group.mesh.links.get_mut(server).and_then(|link| link.way.road.as_mut());

        if line < SEATS
          && let Some(road) = road
        {
          road.theirs.insert(line, seat);
        }
      });
    }
  }
}

// One offer of the server that dialled, answered one at a time.
fn answer(receiver: &Receiver, chat: i64, server: ServerName, sdp: String) {
  let wanted = receiver.group_talks().with(chat, |group| {
    let dialled = group.mesh.me().is_some_and(|me| server < *me);
    let link = group.mesh.links.get_mut(&server).filter(|link| dialled && !link.way.making)?;

    link.way.making = true;

    Some((group.state.id, link.out.clone()))
  });
  let Some(Some((talk, out))) = wanted else { return };
  let receiver = receiver.clone();

  tokio::spawn(async move {
    let answered = match receiver.sound_udp() {
      Some(udp) => udp
        .accept(owner(chat, talk, &server), reach(&receiver), &sdp)
        .await
        .map_err(|why| eprintln!("bmo-receiver: the sound offer of {server} is not answered: {why}"))
        .ok(),
      None => None,
    };
    let step = answered.as_ref().map(|made| Step::Answer {
      sdp: made.answer.clone(),
    });
    let made = answered.map(|made| {
      let lines = made.receiving.into_iter().filter(|line| *line < SEATS).collect();

      (made.link, lines, made.heard)
    });

    kept(&receiver, chat, server, &out, made, step);
  });
}

// What the connection tells until it closes, and every beat a word that this side is there.
async fn hear(receiver: Receiver, held: Held, mut heard: mpsc::Receiver<Heard>) {
  let mut beat = tokio::time::interval(Duration::from_millis(policy().udp_beat_ms));

  beat.set_missed_tick_behavior(MissedTickBehavior::Delay);

  loop {
    tokio::select! {
      heard = heard.recv() => {
        let Some(heard) = heard else { break };

        receiver.group_talks().with(held.chat, |group| {
          let road = link(&mut group.mesh.links, &held).and_then(|link| link.way.road.as_mut())?;

          match heard {
            Heard::Connected => road.connected = true,
            Heard::Frame { line, time, opus } => {
              let seat = *road.theirs.get(&line)?;

              heard_frame(group, &held.server, seat, Piece::Opus { time, opus: &opus });
            }
          }

          Some(())
        });
      }
      _ = beat.tick() => {
        receiver.group_talks().with(held.chat, |group| {
          let road = link(&mut group.mesh.links, &held).and_then(|link| link.way.road.as_ref());

          if let Some(road) = road.filter(|road| road.connected) {
            let time = road.born.elapsed().as_millis() as u64 * 48;

            road.link.write(SEATS, time, Arc::from(SILENCE));
          }
        });
      }
    }
  }

  receiver.group_talks().with(held.chat, |group| {
    if let Some(link) = link(&mut group.mesh.links, &held) {
      link.way.road = None;
      link.way.tried = Some(Instant::now());
    }
  });
}
