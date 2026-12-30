use std::collections::BTreeSet;

use federation::Error;
use federation::crypto::RoomKey;
use federation::ids::{RoomId, ServerName};
use federation::talk::{Grant, Opener, Way, seal_frame};

use crate::common::{secret, server};

const ROOM: RoomId = RoomId([7; 32]);

fn way<'a>(from: &'a ServerName, to: &'a ServerName) -> Way<'a> {
  Way {
    room: ROOM,
    from,
    to,
    link: "ticket",
  }
}

#[test]
fn a_talk_key_opens_for_a_server_of_the_talk_alone() {
  let (ann, bob, cat) = (server("a.example/bmo"), server("b.example/bmo"), server("c.example/bmo"));
  let (ann_secret, bob_secret, cat_secret) = (secret(1), secret(3), secret(5));
  let key = RoomKey([9; 32]);
  let among = BTreeSet::from([ann.clone(), bob.clone()]);
  let sealing = bob_secret.public().sealing;
  let grant = Grant::new(way(&ann, &bob), 1, among.clone(), &key, &sealing, [11; 32], &ann_secret).unwrap();
  let from = ann_secret.public().signing;

  assert_eq!(grant.open(way(&ann, &bob), &from, &bob_secret), Ok(key.clone()));
  assert!(grant.open(way(&ann, &cat), &from, &cat_secret).is_err());
  assert!(grant.open(way(&ann, &bob), &from, &cat_secret).is_err());
  assert_eq!(
    grant.open(way(&ann, &bob), &cat_secret.public().signing, &bob_secret),
    Err(Error::Signature)
  );
  let other = Way {
    link: "another",
    ..way(&ann, &bob)
  };
  assert_eq!(grant.open(other, &from, &bob_secret), Err(Error::Signature));
  let outside = Grant::new(way(&ann, &cat), 1, among, &key, &sealing, [11; 32], &ann_secret);
  assert!(outside.is_err());
}

#[test]
fn a_frame_moved_or_sent_again_is_refused() {
  let ann = server("a.example/bmo");
  let key = RoomKey([9; 32]);
  let frame = |seat, number| seal_frame(ROOM, &ann, &key, 2, seat, number, b"sound").unwrap();
  let mut opener = Opener::new(ROOM, ann.clone(), 2, key.clone());
  let first = frame(1, 1);

  assert_eq!(opener.open(&first), Ok((1, b"sound".to_vec())));
  assert_eq!(opener.open(&first), Err(Error::Cipher));
  let mut seat_moved = frame(1, 2);
  seat_moved[7] = 4;
  assert_eq!(opener.open(&seat_moved), Err(Error::Cipher));
  let mut number_moved = frame(1, 3);
  number_moved[15] = 8;
  assert_eq!(opener.open(&number_moved), Err(Error::Cipher));
  // A refused frame leaves the numbers as they were, and a gap is taken.
  assert_eq!(opener.open(&frame(2, 5)), Ok((2, b"sound".to_vec())));
  assert_eq!(opener.open(&frame(2, 4)), Err(Error::Cipher));
  let mut elsewhere = Opener::new(RoomId([8; 32]), ann.clone(), 2, key.clone());
  assert_eq!(elsewhere.open(&frame(1, 6)), Err(Error::Cipher));
}
