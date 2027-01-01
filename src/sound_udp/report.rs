//! What a connection that did not carry its talk is told of in the log: codes, counts and kinds of address, never an
//! address.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use tokio::time::Instant;

use crate::federation::client::is_public;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
  Lan,
  Clat,
  Cgnat,
  Public,
  Name,
  V6,
}

impl Kind {
  fn of(address: IpAddr) -> Self {
    let IpAddr::V4(four) = address else { return Self::V6 };
    let within = |base: Ipv4Addr, bits: u32| (four.to_bits() ^ base.to_bits()) >> (32 - bits) == 0;

    if within(Ipv4Addr::new(192, 0, 0, 0), 24) {
      Self::Clat
    } else if within(Ipv4Addr::new(100, 64, 0, 0), 10) {
      Self::Cgnat
    } else if is_public(address) {
      Self::Public
    } else {
      Self::Lan
    }
  }

  fn code(self) -> &'static str {
    match self {
      Self::Lan => "lan",
      Self::Clat => "clat",
      Self::Cgnat => "cgnat",
      Self::Public => "public",
      Self::Name => "name",
      Self::V6 => "v6",
    }
  }
}

#[derive(Default)]
struct Traffic {
  sent: u64,
  unsent: u64,
  received: u64,
}

/// What is noted of one connection while it stands.
pub(super) struct Trace {
  made: Instant,
  stun_answered: bool,
  // The kinds of address the other side's words named, those not taken among them.
  named: BTreeSet<Kind>,
  traffic: BTreeMap<Kind, Traffic>,
}

impl Trace {
  pub(super) fn new(stun_answered: bool) -> Self {
    Self {
      made: Instant::now(),
      stun_answered,
      named: BTreeSet::new(),
      traffic: BTreeMap::new(),
    }
  }

  pub(super) fn told(&mut self, sdp: &str) {
    for line in sdp.lines().filter_map(|line| line.strip_prefix("a=candidate:")) {
      // The fifth field of a candidate is its address.
      let Some(address) = line.split(' ').nth(4) else { continue };

      if address.ends_with(".local") {
        self.named.insert(Kind::Name);
      } else if let Ok(address) = address.parse() {
        self.named.insert(Kind::of(address));
      }
    }
  }

  pub(super) fn sent(&mut self, to: SocketAddr, taken: bool) {
    let traffic = self.traffic.entry(Kind::of(to.ip())).or_default();

    if taken {
      traffic.sent += 1;
    } else {
      traffic.unsent += 1;
    }
  }

  pub(super) fn received(&mut self, from: SocketAddr) {
    self.traffic.entry(Kind::of(from.ip())).or_default().received += 1;
  }

  pub(super) fn heard(&self) -> bool {
    self.traffic.values().any(|traffic| traffic.received > 0)
  }
}

impl fmt::Display for Trace {
  fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
    let named: Vec<&str> = self.named.iter().map(|kind| kind.code()).collect();

    write!(
      out,
      "after_ms={} stun={} named={}",
      self.made.elapsed().as_millis(),
      if self.stun_answered { "answered" } else { "unanswered" },
      if named.is_empty() { "none".to_owned() } else { named.join(",") },
    )?;

    for (
      kind,
      Traffic {
        sent,
        unsent,
        received,
      },
    ) in &self.traffic
    {
      write!(out, " {}(sent={sent} unsent={unsent} received={received})", kind.code())?;
    }

    Ok(())
  }
}
