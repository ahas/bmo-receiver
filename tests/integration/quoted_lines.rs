//! How a reply that quotes a part of the message it answers reads in the session's transcript, beside a reply to the
//! whole message (docs/wake.md, 「Folds」).

use std::sync::Arc;

use bmo_receiver::chat::shape::Reading;
use bmo_receiver::receiver::Inbound;
use bmo_receiver::receiver::rows;

use crate::integration::common::Scratch;
use crate::integration::common::queue::stood_on;
use crate::integration::common::units::{OWNER, StandInChat};

const ROOM: i64 = -813;

fn said(message_id: i64, text: &str, answers: Option<i64>, passage: Option<&str>) -> Inbound {
  Inbound {
    chat_id: ROOM,
    message_id,
    sender_id: Some(OWNER),
    sender_name: "someone".into(),
    sent_at: 1_760_000_000_000,
    text: text.into(),
    image_path: None,
    image_state: None,
    transcript: None,
    voice_seconds: None,
    voice_state: None,
    reply_to_message_id: answers,
    quoted_passage: passage.map(str::to_owned),
    via: "road-a".into(),
    mode: None,
    via_reader: None,
    agents_own: None,
    reader_account: None,
    album: None,
  }
}

async fn line_of(receiver: &bmo_receiver::receiver::Receiver, message: i64) -> String {
  let row = rows::message(receiver.db(), ROOM, message, "road-a").await.unwrap().unwrap();
  let lines = Reading { receiver }.lines(&[row]).await.unwrap();

  assert_eq!(lines.len(), 1, "{lines:?}");
  lines[0].clone()
}

#[tokio::test]
async fn a_reply_quoting_a_part_carries_that_part_as_a_note_and_a_reply_to_the_whole_none() {
  let scratch = Scratch::new().await;
  let chat = Arc::new(StandInChat::new("road-a").holding(&[ROOM]));
  let receiver = stood_on(&scratch, OWNER, vec![chat]).await.receiver();

  for message in [
    said(1, "the whole first message and then more", None, None),
    said(2, "about this", Some(1), Some("then more")),
    said(3, "about all of it", Some(1), None),
    said(4, "about a message gone", Some(99), Some("a gone part")),
  ] {
    rows::save_message(receiver.db(), &message, None, None).await.unwrap();
  }

  let part = line_of(&receiver, 2).await;

  assert!(part.contains("[reply:1]"), "{part}");
  assert!(part.ends_with("\nquote: then more"), "{part}");
  assert!(
    !part.contains("the whole first message"),
    "the answered message's own words stay out: {part}"
  );

  let whole = line_of(&receiver, 3).await;

  assert!(!whole.contains("quote:") && !whole.contains("the whole first message"), "{whole}");

  let gone = line_of(&receiver, 4).await;

  assert!(gone.ends_with("\nquote: a gone part"), "{gone}");
}
