//! The owner's private room (docs/receiver.md, 「Identity, and reaching the owner」): the private room of his
//! account, found the way anyone's is; a chat service's one-to-one with his sender is his as `privateTo` says; no
//! room is found where his account keeps none, and the command stands one up once.

use std::sync::Arc;

use bmo_chat_client::ChatVoice;
use tempfile::tempdir;

use bmo_receiver::accounts::keep_private;
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::owner_room::stand_up;
use bmo_receiver::private_rooms::at_start;
use bmo_receiver::store::settings;

use crate::integration::common::Scratch;
use crate::integration::common::units::{AGENT, OWNER, OWNERS_ACCOUNT, StandInChat, deployment, unrun};

const PRIVATE: i64 = -9_000_000_000_010;

#[tokio::test]
async fn the_owners_room_is_his_accounts_private_room_found_as_anyones() {
  let scratch = Scratch::new().await;
  let data = tempdir().unwrap();
  let road = || vec![Arc::new(StandInChat::new("road-a").holding(&[OWNER]).owners(OWNER))];
  let found = unrun(scratch.db(), DataRoot::new(data.path()), road(), deployment());
  let receiver = found.receiver.clone();

  receiver.keep_owners_room(None);
  found.web.linking(OWNER, OWNERS_ACCOUNT.to_string());
  keep_private(scratch.db(), PRIVATE, Some(OWNERS_ACCOUNT)).await.unwrap();

  assert_eq!(receiver.find_owners_room().await, Some(PRIVATE), "his account's private room");
  assert!(receiver.roads().is_owner_room(PRIVATE).await, "the room found is the owner's");
  assert!(
    receiver.roads().is_owner_room(OWNER).await,
    "a service's one-to-one with his sender is his by its privateTo"
  );
  assert_eq!((receiver.owner_room(), receiver.owner_id()), (Some(PRIVATE), OWNER));

  let other = Scratch::new().await;
  let none = unrun(
    other.db(),
    DataRoot::new(data.path()),
    vec![Arc::new(StandInChat::new("road-a"))],
    deployment(),
  );

  none.receiver.keep_owners_room(None);
  none.web.linking(OWNER, OWNERS_ACCOUNT.to_string());

  assert_eq!(
    none.receiver.find_owners_room().await,
    None,
    "no room is made up where he keeps none and no service holds a one-to-one with him"
  );
  assert_eq!(none.receiver.owner_room(), None);

  let third = Scratch::new().await;
  let asked = unrun(third.db(), DataRoot::new(data.path()), road(), deployment());

  asked.receiver.keep_owners_room(None);
  asked.web.linking(OWNER, OWNERS_ACCOUNT.to_string());

  assert_eq!(
    asked.receiver.find_owners_room().await,
    Some(OWNER),
    "where the record keeps none, the service's one-to-one with his sender is found"
  );
  assert_eq!(
    third.texts(r#"SELECT "chat_id" || ' ' || "account" FROM "private_rooms""#).await,
    [format!("{OWNER} {OWNERS_ACCOUNT}")],
    "and kept as his account's"
  );
}

// A room a chat service reads and answers in the person's own account alone, numbered below his one-to-one.
const READ_ALONE: i64 = -9_000_000_000_011;

#[tokio::test]
async fn a_private_room_no_service_speaks_in_with_its_own_voice_is_passed_over_while_another_is_kept() {
  let scratch = Scratch::new().await;
  let data = tempdir().unwrap();
  let roads = vec![
    Arc::new(
      StandInChat::new("road-a")
        .holding(&[OWNER])
        .owners(OWNER)
        .room_moding(OWNER, &[ChatVoice::BotAccount, ChatVoice::HumanReader]),
    ),
    Arc::new(
      StandInChat::new("road-b")
        .holding(&[READ_ALONE])
        .privating(READ_ALONE, OWNER)
        .room_moding(READ_ALONE, &[ChatVoice::HumanAvatar, ChatVoice::HumanReader]),
    ),
  ];
  let found = unrun(scratch.db(), DataRoot::new(data.path()), roads, deployment());
  let receiver = found.receiver.clone();

  receiver.keep_owners_room(None);
  found.web.linking(OWNER, OWNERS_ACCOUNT.to_string());
  keep_private(scratch.db(), READ_ALONE, Some(OWNERS_ACCOUNT)).await.unwrap();

  assert_eq!(
    receiver.find_owners_room().await,
    Some(READ_ALONE),
    "the one private room kept stands, though no service speaks there with its own voice"
  );

  keep_private(scratch.db(), OWNER, Some(OWNERS_ACCOUNT)).await.unwrap();

  assert_eq!(
    receiver.find_owners_room().await,
    Some(OWNER),
    "the room a service speaks in with its own voice comes first, though its number is higher"
  );
}

#[tokio::test]
async fn the_command_stands_the_room_up_once_on_the_record_alone() {
  let scratch = Scratch::new().await;
  let (room, made) = stand_up(scratch.db(), AGENT, "the owner's room").await.unwrap();

  assert!(made && room < 0, "a room numbered below every room: {room}");

  let providers = scratch
    .texts(&format!(r#"SELECT "provider" FROM "room_providers" WHERE "chat_id" = {room}"#))
    .await;
  let answerers = scratch
    .texts(&format!(r#"SELECT "supervisor" FROM "room_supervisors" WHERE "chat_id" = {room}"#))
    .await;
  let title = scratch
    .texts(&format!(r#"SELECT "title" FROM "chat_titles" WHERE "chat_id" = {room}"#))
    .await;
  let numbered = scratch
    .texts(&format!(
      r#"SELECT "sender_id"::text FROM "provider_users" WHERE "provider" = 'record' AND "user_id" = '{AGENT}'"#
    ))
    .await;

  assert_eq!(providers, vec!["record".to_owned()], "the record is its one provider");
  assert!(answerers.is_empty(), "the room names no supervisor, so the default answerer answers it");
  assert_eq!(title, vec!["the owner's room".to_owned()]);
  assert_eq!(numbered.len(), 1, "the configured agent holds a number of the console's own");
  assert!(numbered[0].parse::<i64>().unwrap() < 0);

  let (again, made) = stand_up(scratch.db(), AGENT, "another title").await.unwrap();

  assert_eq!((again, made), (room, false), "a second run stands up nothing");
  assert_eq!(settings::get(scratch.db(), "owner_room_made").await.unwrap(), Some(room.to_string()));
}

#[tokio::test]
async fn a_room_number_once_given_is_never_given_again_and_stays_below_every_room_the_store_holds() {
  use bmo_receiver::roads::record::next_room;

  let scratch = Scratch::new().await;

  // A room another provider numbered stands only in the messages: the next number goes below it.
  scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via")
         VALUES (-9000000000004, 1, 5, 'someone', 1, 'hello', 'road-a')"#,
      vec![],
    )
    .await;

  let first = next_room(scratch.db()).await.unwrap();

  assert_eq!(first, -9_000_000_000_005);

  // The room given that number is retired, every row of it gone: its number stays retired.
  scratch.run(r#"DELETE FROM "messages""#, vec![]).await;

  assert_eq!(
    next_room(scratch.db()).await.unwrap(),
    first - 1,
    "a retired room's number is never given again"
  );

  // A room another chat service numbered in its own range moves nothing of the record's.
  scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via")
         VALUES (-9001000000000, 1, 5, 'someone', 1, 'hello', 'road-a')"#,
      vec![],
    )
    .await;
  assert_eq!(
    next_room(scratch.db()).await.unwrap(),
    first - 2,
    "the record numbers within its own range"
  );
}

#[tokio::test]
async fn the_records_first_room_is_the_top_of_its_range() {
  let scratch = Scratch::new().await;

  assert_eq!(bmo_receiver::roads::record::next_room(scratch.db()).await.unwrap(), -9_000_000_000_001);
}

#[tokio::test]
async fn the_room_the_command_stood_up_is_found_at_start_linked_or_not() {
  let scratch = Scratch::new().await;
  let data = tempdir().unwrap();
  let (room, _) = stand_up(scratch.db(), AGENT, "the owner's room").await.unwrap();
  let start = || async {
    let standing = unrun(
      scratch.db(),
      DataRoot::new(data.path()),
      vec![Arc::new(StandInChat::new("road-a"))],
      deployment(),
    );

    standing.receiver.keep_owners_room(None);
    standing
  };

  // Before his sender is linked to an account, the room stood up for him is his.
  let unlinked = start().await;

  at_start(&unlinked.receiver).await.unwrap();
  assert_eq!(
    unlinked.receiver.owner_room(),
    Some(room),
    "the stood-up room, while no account is linked"
  );
  assert!(unlinked.receiver.roads().is_owner_room(room).await);

  // Once it is linked, the start keeps the room as his account's and finds it as anyone's.
  let linked = start().await;

  linked.web.linking(OWNER, OWNERS_ACCOUNT.to_string());
  at_start(&linked.receiver).await.unwrap();
  assert_eq!(linked.receiver.owner_room(), Some(room), "his account's private room");
  assert_eq!(
    scratch.texts(r#"SELECT "chat_id" || ' ' || "account" FROM "private_rooms""#).await,
    [format!("{room} {OWNERS_ACCOUNT}")],
  );
}
