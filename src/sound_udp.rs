//! A talk's sound over UDP, as a browser's WebRTC carries it (docs/boundary-api.md, 「Configuration」): one socket
//! for the process, on which every connection is answered and told apart. A connection is made of an offer and its
//! answer, carries Opus on the audio lines of the offer, and is its owner's alone: a new offer of the same owner
//! takes the place of the last.

mod report;

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytecodec::{DecodeExt, EncodeExt};
use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
use str0m::media::{Direction, Frequency, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc};
use stun_codec::rfc5389::{Attribute, attributes::XorMappedAddress, methods::BINDING};
use stun_codec::{Message, MessageClass, MessageDecoder, MessageEncoder, TransactionId};
use tokio::net::{UdpSocket, lookup_host};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep_until, timeout};

use crate::config::Sound;
use crate::federation::client::is_public;
use report::Trace;

// The most an offer may hold: its size, its audio lines and its addresses.
const OFFER_BYTES: usize = 32 * 1024;
const LINES: usize = 8;
const ADDRESSES: usize = 8;

// The frames of a connection kept for a reader that is behind; what comes past them is dropped.
const FRAMES: usize = 256;

// How often the public address is asked again while a connection stands, how old an answer is still used, and
// how long an offer waits for one.
const ASK_AGAIN: Duration = Duration::from_secs(25);
const FRESH: Duration = Duration::from_secs(30);
const ASK_WAIT: Duration = Duration::from_millis(500);

/// How long a connection is waited for.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
  /// From its answer until it connects.
  pub connect: Duration,
  /// From the last packet heard of it, once connected.
  pub silence: Duration,
}

impl Default for Limits {
  fn default() -> Self {
    Self {
      connect: Duration::from_secs(5),
      silence: Duration::from_secs(15),
    }
  }
}

/// Whose a connection is: a seat of a talk. A talk so holds no more connections than it has seats.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
  pub talk: String,
  pub seat: String,
  /// The seat is another server's name, which no log line repeats.
  pub server: bool,
}

/// Where the one offering stands to the deployment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
  Member,
  /// A guest or another server: no private address is told to it or taken from it.
  Outsider,
}

/// What a connection tells. Its channel closes as the connection does.
#[derive(Debug)]
pub enum Heard {
  Connected,
  /// Opus off the offer's audio line `line`, counted from 0, at its RTP time of 48 kHz.
  Frame {
    line: usize,
    time: u64,
    opus: Arc<[u8]>,
  },
}

#[derive(Debug, thiserror::Error)]
pub enum Refused {
  #[error("the offer is not an audio offer that can be answered")]
  Offer,
  #[error("there is no address the caller could reach")]
  NoAddress,
  #[error("the sound road is not running")]
  Stopped,
}

/// An offer answered.
pub struct Accepted {
  pub answer: String,
  /// The offer's audio lines the other side takes sound on, by their number.
  pub receiving: Vec<usize>,
  pub link: Link,
  pub heard: mpsc::Receiver<Heard>,
}

/// An offer of this side's own, its answer still to come through `link`.
pub struct Offer {
  pub offer: String,
  pub link: Link,
  pub heard: mpsc::Receiver<Heard>,
}

/// A connection held: it closes as this is dropped.
pub struct Link {
  id: u64,
  commands: mpsc::UnboundedSender<Command>,
  last: Arc<Mutex<Option<Instant>>>,
}

impl Link {
  /// Opus written to the audio line `line` at its RTP time of 48 kHz; dropped where the line takes none.
  pub fn write(&self, line: usize, time: u64, opus: Arc<[u8]>) {
    let _ = self.commands.send(Command::Write {
      id: self.id,
      line,
      time,
      opus,
    });
  }

  /// The answer to the offer this connection was made with; one that cannot be taken closes it.
  pub fn answered(&self, answer: &str) {
    let _ = self.commands.send(Command::Answered(self.id, answer.to_owned()));
  }

  /// Whether a packet of the other side came within `past`.
  pub fn heard_within(&self, past: Duration) -> bool {
    self.last.lock().is_ok_and(|last| last.is_some_and(|at| at.elapsed() <= past))
  }
}

impl Drop for Link {
  fn drop(&mut self) {
    let _ = self.commands.send(Command::Close(self.id));
  }
}

/// The socket's handle.
#[derive(Clone)]
pub struct SoundUdp {
  commands: mpsc::UnboundedSender<Command>,
  stun: Arc<[String]>,
  port: u16,
}

impl SoundUdp {
  /// The socket bound and its loop started. `from` is the address offered in place of the default route's.
  pub async fn bind(settings: &Sound, limits: Limits, from: Option<IpAddr>) -> std::io::Result<Self> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, settings.port)).await?;
    let port = socket.local_addr()?.port();
    let (commands, taken) = mpsc::unbounded_channel();
    let driver = Driver {
      socket,
      port,
      fixed: settings.port != 0,
      limits,
      from,
      public: settings.address.map(IpAddr::V4),
      connections: Vec::new(),
      made: 0,
      asked: Asked::default(),
    };

    tokio::spawn(driver.run(taken));

    Ok(Self {
      commands,
      stun: settings.stun_servers().map(str::to_owned).collect(),
      port,
    })
  }

  /// The STUN servers a caller asks for its own address.
  pub fn stun(&self) -> &[String] {
    &self.stun
  }

  /// The port the socket is bound to.
  pub fn port(&self) -> u16 {
    self.port
  }

  /// An offer answered for `owner`, whose earlier connection closes.
  pub async fn accept(&self, owner: Owner, reach: Reach, offer: &str) -> Result<Accepted, Refused> {
    let mapped = self.mapped().await;
    let (reply, answered) = oneshot::channel();
    let (heard_by, heard) = mpsc::channel(FRAMES);
    let sent = offer.to_owned();

    self.ask(Command::Accept(Box::new(Offered {
      owner,
      reach,
      offer: sent,
      mapped,
      heard_by,
      reply,
    })))?;

    let receiving = receiving(offer);
    let (id, answer, last) = answered.await.map_err(|_| Refused::Stopped)??;
    let link = Link {
      id,
      commands: self.commands.clone(),
      last,
    };

    Ok(Accepted {
      answer,
      receiving,
      link,
      heard,
    })
  }

  /// An offer of `lines` audio lines, each both ways, made for `owner`, whose earlier connection closes.
  pub async fn offer(&self, owner: Owner, reach: Reach, lines: usize) -> Result<Offer, Refused> {
    let mapped = self.mapped().await;
    let (reply, made) = oneshot::channel();
    let (heard_by, heard) = mpsc::channel(FRAMES);

    self.ask(Command::Offer(Box::new(Offering {
      owner,
      reach,
      lines: lines.min(LINES),
      mapped,
      heard_by,
      reply,
    })))?;

    let (id, offer, last) = made.await.map_err(|_| Refused::Stopped)??;
    let link = Link {
      id,
      commands: self.commands.clone(),
      last,
    };

    Ok(Offer { offer, link, heard })
  }

  fn ask(&self, command: Command) -> Result<(), Refused> {
    self.commands.send(command).map_err(|_| Refused::Stopped)
  }

  // The address the internet sees the socket at, where a STUN server says it in time.
  async fn mapped(&self) -> Option<SocketAddr> {
    if self.stun.is_empty() {
      return None;
    }

    let asked = timeout(ASK_WAIT, async {
      let (reply, known) = oneshot::channel();
      self.ask(Command::Known(reply)).ok()?;

      if let Some(mapped) = known.await.ok()? {
        return Some(mapped);
      }

      let mut servers = Vec::new();

      for name in self.stun.iter() {
        match lookup_host(name.as_str()).await {
          Ok(found) => servers.extend(found.filter(SocketAddr::is_ipv4).take(1)),
          Err(why) => eprintln!("bmo-receiver: the STUN server {name} was not found: {why}"),
        }
      }

      let (reply, answered) = oneshot::channel();
      self.ask(Command::Ask(servers, reply)).ok()?;

      answered.await.ok()
    });

    asked.await.ok().flatten()
  }
}

type Answered = Result<(u64, String, Arc<Mutex<Option<Instant>>>), Refused>;

struct Offered {
  owner: Owner,
  reach: Reach,
  offer: String,
  mapped: Option<SocketAddr>,
  heard_by: mpsc::Sender<Heard>,
  reply: oneshot::Sender<Answered>,
}

struct Offering {
  owner: Owner,
  reach: Reach,
  lines: usize,
  mapped: Option<SocketAddr>,
  heard_by: mpsc::Sender<Heard>,
  reply: oneshot::Sender<Answered>,
}

enum Command {
  Accept(Box<Offered>),
  Offer(Box<Offering>),
  Answered(u64, String),
  Write {
    id: u64,
    line: usize,
    time: u64,
    opus: Arc<[u8]>,
  },
  Close(u64),
  Known(oneshot::Sender<Option<SocketAddr>>),
  Ask(Vec<SocketAddr>, oneshot::Sender<SocketAddr>),
}

// What has been asked of the STUN servers, and what they answered.
#[derive(Default)]
struct Asked {
  servers: Vec<SocketAddr>,
  open: HashSet<TransactionId>,
  at: Option<Instant>,
  mapped: Option<(SocketAddr, Instant)>,
  waiting: Vec<oneshot::Sender<SocketAddr>>,
}

struct Connection {
  id: u64,
  owner: Owner,
  reach: Reach,
  rtc: Rtc,
  // The base address its packets are received at.
  local: SocketAddr,
  lines: Vec<Mid>,
  // The offer of this side's still waiting for its answer.
  pending: Option<SdpPendingOffer>,
  heard_by: mpsc::Sender<Heard>,
  last: Arc<Mutex<Option<Instant>>>,
  trace: Trace,
  // Why it ended where it did not end by being let go.
  failed: Option<&'static str>,
  // When it is let go unless it connects or is heard again before.
  until: Instant,
  connected: bool,
  wake: Instant,
}

// What a new connection is made of.
struct Held {
  owner: Owner,
  reach: Reach,
  rtc: Rtc,
  local: SocketAddr,
  lines: Vec<Mid>,
  pending: Option<SdpPendingOffer>,
  heard_by: mpsc::Sender<Heard>,
  trace: Trace,
}

struct Driver {
  socket: UdpSocket,
  port: u16,
  // Whether the port is the configured one, which a router may forward.
  fixed: bool,
  limits: Limits,
  from: Option<IpAddr>,
  public: Option<IpAddr>,
  connections: Vec<Connection>,
  made: u64,
  asked: Asked,
}

impl Driver {
  async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
    let mut buffer = vec![0; 2048];

    loop {
      let refresh =
        (!self.connections.is_empty()).then(|| self.asked.at.map(|at| at + ASK_AGAIN)).flatten();
      let next = self
        .connections
        .iter()
        .map(|connection| connection.wake.min(connection.until))
        .chain(refresh)
        .min();

      tokio::select! {
        command = commands.recv() => match command {
          Some(command) => self.take(command).await,
          None => return,
        },
        received = self.socket.recv_from(&mut buffer) => match received {
          Ok((length, source)) => self.receive(&buffer[..length], source).await,
          Err(why) => eprintln!("bmo-receiver: a sound packet was not received: {why}"),
        },
        () = sleep_until(next.unwrap_or_else(Instant::now)), if next.is_some() => self.tick().await,
      }
    }
  }

  async fn take(&mut self, command: Command) {
    match command {
      Command::Accept(offered) => self.accept(*offered).await,
      Command::Offer(offering) => self.offer(*offering).await,
      Command::Answered(id, answer) => self.answered(id, &answer).await,
      Command::Write {
        id,
        line,
        time,
        opus,
      } => self.write(id, line, time, opus).await,
      Command::Close(id) => self.close(|connection| connection.id == id).await,
      Command::Known(reply) => {
        let fresh = self.asked.mapped.filter(|(_, at)| at.elapsed() < FRESH);
        let _ = reply.send(fresh.map(|(mapped, _)| mapped));
      }
      Command::Ask(servers, reply) => {
        self.asked.waiting.retain(|waiting| !waiting.is_closed());
        self.asked.waiting.push(reply);
        self.asked.servers = servers;
        self.ask_stun().await;
      }
    }
  }

  async fn ask_stun(&mut self) {
    self.asked.at = Some(Instant::now());
    self.asked.open.clear();

    for server in &self.asked.servers {
      let id = TransactionId::new(rand::random());
      let request = Message::<Attribute>::new(MessageClass::Request, BINDING, id);

      match MessageEncoder::new().encode_into_bytes(request) {
        Ok(bytes) => {
          self.asked.open.insert(id);
          send(&self.socket, &bytes, *server).await;
        }
        Err(why) => eprintln!("bmo-receiver: a STUN request was not written: {why}"),
      }
    }
  }

  // Whether the packet is a STUN server's answer to what was asked of it.
  fn told_the_address(&mut self, packet: &[u8], source: SocketAddr) -> bool {
    if !self.asked.servers.contains(&source) {
      return false;
    }

    let Ok(Ok(message)) = MessageDecoder::<Attribute>::new().decode_from_bytes(packet) else {
      return false;
    };

    if !self.asked.open.contains(&message.transaction_id()) {
      return false;
    }

    if let Some(mapped) = message.get_attribute::<XorMappedAddress>().map(XorMappedAddress::address) {
      self.asked.mapped = Some((mapped, Instant::now()));

      for waiting in self.asked.waiting.drain(..) {
        let _ = waiting.send(mapped);
      }
    }

    true
  }

  async fn accept(&mut self, offered: Offered) {
    let Offered {
      owner,
      reach,
      offer,
      mapped,
      heard_by,
      reply,
    } = offered;

    self.close(|connection| connection.owner == owner).await;

    let answered = match self.answer(reach, &offer, mapped) {
      Ok((rtc, local, answer)) => {
        let mut trace = Trace::new(mapped.is_some());
        trace.told(&offer);
        let made = self.hold(Held {
          owner,
          reach,
          rtc,
          local,
          lines: Vec::new(),
          pending: None,
          heard_by,
          trace,
        });
        self.drain(self.connections.len() - 1).await;

        Ok((made.0, answer, made.1))
      }
      Err(refused) => Err(refused),
    };

    let _ = reply.send(answered);
  }

  async fn offer(&mut self, offering: Offering) {
    let Offering {
      owner,
      reach,
      lines,
      mapped,
      heard_by,
      reply,
    } = offering;

    self.close(|connection| connection.owner == owner).await;

    let offered = self.offered_by_us(reach, lines, mapped);
    let offered = match offered {
      Ok((rtc, local, lines, pending, offer)) => {
        let made = self.hold(Held {
          owner,
          reach,
          rtc,
          local,
          lines,
          pending: Some(pending),
          heard_by,
          trace: Trace::new(mapped.is_some()),
        });
        self.drain(self.connections.len() - 1).await;

        Ok((made.0, offer, made.1))
      }
      Err(refused) => Err(refused),
    };

    let _ = reply.send(offered);
  }

  // The connection kept from now, to connect within the limit: its number and where its packets are noted.
  fn hold(&mut self, held: Held) -> (u64, Arc<Mutex<Option<Instant>>>) {
    let Held {
      owner,
      reach,
      rtc,
      local,
      lines,
      pending,
      heard_by,
      trace,
    } = held;
    let last = Arc::new(Mutex::new(None));
    let now = Instant::now();

    self.made += 1;
    self.connections.push(Connection {
      id: self.made,
      owner,
      reach,
      rtc,
      local,
      lines,
      pending,
      heard_by,
      last: last.clone(),
      trace,
      failed: None,
      until: now + self.limits.connect,
      connected: false,
      wake: now,
    });

    (self.made, last)
  }

  // A connection to be made, offering every address it may be reached at.
  fn rtc(&self, mapped: Option<SocketAddr>) -> Result<(Rtc, SocketAddr), Refused> {
    let ip = match self.from {
      Some(ip) => ip,
      None => default_route().ok_or(Refused::NoAddress)?,
    };
    let local = SocketAddr::new(ip, self.port);
    let mut rtc = Rtc::builder()
      .set_crypto_provider(Arc::new(str0m::crypto::from_feature_flags()))
      .clear_codecs()
      .enable_opus(true, false)
      // A frame is handed on as it comes: the listener's own buffer puts them in order.
      .set_reordering_size_audio(0)
      .build(Instant::now().into_std());

    let public = self.public.map(|address| SocketAddr::new(address, self.port));
    let host = Candidate::host(local, "udp").map_err(|_| Refused::NoAddress)?;
    rtc.add_local_candidate(host);

    // A router forwards the configured port, not the one STUN saw this socket at.
    let forwarded = mapped.filter(|_| self.fixed).map(|seen| SocketAddr::new(seen.ip(), self.port));

    for seen in mapped.into_iter().chain(public).chain(forwarded) {
      // One of the other family is no road of this socket.
      if let Ok(candidate) = Candidate::server_reflexive(seen, local, "udp") {
        rtc.add_local_candidate(candidate);
      }
    }

    Ok((rtc, local))
  }

  fn answer(
    &self,
    reach: Reach,
    offer: &str,
    mapped: Option<SocketAddr>,
  ) -> Result<(Rtc, SocketAddr, String), Refused> {
    let (offer, remote) = stripped(offer, reach)?;
    let offer = SdpOffer::from_sdp_string(&offer).map_err(|_| Refused::Offer)?;
    let (mut rtc, local) = self.rtc(mapped)?;
    let answer = rtc.sdp_api().accept_offer(offer).map_err(|_| Refused::Offer)?;

    for candidate in remote {
      rtc.add_remote_candidate(candidate);
    }

    let answer = told(&answer.to_sdp_string(), reach)?;

    Ok((rtc, local, answer))
  }

  fn offered_by_us(
    &self,
    reach: Reach,
    lines: usize,
    mapped: Option<SocketAddr>,
  ) -> Result<(Rtc, SocketAddr, Vec<Mid>, SdpPendingOffer, String), Refused> {
    let (mut rtc, local) = self.rtc(mapped)?;
    let mut change = rtc.sdp_api();
    let lines: Vec<Mid> = (0..lines)
      .map(|_| change.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None))
      .collect();
    let (offer, pending) = change.apply().ok_or(Refused::Offer)?;
    let offer = told(&offer.to_sdp_string(), reach)?;

    Ok((rtc, local, lines, pending, offer))
  }

  async fn answered(&mut self, id: u64, answer: &str) {
    let Some(index) = self.connections.iter().position(|connection| connection.id == id) else {
      return;
    };
    let connection = &mut self.connections[index];
    connection.trace.told(answer);
    let taken = connection.pending.take().and_then(|pending| {
      let (answer, remote) = stripped(answer, connection.reach).ok()?;
      let answer = SdpAnswer::from_sdp_string(&answer).ok()?;

      connection.rtc.sdp_api().accept_answer(pending, answer).ok()?;

      Some(remote)
    });

    match taken {
      Some(remote) => {
        for candidate in remote {
          connection.rtc.add_remote_candidate(candidate);
        }

        connection.wake = Instant::now();
      }
      None => {
        eprintln!("bmo-receiver: a sound connection is closed: its answer cannot be taken");
        connection.fail();
      }
    }

    self.drain(index).await;
  }

  async fn write(&mut self, id: u64, line: usize, time: u64, opus: Arc<[u8]>) {
    let Some(index) = self.connections.iter().position(|connection| connection.id == id) else {
      return;
    };
    let connection = &mut self.connections[index];

    if !connection.connected {
      return;
    }

    let Some(writer) = connection.lines.get(line).and_then(|mid| connection.rtc.writer(*mid)) else {
      return;
    };
    let Some(pt) = writer.payload_params().next().map(|params| params.pt()) else {
      return;
    };
    let time = MediaTime::new(time, Frequency::FORTY_EIGHT_KHZ);

    // A line the other side only sends on takes nothing.
    if writer.write(pt, Instant::now().into_std(), time, opus).is_ok() {
      self.drain(index).await;
    }
  }

  async fn receive(&mut self, packet: &[u8], source: SocketAddr) {
    if self.told_the_address(packet, source) {
      return;
    }

    let now = Instant::now();
    let found = self.connections.iter().enumerate().find_map(|(index, connection)| {
      if connection.reach == Reach::Outsider && !is_public(source.ip()) {
        return None;
      }

      let receive = Receive {
        proto: Protocol::Udp,
        source,
        destination: connection.local,
        contents: packet.try_into().ok()?,
      };
      let input = Input::Receive(now.into_std(), receive);

      connection.rtc.accepts(&input).then_some((index, input))
    });
    let Some((index, input)) = found else {
      return;
    };
    let connection = &mut self.connections[index];
    connection.trace.received(source);

    if let Err(why) = connection.rtc.handle_input(input) {
      eprintln!("bmo-receiver: a sound connection is closed: {why}");
      connection.fail();
    } else {
      if let Ok(mut last) = connection.last.lock() {
        *last = Some(now);
      }

      if connection.connected {
        connection.until = now + self.limits.silence;
      }
    }

    self.drain(index).await;
  }

  async fn tick(&mut self) {
    let now = Instant::now();

    for connection in &mut self.connections {
      if connection.connected && connection.until <= now {
        connection.failed = Some("went-silent");
      }
    }

    self.close(|connection| connection.until <= now).await;

    // Backwards, since a connection that ended is taken out as it is drained.
    for index in (0..self.connections.len()).rev() {
      let connection = &mut self.connections[index];

      if connection.wake <= now {
        if let Err(why) = connection.rtc.handle_input(Input::Timeout(now.into_std())) {
          eprintln!("bmo-receiver: a sound connection is closed: {why}");
          connection.fail();
        }

        self.drain(index).await;
      }
    }

    if !self.connections.is_empty() && self.asked.at.is_some_and(|at| at + ASK_AGAIN <= now) {
      self.ask_stun().await;
    }
  }

  // The connections `gone` picks, each told it is closed.
  async fn close(&mut self, gone: impl Fn(&Connection) -> bool) {
    for index in (0..self.connections.len()).rev() {
      if !gone(&self.connections[index]) {
        continue;
      }

      let connection = &mut self.connections[index];

      if let Err(why) = connection.rtc.close() {
        eprintln!("bmo-receiver: a sound connection did not say it closes: {why}");
        connection.rtc.disconnect();
      }

      self.drain(index).await;

      if self.connections.get(index).is_some_and(&gone) {
        remove(&mut self.connections, index);
      }
    }
  }

  // Everything a connection has to send and tell, up to its next wake; one that ended is taken out.
  async fn drain(&mut self, index: usize) {
    let Self {
      socket,
      connections,
      limits,
      ..
    } = self;
    let connection = &mut connections[index];

    while connection.rtc.is_alive() {
      match connection.rtc.poll_output() {
        Ok(Output::Timeout(wake)) => {
          connection.wake = wake.into();

          return;
        }
        Ok(Output::Transmit(transmit)) => {
          let taken = send(socket, &transmit.contents, transmit.destination).await;
          connection.trace.sent(transmit.destination, taken);
        }
        Ok(Output::Event(event)) => match event {
          // A line this side offered is kept already.
          Event::MediaAdded(media) if !connection.lines.contains(&media.mid) => {
            connection.lines.push(media.mid);
          }
          Event::Connected => {
            connection.connected = true;
            connection.until = Instant::now() + limits.silence;
            let _ = connection.heard_by.try_send(Heard::Connected);
          }
          Event::MediaData(media) => {
            if let Some(line) = connection.lines.iter().position(|mid| *mid == media.mid) {
              let time = media.time.numer();
              let _ = connection.heard_by.try_send(Heard::Frame {
                line,
                time,
                opus: media.data,
              });
            }
          }
          Event::Closed => connection.rtc.disconnect(),
          _ => {}
        },
        Err(why) => {
          eprintln!("bmo-receiver: a sound connection is closed: {why}");
          connection.fail();
        }
      }
    }

    remove(connections, index);
  }
}

impl Connection {
  fn fail(&mut self) {
    self.failed = Some("error");
    self.rtc.disconnect();
  }
}

// The connection taken out, with a line for one that failed or never connected.
fn remove(connections: &mut Vec<Connection>, index: usize) {
  let Connection {
    owner,
    trace,
    failed,
    connected,
    ..
  } = connections.remove(index);
  let unmet = || if trace.heard() { "heard-not-connected" } else { "nothing-heard" };

  if let Some(stage) = failed.or_else(|| (!connected).then(unmet)) {
    let seat = if owner.server { "server" } else { &owner.seat };

    eprintln!(
      "bmo-receiver: sound not carried over UDP: talk={} seat={seat} stage={stage} {trace}",
      owner.talk
    );
  }
}

// Whether the socket took the packet. A road that does not is one ICE finds dead by itself, and a guest names what
// roads it likes.
async fn send(socket: &UdpSocket, packet: &[u8], to: SocketAddr) -> bool {
  socket.send_to(packet, to).await.is_ok()
}

// The address this machine leaves by. Connecting a UDP socket sends nothing.
fn default_route() -> Option<IpAddr> {
  let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
  socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;

  socket.local_addr().ok().map(|local| local.ip())
}

// The numbers of the offer's lines whose side takes sound: a line that says no direction takes and gives.
fn receiving(offer: &str) -> Vec<usize> {
  let mut lines: Vec<bool> = Vec::new();

  for line in offer.lines() {
    if let Some(media) = line.strip_prefix("m=") {
      lines.push(media.split(' ').nth(1) != Some("0"));
    } else if matches!(line, "a=sendonly" | "a=inactive")
      && let Some(takes) = lines.last_mut()
    {
      *takes = false;
    }
  }

  lines.iter().enumerate().filter_map(|(number, takes)| takes.then_some(number)).collect()
}

// The other side's words without their addresses, and those of them that are taken.
fn stripped(offer: &str, reach: Reach) -> Result<(String, Vec<Candidate>), Refused> {
  let lines = offer.lines().filter(|line| line.starts_with("m="));

  if offer.len() > OFFER_BYTES
    || lines.clone().count() > LINES
    || lines.clone().any(|line| !line.starts_with("m=audio "))
  {
    return Err(Refused::Offer);
  }

  let mut rest = String::with_capacity(offer.len());
  let mut taken: Vec<Candidate> = Vec::new();

  for line in offer.lines() {
    let Some(candidate) = line.strip_prefix("a=").filter(|line| line.starts_with("candidate:")) else {
      rest.push_str(line);
      rest.push_str("\r\n");
      continue;
    };
    // A browser hides its local addresses behind `.local` names, which are no address here.
    let Ok(candidate) = Candidate::from_sdp_string(candidate) else {
      continue;
    };
    let address = candidate.addr();

    if candidate.proto() == Protocol::Udp
      && address.is_ipv4()
      && (reach == Reach::Member || is_public(address.ip()))
      && taken.len() < ADDRESSES
      && !taken.iter().any(|known| known.addr() == address)
    {
      taken.push(candidate);
    }
  }

  Ok((rest, taken))
}

// An offer or answer of this side as the other is given it: an outsider's names public addresses alone.
fn told(answer: &str, reach: Reach) -> Result<String, Refused> {
  if reach == Reach::Member {
    return Ok(answer.to_owned());
  }

  let mut rest = String::with_capacity(answer.len());
  let mut reachable = false;

  for line in answer.lines() {
    if let Some(candidate) = line.strip_prefix("a=").filter(|line| line.starts_with("candidate:")) {
      if !Candidate::from_sdp_string(candidate).is_ok_and(|candidate| is_public(candidate.addr().ip())) {
        continue;
      }

      reachable = true;
    }

    rest.push_str(line);
    rest.push_str("\r\n");
  }

  if reachable { Ok(rest) } else { Err(Refused::NoAddress) }
}
