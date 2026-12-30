//! The voice mark of a talk of several's frames (docs/api.md, 「The talk of several」): carried to the other seats
//! here and on the other servers, and told of a server that marks none by whom it hears.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use bmo_receiver::group_talk::mesh::{self, Note};
use bmo_receiver::group_talk::sound::{self, Listener, Out, VOICED};

use crate::integration::common::helpers::until;
use crate::integration::common::queue::{TOKEN, put};
use crate::integration::common::units::OWNERS_ACCOUNT;
use crate::integration::federation_talks::{Talking, three};
use crate::integration::group_talks::{GUEST, NEVER, ROOM, talk};

const WAIT: Duration = Duration::from_secs(20);

// The next frame `ear` is sent: its seat, its number without the mark, and the mark.
async fn hears(ear: &Listener) -> (u32, u32, bool) {
  loop {
    if let Some(Out::Sound(frame)) = tokio::time::timeout(WAIT, ear.next()).await.expect("sound") {
      return read(&frame);
    }
  }
}

fn read(frame: &[u8]) -> (u32, u32, bool) {
  let word = |at: usize| u32::from_le_bytes(frame[at..at + 4].try_into().unwrap());

  (word(0), word(4) & !VOICED, word(4) & VOICED != 0)
}

#[tokio::test]
async fn a_seat_s_mark_reaches_the_other_seats_and_ends_with_its_mute_and_its_socket() {
  let talk = talk(NEVER).await;
  let mine = talk.start(OWNERS_ACCOUNT, "Dana").await;

  talk.rests().await;

  let (_, theirs) = talk.join(&mine, GUEST, "Evan").await;
  let seat = u32::try_from(mine["seat"].as_u64().unwrap()).unwrap();
  let other = u32::try_from(theirs["seat"].as_u64().unwrap()).unwrap();
  let receiver = talk.front.receiver();
  let ear = sound::listen(&receiver, ROOM, other).unwrap();
  let listening = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
  let address = listening.local_addr().unwrap();
  let routes = talk.front.routes.clone();

  tokio::spawn(async move { axum::serve(listening, routes).await });

  let path = talk.seat_path(&mine, &mine["seat"]);
  let url = format!("ws://{address}{path}/sound?account={OWNERS_ACCOUNT}");
  let mut request = url.into_client_request().unwrap();

  request
    .headers_mut()
    .insert("authorization", format!("Bearer {TOKEN}").parse().unwrap());

  let (mut speaking, _) = tokio_tungstenite::connect_async(request).await.unwrap();
  let frame = |number: u32| {
    let mut frame: Vec<u8> = [99, number, 24_000_u32].iter().flat_map(|part| part.to_le_bytes()).collect();

    frame.extend_from_slice(&[1; 480]);
    Message::Binary(frame.into())
  };

  speaking.send(frame(VOICED | 7)).await.unwrap();
  assert_eq!(hears(&ear).await, (seat, 0, true));
  assert_eq!(sound::voiced(&receiver, ROOM), [seat]);

  speaking.send(frame(8)).await.unwrap();
  assert_eq!(hears(&ear).await, (seat, 1, false));
  assert!(sound::voiced(&receiver, ROOM).is_empty());

  speaking.send(frame(VOICED)).await.unwrap();
  assert_eq!(hears(&ear).await, (seat, 2, true));

  let mute = |muted: bool| json!({ "account": OWNERS_ACCOUNT, "muted": muted });

  put(&talk.front, &path, mute(true)).await;
  assert!(sound::voiced(&receiver, ROOM).is_empty(), "a muted seat is not voiced");
  put(&talk.front, &path, mute(false)).await;

  speaking.send(frame(VOICED)).await.unwrap();
  assert_eq!(hears(&ear).await, (seat, 3, true));

  speaking.close(None).await.unwrap();
  while speaking.next().await.is_some() {}
  until("the closed seat's mark gone", || sound::voiced(&receiver, ROOM).is_empty()).await;
}

// The number `of`'s seat goes by on the server `at`.
fn known(at: &Talking, of: &Talking) -> u32 {
  let far = at.on.receiver.group_talks().far(at.room);

  far
    .iter()
    .find(|far| far.server == of.on.name && far.theirs.agent.is_none())
    .unwrap()
    .seat
}

fn speaks(from: &Talking, voiced: bool) {
  sound::spread(&from.on.receiver, from.room, from.seat(), 16_000, &[0; 3200], voiced);
}

#[tokio::test]
async fn a_mark_reaches_another_server_with_the_frame_that_changes_it() {
  let [ann, bea, _cal] = three().await;
  let ear = bea.ear();
  let seat = known(&bea, &ann);

  for voiced in [true, false, true] {
    speaks(&ann, voiced);
    let (from, _, marked) = hears(&ear).await;
    assert_eq!((from, marked), (seat, voiced));
  }

  assert_eq!(sound::voiced(&bea.on.receiver, bea.room), [seat]);
}

#[tokio::test]
async fn a_server_that_marks_no_frame_is_voiced_where_it_is_heard() {
  let [ann, bea, _cal] = three().await;
  let ear = bea.ear();
  let seat = known(&bea, &ann);
  let theirs = bea.on.receiver.group_talks().far(bea.room);
  let seats: Vec<Value> = theirs
    .iter()
    .filter(|far| far.server == ann.on.name)
    .map(|far| serde_json::to_value(&far.theirs).unwrap())
    .collect();
  let old: Note = serde_json::from_value(json!({
    "note": "state", "seats": seats, "hearing": [ann.seat()], "floor": null, "wants": false,
    "playing": false, "used": null,
  }))
  .unwrap();

  assert!(matches!(old, Note::State { voiced: None, .. }));

  // The server here keeps telling its own state, which may come between the old word and the frame.
  tokio::time::timeout(WAIT, async {
    loop {
      mesh::noted(&bea.on.receiver, bea.room, &ann.on.name, old.clone()).await;
      assert_eq!(sound::voiced(&bea.on.receiver, bea.room), [seat]);
      speaks(&ann, false);

      let (from, _, marked) = hears(&ear).await;

      if marked {
        assert_eq!(from, seat);
        break;
      }
    }
  })
  .await
  .expect("a frame marked by whom it hears");
}
