//! What other services hold of a room that no telling reaches (docs/receiver.md, 「A room given another number」):
//! every service filling `receiver/room-holder` is asked before a room moves, since a row one of them held would be
//! left naming a room that stands no longer.

use std::sync::Arc;
use std::time::Duration;

use bmo_app_attach::Slots;
use futures_util::future::BoxFuture;
use receiver_ports::http::{Caller, Patience, Peer, RealClock};
use serde::{Deserialize, Serialize};

/// The slot a service fills where it holds rows naming a room and takes no telling of a moved one.
const SLOT: &str = "receiver/room-holder";

/// How many rows one service holds of a room.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HeldBy {
  pub unit: String,
  pub rows: i64,
}

/// What other services hold of a room that no telling reaches.
pub trait Elsewhere: Send + Sync {
  /// How many rows each service holds of the room, or why one could not be asked.
  fn held(&self, room: i64) -> BoxFuture<'_, Result<Vec<HeldBy>, String>>;
}

/// What a filler answers of a room.
#[derive(Deserialize)]
struct RoomHoldings {
  rows: i64,
}

/// The services filling the slot, each asked under the receiver's key.
pub struct RoomHolders {
  /// The list of attachments and the key it is read with, or why there is no key to read it with.
  reading: Result<(Arc<Slots>, String), String>,
}

impl RoomHolders {
  pub fn new(reading: Result<(Arc<Slots>, String), String>) -> Self {
    Self { reading }
  }

  async fn asked(&self, room: i64) -> Result<Vec<HeldBy>, String> {
    let unread = |why: String| format!("who holds rooms was not read: {why}");
    let (slots, key) = self.reading.as_ref().map_err(|why| unread(why.clone()))?;
    let fillers = slots.all(SLOT).await.map_err(|why| unread(why.to_string()))?;
    let mut held = vec![];

    for filler in fillers {
      let peer = Peer {
        base: filler.address,
        token: key.clone(),
        old_token: None,
      };
      // Offered once: a filler that is down stops the move, and the move's own clock asks again.
      let caller = Caller::new(&peer).with_patience(Patience {
        every: Duration::ZERO,
        waiter: Arc::new(RealClock),
      });
      let holdings: RoomHoldings = caller
        .get(&["room-holdings", &room.to_string()], &[])
        .await
        .map_err(|why| format!("{} did not say what it holds: {why}", filler.service))?;

      held.push(HeldBy {
        unit: filler.service,
        rows: holdings.rows,
      });
    }

    Ok(held)
  }
}

impl Elsewhere for RoomHolders {
  fn held(&self, room: i64) -> BoxFuture<'_, Result<Vec<HeldBy>, String>> {
    Box::pin(self.asked(room))
  }
}
