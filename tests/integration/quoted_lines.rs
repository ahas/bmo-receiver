//! How a reply that quotes a part of the message it answers reads in the session's transcript, beside a reply to the
//! whole message (docs/wake.md, 「Folds」).

use std::collections::HashSet;
use std::sync::Arc;

use bmo_receiver::chat::shape::Reading;
use bmo_receiver::receiver::Inbound;
use bmo_receiver::receiver::rows;
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::fill_marks;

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

async fn line_of(
  receiver: &bmo_receiver::receiver::Receiver,
  message: i64,
  shown: &HashSet<i64>,
) -> String {
  let row = rows::message(receiver.db(), ROOM, message, "road-a").await.unwrap().unwrap();
  let lines = Reading {
    receiver,
    owner: OWNER,
    fetch_on_demand: false,
    shown,
  }
  .lines(&[row])
  .await
  .unwrap();

  assert_eq!(lines.len(), 1, "{lines:?}");
  lines[0].clone()
}

#[tokio::test]
async fn a_reply_quoting_a_part_reads_as_that_part_and_a_reply_to_the_whole_as_the_whole() {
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

  let nothing = HashSet::new();
  let shape = &CHAT_ROUND.shape;
  let part = line_of(&receiver, 2, &nothing).await;

  assert!(part.contains("[quotes part of message 1, sent by someone at "), "{part}");
  assert!(part.contains(": then more]"), "{part}");
  assert!(
    !part.contains("the whole first message"),
    "the answered message's own words stay out: {part}"
  );

  let whole = line_of(&receiver, 3, &nothing).await;
  let quoted = whole.contains("which said: the whole first message and then more]");

  assert!(quoted, "{whole}");
  assert!(!whole.contains("quotes part"), "{whole}");

  let gone = line_of(&receiver, 4, &nothing).await;

  assert!(
    gone.contains(&fill_marks(&shape.quoted_passage_missing, &[("id", "99"), ("quote", "a gone part")])),
    "{gone}"
  );

  let shown = HashSet::from([1]);
  let shown_part = line_of(&receiver, 2, &shown).await;

  assert!(
    shown_part.contains(": then more]"),
    "a part is shown even where its message is shown elsewhere: {shown_part}"
  );
}
