//! Taking back lines the fault misfiled as an agent's (docs/messages.md, 「The archive」): on a scratch store
//! standing in for the live one, the pass lists the rows first and writes nothing; the mending gives the person
//! their name and no agent and leaves the avatar lines, the agent's own record sends and the receiver's fixed
//! lines; it is asked again and takes nothing; a misfiled picture row is asked of the chat service by the number
//! its delivery there was answered under, and kept; a sender that no longer stands as the agent's anywhere loses
//! the picture it had been made to wear; and a bot's own rows are never on the list.

use std::io::Cursor;
use std::sync::Arc;

use bmo_chat_client::MessageFile;
use bmo_receiver::data_root::DataRoot;
use bmo_receiver::one;
use bmo_receiver::receiver::line_mends;
use bmo_receiver::receiver::rows;
use bmo_receiver::roads::Road;
use image::{ImageFormat, Rgb, RgbImage};
use receiver_client::{FillOutcome, LineMend};

use crate::integration::common::Scratch;
use crate::integration::common::units::{
  AGENT, FilesAnswer, OWNER, SENDER, StandInChat, Standing, standing,
};

/// A room read through the owner's own account, whose identity is his number: the fault's shape.
const THROUGH: i64 = -6_007;
/// A room with a person's misfiled line and no line of the agent's under their number anywhere.
const PLAIN: i64 = -7_777;
/// A group the bot speaks in, where the agent's rows are what they say they are.
const BOT_ROOM: i64 = -7_778;
const ROAD: &str = "road-a";
const ACCOUNT: i64 = 1;
/// A person of another room, whose number stands nowhere as the agent's.
const MEMBER: i64 = 4242;
/// The record number the agent was given when its rooms were stood up.
const AGENT_NUMBER: i64 = -5;
/// The number the room's chat service answered the misfiled picture under.
const COPY: i64 = 7_700_001;
const PICTURE_PATH: &str = "/avatars/set/agent/6167656e742d61.jpg";

fn png() -> Vec<u8> {
  let mut bytes = Cursor::new(Vec::new());

  RgbImage::from_pixel(4, 4, Rgb([10, 20, 30]))
    .write_to(&mut bytes, ImageFormat::Png)
    .unwrap();

  bytes.into_inner()
}

// One row as the fault and the honest record leave them: road, sender, the name it wears, whose agent it holds,
// the voice it was kept in and the account that heard it.
#[allow(clippy::too_many_arguments)]
async fn row(
  scratch: &Scratch,
  room: i64,
  message: i64,
  via: &str,
  sender: i64,
  name: &str,
  agent: Option<&str>,
  voice: Option<&str>,
  reader: Option<i64>,
) {
  scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via", "agent_name", "voice", "reader_account")
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)"#,
      vec![
        room.into(),
        message.into(),
        sender.into(),
        name.into(),
        (1_760_000_000_000 + message).into(),
        "words".into(),
        via.into(),
        agent.into(),
        voice.into(),
        reader.into(),
      ],
    )
    .await;
}

async fn marking(scratch: &Scratch, room: i64, message: i64, kind: &str) {
  scratch
    .run(
      r#"UPDATE "messages" SET "kind" = $3 WHERE "chat_id" = $1 AND "message_id" = $2"#,
      vec![room.into(), message.into(), kind.into()],
    )
    .await;
}

// The store as the fault left it: eight misfiled rows of the owner's in `THROUGH`, five avatar lines and the
// record's own agent lines beside them, the picture row carried out and answered a number; one misfiled row of
// another person's in `PLAIN`, their number made to wear the agent's picture; a bot's own rows in `BOT_ROOM`.
async fn faulted(chat: StandInChat) -> (Scratch, tempfile::TempDir, Standing, Arc<StandInChat>) {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let chat = Arc::new(chat.holding(&[THROUGH, BOT_ROOM]));
  let standing = standing(scratch.db(), DataRoot::new(data.path()), vec![chat.clone()]);

  // The person who is not the owner: a user the web unit links, so their number proves a person's.
  standing.web.linking(MEMBER, "member-name".to_owned());

  for message in 10..17 {
    row(&scratch, THROUGH, message, Road::Record.key(), OWNER, SENDER, Some(AGENT), None, None).await;
  }

  row(
    &scratch,
    THROUGH,
    20,
    ROAD,
    OWNER,
    SENDER,
    Some(AGENT),
    Some("human-reader"),
    Some(ACCOUNT),
  )
  .await;

  for message in 30..35 {
    row(
      &scratch,
      THROUGH,
      message,
      ROAD,
      OWNER,
      SENDER,
      Some(AGENT),
      Some("human-avatar"),
      Some(ACCOUNT),
    )
    .await;
  }

  // The agent's own lines on the record: the receiver's fixed line and the agent's send under its number.
  row(&scratch, THROUGH, 40, Road::Record.key(), AGENT_NUMBER, SENDER, Some(AGENT), None, None).await;
  marking(&scratch, THROUGH, 40, "fixed-line").await;
  row(&scratch, THROUGH, 41, Road::Record.key(), AGENT_NUMBER, SENDER, Some(AGENT), None, None).await;

  // The misfiled picture row (the last of the seven): kept with no bytes, its one copy the number the road
  // answered when the fault carried it out.
  scratch
    .run(
      r#"INSERT INTO "room_deliveries" ("chat_id", "message_id", "provider", "provider_message_id", "delivered_at")
         VALUES ($1, $2, $3, $4, $5)"#,
      vec![THROUGH.into(), 16.into(), ROAD.into(), COPY.into(), 1_760_000_001_000_i64.into()],
    )
    .await;

  // A healthy row of the same person, which is where their name is read back from.
  row(&scratch, THROUGH, 1, ROAD, OWNER, "ahas", None, None, Some(ACCOUNT)).await;

  row(&scratch, PLAIN, 60, Road::Record.key(), MEMBER, SENDER, Some(AGENT), None, None).await;

  // The agent's picture, set and worn by both persons' numbers by the fault.
  scratch
    .run(
      r#"INSERT INTO "agent_avatar_sets" ("agent_name", "path", "set_at") VALUES ($1, $2, $3)"#,
      vec![AGENT.into(), PICTURE_PATH.into(), 1.into()],
    )
    .await;

  for number in [OWNER, MEMBER] {
    scratch
      .run(
        r#"INSERT INTO "avatar_sets" ("kind", "subject_id", "path", "set_at") VALUES ('person', $1, $2, $3)"#,
        vec![number.into(), PICTURE_PATH.into(), 2.into()],
      )
      .await;
  }

  // The number the record gave the agent, and the bot's own rows, which are what they say they are.
  scratch
    .run(
      r#"INSERT INTO "provider_users" ("provider", "user_id", "sender_id") VALUES ($1, $2, $3)"#,
      vec![Road::Record.key().into(), AGENT.into(), AGENT_NUMBER.into()],
    )
    .await;
  row(&scratch, BOT_ROOM, 50, ROAD, 7, SENDER, Some(AGENT), Some("bot-account"), None).await;
  row(&scratch, BOT_ROOM, 51, Road::Record.key(), 7, SENDER, Some(AGENT), None, None).await;

  (scratch, data, standing, chat)
}

async fn agents_held(scratch: &Scratch, room: i64) -> i64 {
  one(
    scratch.db(),
    r#"SELECT count(*) AS "n" FROM "messages" WHERE "chat_id" = $1 AND "agent_name" IS NOT NULL"#,
    vec![room.into()],
  )
  .await
  .unwrap()
  .map(|row| row.try_get::<i64>("", "n").unwrap())
  .unwrap_or(0)
}

async fn worn(scratch: &Scratch, number: i64) -> bool {
  one(
    scratch.db(),
    r#"SELECT 1 AS "one" FROM "avatar_sets" WHERE "kind" = 'person' AND "subject_id" = $1 AND "path" = $2"#,
    vec![number.into(), PICTURE_PATH.into()],
  )
  .await
  .unwrap()
  .is_some()
}

#[tokio::test]
async fn the_pass_lists_the_misfiled_rows_mends_them_and_leaves_the_agents_own() {
  let chat = StandInChat::new(ROAD).filing(
    COPY,
    FilesAnswer::Files(vec![MessageFile {
      id: "0".into(),
      name: "".into(),
      mime: "image/png".into(),
      bytes: png().into(),
      kind: None,
    }]),
  );
  let (scratch, _data, standing, chat) = faulted(chat).await;
  let receiver = &standing.receiver;
  let dry = LineMend {
    dry_run: true,
    fetch_files: true,
  };
  let real = LineMend {
    dry_run: false,
    fetch_files: true,
  };

  // The dry run: the eight fault rows, each with the name it would take, nothing written, no file asked.
  let listed = line_mends::mend(receiver, THROUGH, &dry).await.unwrap();

  assert!(listed.dry_run);
  assert_eq!(listed.rows.len(), 8, "seven record words and the one read in the person's voice");
  assert_eq!(
    listed.rows.iter().map(|row| row.message).collect::<Vec<_>>(),
    [10, 11, 12, 13, 14, 15, 16, 20],
    "the avatar lines, the agent's record sends, the fixed line and the person's healthy rows are not on it"
  );

  for row in &listed.rows {
    assert_eq!(
      (row.agent.as_str(), row.name.as_str()),
      (AGENT, "ahas"),
      "each names the person it belongs to"
    );
    assert!(row.files.is_empty() && row.outcome.is_none(), "a dry run asks no files");
  }

  assert_eq!(agents_held(&scratch, THROUGH).await, 15, "the dry run wrote nothing");
  assert_eq!(chat.asked_files(), Vec::<i64>::new(), "and asked nothing");

  // The mending, files asked with it.
  let mended = line_mends::mend(receiver, THROUGH, &real).await.unwrap();

  assert_eq!(mended.rows.len(), 8);

  let picture = mended
    .rows
    .iter()
    .find(|row| row.message == 16)
    .expect("the picture row was on the list");

  assert_eq!(picture.outcome, Some(FillOutcome::Filled));
  assert_eq!(picture.files.len(), 1);
  assert_eq!(picture.files[0].kind, "image");
  assert_eq!(
    chat.asked_files(),
    vec![COPY],
    "the row was asked by the number its delivery was answered under"
  );

  let kept = rows::message(receiver.db(), THROUGH, 16, Road::Record.key()).await.unwrap().unwrap();

  assert!(kept.image_path.is_some(), "and its picture stands on the row now");

  for message in 10..17 {
    let kept = rows::message(receiver.db(), THROUGH, message, Road::Record.key())
      .await
      .unwrap()
      .unwrap();

    assert_eq!(
      (kept.sender_name.as_str(), kept.sender_id),
      ("ahas", Some(OWNER)),
      "the person's name is back"
    );

    let agent: Option<String> = one(
      receiver.db(),
      r#"SELECT "agent_name" FROM "messages" WHERE "chat_id" = $1 AND "message_id" = $2"#,
      vec![THROUGH.into(), message.into()],
    )
    .await
    .unwrap()
    .and_then(|row| row.try_get("", "agent_name").ok().flatten());

    assert_eq!(agent, None, "and no agent stands on it");
  }

  let voice: Option<String> = one(
    receiver.db(),
    r#"SELECT "voice" FROM "messages" WHERE "chat_id" = $1 AND "message_id" = 20"#,
    vec![THROUGH.into()],
  )
  .await
  .unwrap()
  .and_then(|row| row.try_get("", "voice").ok().flatten());

  assert_eq!(voice.as_deref(), Some("human-reader"), "how the line was read stays on the row");
  assert_eq!(
    agents_held(&scratch, THROUGH).await,
    7,
    "the five avatar lines and the two record sends stand"
  );
  assert!(
    worn(&scratch, OWNER).await,
    "his number still carries the agent's lines there, so it still wears the picture"
  );

  // Asked again, the room holds nothing to take.
  let again = line_mends::mend(receiver, THROUGH, &real).await.unwrap();

  assert!(again.rows.is_empty(), "mending is asked once");

  // The bot's own rows are nobody's fault and stand.
  let untouched = line_mends::mend(receiver, BOT_ROOM, &dry).await.unwrap();

  assert!(untouched.rows.is_empty());
  assert_eq!(agents_held(&scratch, BOT_ROOM).await, 2);

  // The other person: their row mended to the name the web unit holds, and the picture comes off a number that
  // stands as no agent's anywhere.
  let plain = line_mends::mend(receiver, PLAIN, &real).await.unwrap();

  assert_eq!(plain.rows.len(), 1);
  assert_eq!(plain.rows[0].name, "member-name");
  assert_eq!(plain.rows[0].outcome, None, "the road holds no copy of it, so no file is asked");
  assert!(plain.rows[0].unworn, "and the number loses the picture the fault put on it");
  assert!(!worn(&scratch, MEMBER).await, "which comes off the store");
  assert_eq!(agents_held(&scratch, PLAIN).await, 0);
}
