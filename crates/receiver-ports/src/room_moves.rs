//! The port to the units told of a room given another number (`docs/boundary-api.md`, 「A room given another
//! number」): each makes its rows of the old room the new one's in one write, and a telling made again changes
//! nothing.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};

use crate::http::{Answer, Caller, Patience, Peer, PortFailure, RealClock};

/// A message of the old room and the number it carries in the new one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedMessage {
  pub from: i64,
  pub to: i64,
}

/// A room given another number, as a unit is told it: the messages whose number changed with it, every other
/// message being the same in both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MovedRoom {
  pub from_room_id: i64,
  pub to_room_id: i64,
  pub messages: Vec<MovedMessage>,
}

/// What a unit moved, by its own table.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedRows {
  pub moved: BTreeMap<String, i64>,
}

/// Every unit told of a moved room.
pub trait Followers: Send + Sync {
  /// The units, by the name the configuration has each under.
  fn units(&self) -> Vec<String>;

  /// One unit told. A unit not up, at work in the room or not serving the route yet is told again by the caller.
  fn tell<'a>(&'a self, unit: &'a str, room: &'a MovedRoom) -> BoxFuture<'a, Answer<MovedRows>>;
}

/// The units reached over HTTP at `POST /room-moves`.
pub struct HttpFollowers {
  units: Vec<(String, Caller)>,
}

impl HttpFollowers {
  pub fn new(units: impl IntoIterator<Item = (String, Peer)>) -> Self {
    // Offered once a telling: what a unit that is down is owed, the caller's own clock brings again.
    let once = Patience {
      every: Duration::ZERO,
      waiter: Arc::new(RealClock),
    };

    Self {
      units: units
        .into_iter()
        .map(|(name, peer)| (name, Caller::new(&peer).with_patience(once.clone())))
        .collect(),
    }
  }
}

impl Followers for HttpFollowers {
  fn units(&self) -> Vec<String> {
    self.units.iter().map(|(name, _)| name.clone()).collect()
  }

  fn tell<'a>(&'a self, unit: &'a str, room: &'a MovedRoom) -> BoxFuture<'a, Answer<MovedRows>> {
    Box::pin(async move {
      let caller = self.units.iter().find(|(name, _)| name == unit).map(|(_, caller)| caller);
      let Some(caller) = caller else {
        return Err(PortFailure::NotAnAddress {
          base: unit.to_owned(),
        });
      };

      caller.post(&["room-moves"], room).await
    })
  }
}
