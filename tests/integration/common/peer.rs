//! A browser's end of a talk's sound over UDP: a str0m of the test's own on the loopback address, which offers a
//! line both ways and lines it only takes.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use opus_pure::{Application, OpusDecoder, OpusEncoder};
use str0m::change::{SdpAnswer, SdpPendingOffer};
use str0m::media::{Direction, Frequency, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, Input, Output, Rtc};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};

pub const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

// How often a peer that keeps talking sends, and the samples at 24 kHz each packet holds.
const EVERY: Duration = Duration::from_millis(20);
const SAMPLES: usize = 480;

/// Twenty milliseconds of a square wave `loud`, silence at 0, as one packet.
pub fn packet(loud: i16) -> Vec<u8> {
  let mut encoder = OpusEncoder::new(24_000, 1, Application::RestrictedLowDelay).unwrap();
  let samples: Vec<i16> = (0..SAMPLES).map(|at| if at % 48 < 24 { loud } else { -loud }).collect();
  let mut packet = vec![0; 1500];
  let length = encoder.encode_s16(&samples, SAMPLES, &mut packet).unwrap();

  packet.truncate(length);
  packet
}

/// Whether the packet holds more than silence.
pub fn sounds(packet: &[u8]) -> bool {
  let mut decoder = OpusDecoder::new(24_000, 1).unwrap();
  let mut samples = vec![0_i16; 5760];
  let length = decoder.decode_s16(packet, 5760, &mut samples).unwrap();

  samples[..length].iter().any(|one| one.unsigned_abs() > 1000)
}

pub async fn socket() -> (UdpSocket, SocketAddr) {
  let socket = UdpSocket::bind((LOOPBACK, 0)).await.unwrap();
  let address = socket.local_addr().unwrap();

  (socket, address)
}

pub struct Offering {
  socket: UdpSocket,
  rtc: Rtc,
  pending: SdpPendingOffer,
  lines: Vec<Mid>,
  pub offer: String,
}

/// A connected end: what it is given to say goes out on its first line, and what it hears comes back with the
/// number of the line it came on. Its channel closes as the other side closes the connection.
pub struct Peer {
  pub say: mpsc::Sender<Vec<u8>>,
  pub heard: mpsc::Receiver<(usize, Vec<u8>)>,
  /// The RTP time of each packet heard, in the order heard.
  pub times: mpsc::UnboundedReceiver<u32>,
}

impl Offering {
  /// An end of `lines` audio lines, the first both ways.
  pub async fn new(lines: usize) -> Self {
    let (socket, address) = socket().await;

    Self::at(socket, address, lines)
  }

  /// One on `socket`, which offers itself at `address`.
  pub fn at(socket: UdpSocket, address: SocketAddr, lines: usize) -> Self {
    let mut rtc = Rtc::builder()
      .set_crypto_provider(Arc::new(str0m::crypto::from_feature_flags()))
      .set_reordering_size_audio(0)
      .build(Instant::now().into_std());
    rtc.add_local_candidate(Candidate::host(address, "udp").unwrap());

    let mut change = rtc.sdp_api();
    let lines: Vec<Mid> = (0..lines)
      .map(|line| if line == 0 { Direction::SendRecv } else { Direction::RecvOnly })
      .map(|direction| change.add_media(MediaKind::Audio, direction, None, None, None))
      .collect();
    let (offer, pending) = change.apply().unwrap();

    Self {
      socket,
      rtc,
      pending,
      lines,
      offer: offer.to_sdp_string(),
    }
  }

  /// The end run under the answer. With `filler` it says it every 20 ms, as a browser's microphone does, until
  /// it is given something else to say; with none it says each thing once.
  pub fn answered(mut self, answer: &str, filler: Option<Vec<u8>>) -> Peer {
    let answer = SdpAnswer::from_sdp_string(answer).unwrap();
    self.rtc.sdp_api().accept_answer(self.pending, answer).unwrap();

    let (say, said) = mpsc::channel(8);
    let (hear, heard) = mpsc::channel(1024);
    let (time, times) = mpsc::unbounded_channel();

    tokio::spawn(run(self.socket, self.rtc, self.lines, filler, said, (hear, time)));

    Peer { say, heard, times }
  }
}

async fn run(
  socket: UdpSocket,
  mut rtc: Rtc,
  lines: Vec<Mid>,
  filler: Option<Vec<u8>>,
  mut said: mpsc::Receiver<Vec<u8>>,
  (hear, heard_at): (mpsc::Sender<(usize, Vec<u8>)>, mpsc::UnboundedSender<u32>),
) {
  let address = socket.local_addr().unwrap();
  let keeps = filler.is_some();
  let mut saying = filler.unwrap_or_default();
  let mut tick = tokio::time::interval(EVERY);
  let mut time = 0;
  let mut buffer = vec![0; 2048];
  let mut connected = false;

  loop {
    let mut outgoing = None;
    let wake = match rtc.poll_output().unwrap() {
      Output::Timeout(wake) => wake,
      Output::Transmit(transmit) => {
        socket.send_to(&transmit.contents, transmit.destination).await.unwrap();
        continue;
      }
      Output::Event(Event::Connected) => {
        connected = true;
        continue;
      }
      Output::Event(Event::MediaData(media)) => {
        let line = lines.iter().position(|mid| *mid == media.mid).unwrap();
        let _ = hear.try_send((line, media.data.to_vec()));
        let _ = heard_at.send(media.time.numer() as u32);
        continue;
      }
      Output::Event(Event::Closed) => return,
      Output::Event(_) => continue,
    };

    tokio::select! {
      // A thing said once waits for the connection, as a browser's track does.
      what = said.recv(), if connected => match what {
        Some(what) if keeps => saying = what,
        Some(what) => outgoing = Some(what),
        None => return,
      },
      _ = tick.tick(), if connected && keeps => outgoing = Some(saying.clone()),
      Ok((length, source)) = socket.recv_from(&mut buffer) => {
        let contents = buffer[..length].try_into().unwrap();
        let receive = Receive { proto: Protocol::Udp, source, destination: address, contents };
        rtc.handle_input(Input::Receive(Instant::now().into_std(), receive)).unwrap();
      }
      () = sleep_until(wake.into()) => rtc.handle_input(Input::Timeout(Instant::now().into_std())).unwrap(),
    }

    if let Some(packet) = outgoing {
      // Drained before the write, as each change of the Rtc asks.
      while let Output::Transmit(transmit) = rtc.poll_output().unwrap() {
        socket.send_to(&transmit.contents, transmit.destination).await.unwrap();
      }

      let writer = rtc.writer(lines[0]).unwrap();
      let pt = writer.payload_params().next().unwrap().pt();
      time += 960;
      writer
        .write(pt, Instant::now().into_std(), MediaTime::new(time, Frequency::FORTY_EIGHT_KHZ), packet)
        .unwrap();
    }
  }
}
