//! What a chat service says happened to a message on its platform (docs/messages.md): its reactions, each listed
//! person's taking what the change gives them and, where the change is the whole set, the rest taken off; its
//! deletion there, which marks the message and keeps its words; and how many have read it, each service's newest
//! count standing and every service's counted together.

use std::sync::Arc;

use bmo_chat_client::{
  ChatReceiver, Deletion, ErrorCode, MessageReads, PersonReactions, ReactionChange, ReadChange,
};
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::receiver::Room;

use super::inbound;
use crate::integration::common::Scratch;
use crate::integration::common::units::{StandInChat, Standing, standing};

const ROOM: i64 = -121;

async fn stood() -> (Scratch, tempfile::TempDir, Standing) {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let chat = Arc::new(StandInChat::new("road-a").holding(&[ROOM]));
  let standing = standing(scratch.db(), DataRoot::new(data.path()), vec![chat]);

  (scratch, data, standing)
}

async fn said(standing: &Standing, message_id: i64, text: &str) {
  standing
    .receiver
    .message(&inbound(ROOM, message_id, 55, text), &Default::default(), Room::default())
    .await
    .unwrap();
}

fn change(message_id: i64, reactions: &[(Option<i64>, &[&str])], whole: bool) -> ReactionChange {
  ReactionChange {
    via: "road-a".into(),
    room_id: ROOM,
    message_id,
    stamp: None,
    reactions: reactions
      .iter()
      .map(|(person, emojis)| PersonReactions {
        person_id: *person,
        emojis: emojis.iter().map(|emoji| (*emoji).to_owned()).collect(),
      })
      .collect(),
    whole,
  }
}

async fn reactions(scratch: &Scratch, message_id: i64) -> Vec<String> {
  scratch
    .texts(&format!(
      r#"SELECT "by" || ' ' || "emoji" FROM "message_reactions" WHERE "chat_id" = {ROOM} AND "message_id" = {message_id} ORDER BY "by""#
    ))
    .await
}

#[tokio::test]
async fn a_reaction_change_sets_each_listed_persons_reaction_and_a_whole_one_takes_the_rest_off() {
  let (scratch, _data, standing) = stood().await;

  said(&standing, 1, "words").await;
  standing
    .receiver
    .reactions_changed(change(1, &[(Some(7), &["👍"]), (Some(8), &["❤"])], false))
    .await
    .unwrap();

  assert_eq!(reactions(&scratch, 1).await, ["7 👍", "8 ❤"]);

  // A person taking theirs off, and the account itself reacting under the provider's key.
  standing
    .receiver
    .reactions_changed(change(1, &[(Some(8), &[]), (None, &["🔥"])], false))
    .await
    .unwrap();

  assert_eq!(reactions(&scratch, 1).await, ["7 👍", "road-a 🔥"]);

  // The whole set: whoever it does not list has none.
  standing
    .receiver
    .reactions_changed(change(1, &[(Some(9), &["😂"])], true))
    .await
    .unwrap();

  assert_eq!(reactions(&scratch, 1).await, ["9 😂"]);

  let refused = standing
    .receiver
    .reactions_changed(change(99, &[(Some(7), &["👍"])], false))
    .await
    .unwrap_err();

  assert_eq!(refused.code, ErrorCode::NotFound);
}

#[tokio::test]
async fn a_message_deleted_on_the_platform_is_marked_and_keeps_its_words() {
  let (scratch, _data, standing) = stood().await;

  said(&standing, 2, "the words that went").await;
  standing
    .receiver
    .deleted(Deletion {
      via: "road-a".into(),
      room_id: ROOM,
      message_ids: vec![2, 404],
      stamps: vec![],
    })
    .await
    .unwrap();

  assert_eq!(
    scratch
      .texts(&format!(
        r#"SELECT "text" || ' ' || ("deleted_at" IS NOT NULL)::text FROM "messages" WHERE "chat_id" = {ROOM} AND "message_id" = 2"#
      ))
      .await,
    ["the words that went true"]
  );
}

#[tokio::test]
async fn a_message_known_by_another_number_is_found_by_who_sent_it_and_when() {
  let (scratch, _data, standing) = stood().await;
  let sent = inbound(ROOM, 3, 55, "said once");

  said(&standing, 3, "said once").await;
  standing
    .receiver
    .deleted(Deletion {
      via: "road-a".into(),
      room_id: ROOM,
      message_ids: vec![],
      stamps: vec![bmo_chat_client::MessageStamp {
        sender_id: 55,
        sent_at: sent.sent_at,
      }],
    })
    .await
    .unwrap();

  assert_eq!(
    scratch
      .texts(&format!(
        r#"SELECT ("deleted_at" IS NOT NULL)::text FROM "messages" WHERE "chat_id" = {ROOM} AND "message_id" = 3"#
      ))
      .await,
    ["true"]
  );
}

fn reads(via: &str, counts: &[(i64, u32)]) -> ReadChange {
  ReadChange {
    via: via.into(),
    room_id: ROOM,
    reads: counts
      .iter()
      .map(|(message_id, readers)| MessageReads {
        message_id: *message_id,
        stamp: None,
        readers: *readers,
      })
      .collect(),
  }
}

async fn read_count(standing: &Standing, message_id: i64) -> Option<i64> {
  bmo_receiver::receiver::reads::readers(standing.receiver.db(), ROOM, message_id)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_read_count_stands_newest_per_service_and_every_services_are_counted_together() {
  let (scratch, _data, standing) = stood().await;

  said(&standing, 1, "read by some").await;
  said(&standing, 2, "read by none told").await;
  assert_eq!(read_count(&standing, 1).await, None, "no service told a count");

  standing.receiver.reads_changed(reads("road-a", &[(1, 1), (99, 4)])).await.unwrap();
  assert_eq!(read_count(&standing, 1).await, Some(1));
  standing.receiver.reads_changed(reads("road-a", &[(1, 3)])).await.unwrap();
  assert_eq!(read_count(&standing, 1).await, Some(3), "the newest count of a service stands");
  standing.receiver.reads_changed(reads("road-b", &[(1, 2), (2, 0)])).await.unwrap();

  assert_eq!(read_count(&standing, 1).await, Some(5), "every service's count is counted together");
  assert_eq!(read_count(&standing, 2).await, Some(0), "nought told stands apart from none told");
  assert_eq!(
    scratch
      .texts(&format!(r#"SELECT "message_id"::text FROM "message_read_counts" WHERE "chat_id" = {ROOM} AND "message_id" = 99"#))
      .await,
    Vec::<String>::new(),
    "a message the room does not hold keeps nothing"
  );
}

#[tokio::test]
async fn a_read_count_named_by_the_number_a_service_gave_its_copy_counts_the_kept_message() {
  let (scratch, _data, standing) = stood().await;

  said(&standing, 5, "carried there").await;
  scratch
    .run(
      r#"INSERT INTO "room_deliveries" ("chat_id", "message_id", "provider", "provider_message_id", "delivered_at")
         VALUES ($1, 5, 'road-b', 7005, 1)"#,
      vec![ROOM.into()],
    )
    .await;
  standing.receiver.reads_changed(reads("road-b", &[(7005, 2)])).await.unwrap();

  assert_eq!(read_count(&standing, 5).await, Some(2));
}
