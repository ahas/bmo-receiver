//! A talk's sound over UDP (src/sound_udp.rs): sound both ways between two WebRTC ends, what a stranger's packet
//! gets, what an outsider is told and sent, and how a connection ends. The other end is a str0m of the test's
//! own on the loopback address, which offers as a browser does.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bmo_receiver::config::Sound;
use bmo_receiver::sound_udp::{Heard, Limits, Owner, Reach, Refused, SoundUdp};
use bytecodec::{DecodeExt, EncodeExt};
use str0m::ice::{StunMessage, TransId};
use stun_codec::rfc5389::{Attribute, attributes::XorMappedAddress};
use stun_codec::{Message, MessageClass, MessageDecoder, MessageEncoder};
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::integration::common::peer::{LOOPBACK, Offering, packet, socket};

// A public address no packet is ever sent to.
const SEEN: &str = "1.2.3.4:5555";
const WITHIN: Duration = Duration::from_secs(20);

async fn road(stun: String, limits: Limits) -> SoundUdp {
  let settings = Sound {
    stun,
    ..Sound::default()
  };

  SoundUdp::bind(&settings, limits, Some(LOOPBACK)).await.unwrap()
}

fn seat(name: &str) -> Owner {
  Owner {
    talk: "talk".to_owned(),
    seat: name.to_owned(),
    server: false,
  }
}

async fn next<T>(channel: &mut mpsc::Receiver<T>) -> Option<T> {
  timeout(WITHIN, channel.recv()).await.expect("nothing came")
}

#[tokio::test]
async fn sound_goes_both_ways() {
  let road = road(String::new(), Limits::default()).await;
  let offering = Offering::new(2).await;
  let mut accepted = road.accept(seat("a"), Reach::Member, &offering.offer).await.unwrap();
  assert_eq!(accepted.receiving, [0, 1]);
  let mut peer = offering.answered(&accepted.answer, None);

  assert!(matches!(next(&mut accepted.heard).await, Some(Heard::Connected)));

  peer.say.send(packet(8000)).await.unwrap();
  let Some(Heard::Frame { line, opus, .. }) = next(&mut accepted.heard).await else {
    panic!("no frame came");
  };
  assert_eq!((line, &*opus), (0, &packet(8000)[..]));
  assert!(accepted.link.heard_within(WITHIN));

  accepted.link.write(1, 960, Arc::from([4, 5, 6]));
  assert_eq!(next(&mut peer.heard).await, Some((1, vec![4, 5, 6])));
}

#[tokio::test]
async fn a_packet_under_a_wrong_password_is_not_answered() {
  let road = road(String::new(), Limits::default()).await;
  let (socket, _) = socket().await;
  let offer = Offering::new(2).await.offer;
  let accepted = road.accept(seat("a"), Reach::Member, &offer).await.unwrap();
  let value =
    |sdp: &str, name: &str| sdp.lines().find_map(|line| line.strip_prefix(name)).unwrap().to_owned();
  let username = format!("{}:{}", value(&accepted.answer, "a=ice-ufrag:"), value(&offer, "a=ice-ufrag:"));
  let password = value(&accepted.answer, "a=ice-pwd:");
  let signer = str0m::crypto::from_feature_flags().sha1_hmac_provider;
  let server = SocketAddr::new(LOOPBACK, road.port());
  let check = async |password: &str| {
    let id = TransId::new();
    let request = StunMessage::binding_request(&username, id, true, 1, 1, false);
    let mut bytes = [0; 512];
    let length = request
      .to_bytes(Some(password.as_bytes()), &mut bytes, |key, parts| signer.sha1_hmac(key, parts))
      .unwrap();
    socket.send_to(&bytes[..length], server).await.unwrap();

    id
  };

  check("not-the-password-of-this-one").await;
  let right = check(&password).await;

  let mut buffer = [0; 512];
  // The server's own checks arrive here too, so the first reply is looked for.
  loop {
    let length = timeout(WITHIN, socket.recv(&mut buffer)).await.unwrap().unwrap();
    let message = StunMessage::parse(&buffer[..length]).unwrap();

    if message.is_successful_binding_response() || message.error_code().is_some() {
      assert_eq!(message.trans_id(), right);
      break;
    }
  }
}

// A STUN server that says every asker is at `SEEN`, unsigned as a public one answers.
async fn stun_server() -> String {
  let (socket, address) = socket().await;

  tokio::spawn(async move {
    let mut buffer = [0; 512];

    while let Ok((length, source)) = socket.recv_from(&mut buffer).await {
      let mut decoder = MessageDecoder::<Attribute>::new();
      let asked = decoder.decode_from_bytes(&buffer[..length]).unwrap().unwrap();
      let id = asked.transaction_id();
      let mut reply = Message::<Attribute>::new(MessageClass::SuccessResponse, asked.method(), id);
      reply.add_attribute(Attribute::XorMappedAddress(XorMappedAddress::new(SEEN.parse().unwrap())));
      let bytes = MessageEncoder::new().encode_into_bytes(reply).unwrap();
      socket.send_to(&bytes, source).await.unwrap();
    }
  });

  address.to_string()
}

#[tokio::test]
async fn an_outsider_is_told_no_private_address_and_none_of_its_own_is_sent_to() {
  let road = road(stun_server().await, Limits::default()).await;
  // The offers name these two sockets, and nothing but the receiver is left to send to them.
  let (outsiders, outsiders_at) = socket().await;
  let (members, members_at) = socket().await;
  let offering = async |address| Offering::at(socket().await.0, address, 2).offer;

  let outsider = road
    .accept(seat("guest"), Reach::Outsider, &offering(outsiders_at).await)
    .await
    .unwrap();
  let addresses: Vec<&str> = outsider
    .answer
    .lines()
    .filter(|line| line.starts_with("a=candidate:"))
    .filter_map(|line| line.split(' ').nth(4))
    .collect();
  assert_eq!(addresses, ["1.2.3.4"]);

  // The member's check arriving says checks were due, the outsider's offered first.
  let _member = road.accept(seat("member"), Reach::Member, &offering(members_at).await).await.unwrap();
  timeout(WITHIN, members.recv(&mut [0; 512])).await.unwrap().unwrap();
  assert!(outsiders.try_recv(&mut [0; 512]).is_err(), "a private address was sent to");
}

#[tokio::test]
async fn a_configured_port_is_offered_at_the_public_address_too() {
  let free = socket().await.1.port();

  for port in [0, free] {
    let settings = Sound {
      stun: stun_server().await,
      port,
      ..Sound::default()
    };
    let road = SoundUdp::bind(&settings, Limits::default(), Some(LOOPBACK)).await.unwrap();
    let offer = Offering::new(2).await.offer;
    let answer = road.accept(seat("a"), Reach::Member, &offer).await.unwrap().answer;
    let offered = |address: &str| answer.contains(&format!(" {address} typ srflx"));

    assert!(offered("1.2.3.4 5555"), "{answer}");
    assert_eq!(offered(&format!("1.2.3.4 {}", road.port())), port != 0, "{answer}");
  }
}

#[tokio::test]
async fn an_outsider_with_no_public_road_is_refused() {
  let road = road(String::new(), Limits::default()).await;
  let offer = Offering::new(2).await.offer;

  assert!(matches!(
    road.accept(seat("guest"), Reach::Outsider, &offer).await,
    Err(Refused::NoAddress)
  ));
}

#[tokio::test]
async fn a_seat_holds_one_connection_and_one_that_never_connects_is_let_go() {
  let lasting = road(String::new(), Limits::default()).await;
  let offer = Offering::new(2).await.offer;
  let mut first = lasting.accept(seat("a"), Reach::Member, &offer).await.unwrap();
  let mut other = lasting.accept(seat("b"), Reach::Member, &offer).await.unwrap();
  let _second = lasting.accept(seat("a"), Reach::Member, &offer).await.unwrap();

  assert!(next(&mut first.heard).await.is_none(), "the seat's last connection closes");
  assert_eq!(other.heard.try_recv().err(), Some(mpsc::error::TryRecvError::Empty));

  let brief = Limits {
    connect: Duration::from_millis(50),
    ..Limits::default()
  };
  let brief = road(String::new(), brief).await;
  let mut unmet = brief.accept(seat("a"), Reach::Member, &offer).await.unwrap();

  assert!(next(&mut unmet.heard).await.is_none());
}

#[tokio::test]
async fn nothing_told_an_outsider_names_a_private_address() {
  let road = road(stun_server().await, Limits::default()).await;
  let offer = Offering::new(2).await.offer;
  let answered = road.accept(seat("guest"), Reach::Outsider, &offer).await.unwrap();
  let offered = road.offer(seat("server"), Reach::Outsider, 2).await.unwrap();

  for told in [&answered.answer, &offered.offer] {
    let candidates: Vec<&str> = told.lines().filter(|line| line.starts_with("a=candidate:")).collect();

    assert!(!candidates.is_empty(), "{told}");
    assert!(candidates.iter().all(|line| !line.contains("127.0.0.1")), "{candidates:?}");
  }
}
