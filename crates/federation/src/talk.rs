//! The encryption of a talk between the servers in it. Each server draws a key of its own for what it sends,
//! seals it to each other server then in the talk and draws it again when one comes or goes. What it sends is
//! bound to the talk, the sending server, the seat and a number that only rises.

use std::collections::BTreeSet;

use chacha20poly1305::ChaCha20Poly1305;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use serde::{Deserialize, Serialize};

use crate::crypto::{RoomKey, Sealed, Use, seal, unseal};
use crate::ids::{RoomId, ServerName};
use crate::keys::{PublicKey, Purpose, SealingKey, ServerSecret, Signature};
use crate::{Error, canonical};

// The generation, the seat and the number before a frame's ciphertext.
const HEAD: usize = 16;

/// A sending key as it reaches one server, signed by the server that drew it for the one connection it goes
/// over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
  pub generation: u32,
  pub servers: BTreeSet<ServerName>,
  pub sealed: Sealed,
  pub sig: Signature,
}

/// Where a key goes: the talk of a room, from one server to another over one connection.
#[derive(Clone, Copy, Debug)]
pub struct Way<'a> {
  pub room: RoomId,
  pub from: &'a ServerName,
  pub to: &'a ServerName,
  pub link: &'a str,
}

#[derive(Serialize)]
struct Signed<'a> {
  room: RoomId,
  from: &'a ServerName,
  to: &'a ServerName,
  link: &'a str,
  generation: u32,
  servers: &'a BTreeSet<ServerName>,
  sealed: &'a Sealed,
}

fn signed<'a>(
  way: Way<'a>,
  generation: u32,
  servers: &'a BTreeSet<ServerName>,
  sealed: &'a Sealed,
) -> Signed<'a> {
  Signed {
    room: way.room,
    from: way.from,
    to: way.to,
    link: way.link,
    generation,
    servers,
    sealed,
  }
}

impl Grant {
  /// `key` as the `generation`th of the server `way` starts at, among `servers`.
  pub fn new(
    way: Way<'_>,
    generation: u32,
    servers: BTreeSet<ServerName>,
    key: &RoomKey,
    recipient: &SealingKey,
    ephemeral: [u8; 32],
    secret: &ServerSecret,
  ) -> Result<Self, Error> {
    if !servers.contains(way.to) {
      return Err(Error::Malformed("server name"));
    }
    let used = Use::Talk {
      room: way.room,
      from: way.from,
      server: way.to,
      servers: &servers,
    };
    let sealed = seal(recipient, &used, key, ephemeral)?;
    let sig = secret.sign(Purpose::TalkKey, &signed(way, generation, &servers, &sealed))?;

    Ok(Self {
      generation,
      servers,
      sealed,
      sig,
    })
  }

  /// The key, where it was signed by `from` for this connection and sealed to the holder of `secret`.
  pub fn open(&self, way: Way<'_>, from: &PublicKey, secret: &ServerSecret) -> Result<RoomKey, Error> {
    from.verify(Purpose::TalkKey, &signed(way, self.generation, &self.servers, &self.sealed), &self.sig)?;
    let used = Use::Talk {
      room: way.room,
      from: way.from,
      server: way.to,
      servers: &self.servers,
    };

    unseal(secret, &used, &self.sealed)
  }
}

#[derive(Serialize)]
struct Bound<'a> {
  room: RoomId,
  from: &'a ServerName,
  generation: u32,
  seat: u32,
  number: u64,
}

// A key is one server's for one set of servers and no number is sent twice under it, so the number is the nonce.
fn nonce(number: u64) -> [u8; 12] {
  let mut nonce = [0; 12];
  nonce[4..].copy_from_slice(&number.to_be_bytes());
  nonce
}

/// `plain` of `seat` as the `number`th thing sent under `key`. The caller never gives one number twice.
pub fn seal_frame(
  room: RoomId,
  from: &ServerName,
  key: &RoomKey,
  generation: u32,
  seat: u32,
  number: u64,
  plain: &[u8],
) -> Result<Vec<u8>, Error> {
  let payload = Payload {
    msg: plain,
    aad: &canonical::to_vec(&Bound {
      room,
      from,
      generation,
      seat,
      number,
    })?,
  };
  let sealed = ChaCha20Poly1305::new(&key.0.into())
    .encrypt(&nonce(number).into(), payload)
    .map_err(|_| Error::Cipher)?;
  let head = [&generation.to_be_bytes()[..], &seat.to_be_bytes(), &number.to_be_bytes()].concat();

  Ok([head, sealed].concat())
}

/// What opens one server's frames under one key of its own, each once and in the order it sent them.
#[derive(Debug)]
pub struct Opener {
  room: RoomId,
  from: ServerName,
  generation: u32,
  key: RoomKey,
  last: Option<u64>,
}

impl Opener {
  pub fn new(room: RoomId, from: ServerName, generation: u32, key: RoomKey) -> Self {
    Self {
      room,
      from,
      generation,
      key,
      last: None,
    }
  }

  /// The seat a frame speaks for and what it holds. A number at or before one already opened is refused.
  pub fn open(&mut self, frame: &[u8]) -> Result<(u32, Vec<u8>), Error> {
    let (head, sealed) = frame.split_first_chunk::<HEAD>().ok_or(Error::Cipher)?;
    let [a, b, c, d, e, f, g, h, rest @ ..] = head;
    let generation = u32::from_be_bytes([*a, *b, *c, *d]);
    let seat = u32::from_be_bytes([*e, *f, *g, *h]);
    let number = u64::from_be_bytes(*rest);
    if generation != self.generation || self.last.is_some_and(|last| number <= last) {
      return Err(Error::Cipher);
    }
    let payload = Payload {
      msg: sealed,
      aad: &canonical::to_vec(&Bound {
        room: self.room,
        from: &self.from,
        generation,
        seat,
        number,
      })?,
    };
    let plain = ChaCha20Poly1305::new(&self.key.0.into())
      .decrypt(&nonce(number).into(), payload)
      .map_err(|_| Error::Cipher)?;
    self.last = Some(number);

    Ok((seat, plain))
  }
}
