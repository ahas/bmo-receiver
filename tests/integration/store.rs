//! The receiver's database as its migrations make it, from the 1.0.0 baseline, an install from before it taken
//! as it stands, the settings rows, and a statement prepared before a migration moved its table run again on the
//! same pooled connection (`docs/store.md`).

use bmo_receiver::roads::record::next_number;
use bmo_receiver::store::migration::{
  ADDED_BY, ADDED_ROOMS, ANSWER_WATCHES, ANSWERED_SENDER, AVATAR_ROOMS, BASELINE, BEFORE, BRAIN_SIGNALS,
  BRIEFED_ONCE, FEDERATION, FOLDED_ECHOES, GROUP_TALK_DOORS, GROUP_TALK_LINES, GROUP_TALK_ROOMS,
  GROUP_TALKS, HEARD_SPEAKER, HELD_ROOMS, HELD_SINCE_BY_AGENT, INSTRUCTION_ATTEMPTS, INSTRUCTION_LANE,
  INSTRUCTION_TABLES_DROPPED, INSTRUCTION_WHISPER, INSTRUCTION_WHISPER_DROPPED, LINE_WORDS,
  LINE_WORDS_ASKED, LISTINGS, LIVE_PARTS, LIVE_ROWS, MESSAGE_CAPTION, MESSAGE_FILE_STATE, MESSAGE_PLACE,
  MESSAGE_READER, MIXED_LINES, Migrator, NO_ROOM_TONES, NUMBERED_PARTS, PERSON_ACCOUNTS, QUOTED_PASSAGE,
  READ_COUNTS, RECORD_TABLE, RESENDS, ROOM_CONTEXTS_DROPPED, ROOM_GRANTS, ROOM_KEEPING, ROOM_MOVES,
  ROOM_MOVES_BARE, ROOM_PROGRAM_LINKS, ROOM_PROGRAMS, ROOM_SUPERVISORS_OFF, SESSION_NOTES_DROPPED,
  SPOKEN_MENDED_WORDS, SUPERVISOR_PROGRAMS, SUPERVISOR_STANDINGS, TAKEN_BACK_LINES, TALK_REVIEWS,
  TALKS_BY_SUPERVISOR, UNDELIVERED, UNDELIVERED_FILES, UNKEPT_FILES, UNLISTED_ROOMS, VOICE_LINKS,
  WORD_TIMES, migrate,
};
use bmo_receiver::store::{one, settings};
use sea_orm::ConnectionTrait;
use sea_orm_migration::MigratorTrait;

use crate::integration::common::Scratch;
use receiver_policy::roads::ROADS;

// The tables of the schema, the migrator's own record among them.
const SCHEMA_TABLES: &str = "SELECT table_name::text FROM information_schema.tables
  WHERE table_schema = current_schema() ORDER BY table_name";

// Each index no key stands on, by name.
const INDEXES: &str = "SELECT indexname::text FROM pg_indexes
  WHERE schemaname = current_schema() AND indexname NOT LIKE '%_pkey' AND indexname NOT LIKE '%_key'
  ORDER BY indexname";

// Every table of the schema, the migrator's own record among them.
const MADE: [&str; 84] = [
  "account_keeping",
  "added_rooms",
  "agent_avatar_sets",
  "allowed_chats",
  "answer_watches",
  "avatar_rooms",
  "avatar_sets",
  "avatars",
  "bmo_rooms",
  "bmo_session_rooms",
  "brain_signals",
  "chat_listings",
  "chat_notices",
  "chat_reads",
  "chat_titles",
  "collected_items",
  "denied_chats",
  "federation_epochs",
  "federation_events",
  "federation_invites",
  "federation_media",
  "federation_messages",
  "federation_outbox",
  "federation_peers",
  "federation_rooms",
  "group_talk_lines",
  "group_talk_links",
  "group_talk_rooms",
  "group_talks",
  "held_rooms",
  "holidays",
  "instruction_rounds",
  "instructions",
  "live_talk_reviews",
  "live_talk_traces",
  "message_file_asks",
  "message_metadata",
  "message_number_marks",
  "message_reactions",
  "message_read_counts",
  "message_undelivered",
  "messages",
  "muted_members",
  "news_briefs",
  "people_names",
  "people_reads",
  "photo_chats",
  "private_rooms",
  "provider_owner_users",
  "provider_private_rooms",
  "provider_rooms",
  "provider_users",
  "random_draw_rooms",
  "random_draws",
  "reload_pending",
  "reload_sent",
  "room_accounts",
  "room_archives",
  "room_briefs",
  "room_deliveries",
  "room_grants",
  "room_keeping",
  "room_move_messages",
  "room_move_rows",
  "room_moves",
  "room_own_programs",
  "room_program_links",
  "room_providers",
  "room_situations",
  "room_supervisor_programs",
  "room_supervisors",
  "room_supervisors_off",
  "room_windows",
  "run_records",
  "say_relays",
  "seaql_migrations",
  "service_keeping",
  "settings",
  "spoken_line_words",
  "spoken_mended_words",
  "spoken_word_times",
  "supervisor_standings",
  "unlisted_rooms",
  "voice_links",
];

#[tokio::test]
async fn the_migrations_make_every_table_once_and_take_them_down_again() {
  let database = Scratch::blank().await;
  let db = database.db();

  assert_eq!(migrate(db).await.unwrap(), Migrator::migrations().len());
  assert_eq!(database.texts(SCHEMA_TABLES).await, MADE);
  assert_eq!(migrate(db).await.unwrap(), 0, "a migrated database has nothing left to run");
  assert_eq!(database.texts(RECORDED).await, VERSIONS);

  Migrator::down(db, None).await.unwrap();
  assert_eq!(database.texts(SCHEMA_TABLES).await, [RECORD_TABLE]);

  Migrator::up(db, None).await.unwrap();
  assert_eq!(database.texts(SCHEMA_TABLES).await, MADE);
}

// A room added for the user alone is kept denied on the listen list once the mode goes, and one answered as the user
// stays listened to as every added room is; neither keeps a mode (docs/wake.md, 「Who reaches the session」).
#[tokio::test]
async fn a_room_added_record_only_is_denied_once_rooms_carry_no_mode() {
  let database = Scratch::blank().await;
  let db = database.db();
  // Stood on the step before the one that takes the room modes away.
  let before =
    Migrator::migrations().iter().position(|step| step.name() == ROOM_KEEPING).unwrap() as u32 - 1;

  Migrator::up(db, Some(before)).await.unwrap();
  database
    .run(
      r#"INSERT INTO "room_modes" ("chat_id", "mode", "added_at") VALUES (-1, 'record-only', 1), (-2, 'avatar', 1)"#,
      vec![],
    )
    .await;
  database
    .run(r#"INSERT INTO "allowed_chats" ("chat_id") VALUES (-1), (-2)"#, vec![])
    .await;
  migrate(db).await.unwrap();

  assert_eq!(database.texts(r#"SELECT "chat_id"::text FROM "denied_chats""#).await, ["-1"]);
  assert_eq!(database.texts(r#"SELECT "chat_id"::text FROM "allowed_chats""#).await, ["-2"]);
  assert_eq!(
    database
      .texts(r#"SELECT "chat_id"::text FROM "added_rooms" ORDER BY "added_rooms"."chat_id""#)
      .await,
    ["-2", "-1"]
  );
}

// A room starts with its avatar switch on only where the record shows an agent speaking there in a person's own
// account and never in one of the service's own (docs/receiver.md, 「A room's avatar switch」).
#[tokio::test]
async fn a_room_starts_with_its_avatar_switch_on_only_where_agents_spoke_in_a_persons_account_alone() {
  let database = Scratch::blank().await;
  let db = database.db();
  let before =
    Migrator::migrations().iter().position(|step| step.name() == AVATAR_ROOMS).unwrap() as u32 - 1;

  Migrator::up(db, Some(before)).await.unwrap();
  database
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_name", "sent_at", "text", "agent_name", "voice")
         VALUES (-1, 1, 'a', 1, 't', 'agent-a', 'human-avatar'),
                (-1, 2, 'a', 1, 't', 'agent-a', 'human-avatar'),
                (-2, 1, 'a', 1, 't', 'agent-a', 'human-avatar'),
                (-2, 2, 'a', 1, 't', 'agent-a', 'bot-account'),
                (-3, 1, 'a', 1, 't', 'agent-a', NULL),
                (-4, 1, 'a', 1, 't', NULL, 'human-avatar')"#,
      vec![],
    )
    .await;
  migrate(db).await.unwrap();

  assert_eq!(
    database
      .texts(r#"SELECT "chat_id"::text || ' ' || "avatar"::text FROM "avatar_rooms""#)
      .await,
    ["-1 true"]
  );
}

// The record of where supervisors stand starts from the lines they last said in an account of their own or of the
// service's, so one that last spoke in a person's account is not taken to have stood there (docs/wake.md, 「Who
// reaches the session」).
#[tokio::test]
async fn a_supervisor_stands_where_its_newest_line_went_out_in_an_account_of_its_own() {
  let database = Scratch::blank().await;
  let db = database.db();
  let before = Migrator::migrations()
    .iter()
    .position(|step| step.name() == SUPERVISOR_STANDINGS)
    .unwrap() as u32
    - 1;

  Migrator::up(db, Some(before)).await.unwrap();
  database
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_name", "sent_at", "text", "via", "agent_name", "voice")
         VALUES (-1, 1, 'a', 1, 't', 'road-a', 'agent-a', 'human-avatar'),
                (-1, 2, 'a', 2, 't', 'road-a', 'agent-a', 'own-account'),
                (-2, 1, 'a', 1, 't', 'road-a', 'agent-a', 'bot-account'),
                (-2, 2, 'a', 2, 't', 'road-a', 'agent-a', 'human-avatar'),
                (-3, 1, 'a', 1, 't', 'road-a', NULL, 'bot-account')"#,
      vec![],
    )
    .await;
  migrate(db).await.unwrap();

  assert_eq!(
    database
      .texts(r#"SELECT "chat_id"::text || ' ' || "stood_at"::text FROM "supervisor_standings""#)
      .await,
    ["-1 2"]
  );
}

// A line the record keeps and its send's copy kept beside it stand as one where the line was said from 2026-12-23
// 16:39 KST on (docs/receiver.md, 「A room's chat providers」).
#[tokio::test]
async fn the_lines_their_own_copies_doubled_since_the_fault_began_stand_once() {
  let database = Scratch::blank().await;
  let db = database.db();
  let before =
    Migrator::migrations().iter().position(|step| step.name() == FOLDED_ECHOES).unwrap() as u32 - 1;

  Migrator::up(db, Some(before)).await.unwrap();
  // Room -1: a pair inside the window, a reply to its copy and the read mark on it. Room -2: a pair before the
  // window. Room -3: the same words really sent twice.
  database
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_name", "sent_at", "text", "via", "reply_to_message_id")
         VALUES (-1, -1, 'a', 1798011540000, 't', 'record', NULL), (-1, 11, 'a', 1798011540001, 't', 'road-a', NULL),
                (-1, 12, 'b', 1798011540002, 'r', 'road-a', 11),
                (-2, -1, 'a', 1798011539999, 't', 'record', NULL), (-2, 21, 'a', 1798011540001, 't', 'road-a', NULL),
                (-3, -1, 'a', 1798011540000, 't', 'record', NULL), (-3, -2, 'a', 1798011540001, 't', 'record', NULL)"#,
      vec![],
    )
    .await;
  database
    .run(
      r#"INSERT INTO "room_deliveries" ("chat_id", "message_id", "provider", "provider_message_id", "delivered_at")
         VALUES (-1, -1, 'road-a', 11, 1), (-2, -1, 'road-a', 21, 1), (-3, -1, 'road-a', 31, 1),
                (-3, -2, 'road-a', 32, 1)"#,
      vec![],
    )
    .await;
  database
    .run(
      r#"INSERT INTO "chat_reads" ("chat_id", "last_read_message_id") VALUES (-1, 11)"#,
      vec![],
    )
    .await;
  migrate(db).await.unwrap();

  assert_eq!(
    database
      .texts(
        r#"SELECT "chat_id"::text || ' ' || "message_id"::text || ' ' || COALESCE("reply_to_message_id"::text, '-')
           FROM "messages" ORDER BY "messages"."chat_id" DESC, "rowid""#
      )
      .await,
    ["-1 -1 -", "-1 12 -1", "-2 -1 -", "-2 21 -", "-3 -1 -", "-3 -2 -"]
  );
  assert_eq!(database.texts(r#"SELECT "last_read_message_id"::text FROM "chat_reads""#).await, ["-1"]);
}

// Each agent keeps one moment of its briefing, the latest of its rooms' and its own, and no other setting moves.
#[tokio::test]
async fn the_briefing_moments_kept_by_room_fold_into_the_agents_one() {
  let database = Scratch::blank().await;
  let db = database.db();
  let before =
    Migrator::migrations().iter().position(|step| step.name() == BRIEFED_ONCE).unwrap() as u32 - 1;

  Migrator::up(db, Some(before)).await.unwrap();

  for (key, value) in [
    ("agent-a_briefed_at:7", "900"),
    ("agent-a_briefed_at:-8", "1000"),
    ("agent-b_briefed_at", "3000"),
    ("agent-b_briefed_at:7", "2000"),
    ("agent-c_briefed_at", "400"),
    ("agent-axbriefedxat:7", "5"),
  ] {
    settings::set(db, key, value).await.unwrap();
  }

  migrate(db).await.unwrap();

  assert_eq!(
    database
      .texts(r#"SELECT "key" || ' ' || "value" FROM "settings" WHERE "key" LIKE 'agent-%' ORDER BY "key""#)
      .await,
    [
      "agent-a_briefed_at 1000",
      "agent-axbriefedxat:7 5",
      "agent-b_briefed_at 3000",
      "agent-c_briefed_at 400"
    ]
  );
}

#[tokio::test]
async fn a_send_from_before_its_files_were_kept_says_they_cannot_arrive() {
  let database = Scratch::blank().await;
  let db = database.db();
  let before =
    Migrator::migrations().iter().position(|step| step.name() == UNKEPT_FILES).unwrap() as u32 - 1;
  let marked = format!("{} words", ROADS.marks.voice);
  let bare = ROADS.marks.picture.as_str();
  let since = 1_794_191_359_000_i64;

  Migrator::up(db, Some(before)).await.unwrap();
  // Lines 1 and 7 are the ones to say so: an agent's, and a person's bare head on the record. 2 is from after, 3
  // holds its file, 4 is a person's on a chat service, 5 was heard, 6 opens with no placeholder, and 8 is a
  // person's words on the record that open with one.
  database
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_name", "sent_at", "text", "via", "agent_name", "voice_state")
         VALUES (-1, 1, 'a', $2 - 1, $1, 'road-a', 'agent-a', NULL), (-1, 2, 'a', $2, $1, 'record', 'agent-a', NULL),
                (-1, 3, 'a', 1, $1, 'record', 'agent-a', NULL), (-1, 4, 'b', 1, $3, 'road-a', NULL, NULL),
                (-1, 5, 'a', 1, $1, 'record', 'agent-a', 'heard'),
                (-1, 6, 'a', 1, 'words', 'record', 'agent-a', NULL),
                (-1, 7, 'b', 1, $3 || chr(10), 'record', NULL, NULL), (-1, 8, 'b', 1, $1, 'record', NULL, NULL)"#,
      vec![marked.into(), since.into(), bare.into()],
    )
    .await;
  database
    .run(
      r#"INSERT INTO "collected_items" ("chat_id", "message_id", "sender_name", "kind", "source", "collected_at")
         VALUES (-1, 3, 'a', 'audio', 'file', 1)"#,
      vec![],
    )
    .await;
  migrate(db).await.unwrap();

  assert_eq!(
    database
      .texts(
        r#"SELECT "message_id"::text FROM "messages" WHERE "file_state" = 'failed' ORDER BY "message_id""#
      )
      .await,
    ["1", "7"]
  );
}

// A line taken back before its mark was kept is marked by the talk's trace of it, or, from before the traces, by
// what it looks like; every other deleted line stands as it was.
#[tokio::test]
async fn the_lines_taken_back_before_the_mark_are_marked() {
  let database = Scratch::blank().await;
  let db = database.db();
  let before =
    Migrator::migrations().iter().position(|step| step.name() == TAKEN_BACK_LINES).unwrap() as u32;

  Migrator::up(db, Some(before)).await.unwrap();
  // Room -1 heard parts at 100_000 and 200_000, and the first review opened at 205_000. Lines 2 and 3 are the ones
  // to mark: 2 by its look, 3 by its trace. 4 is too late after the part, 5 had its words cleared, 6 is a person's,
  // 7 is from a chat service, 8 was deleted after the first review with no trace, 9 has a trace and is not
  // deleted. Room -2 heard no part.
  database
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_name", "sent_at", "text", "via", "agent_name", "kind", "deleted_at")
         VALUES (-1, 1, 'b', 100000, 'a question', 'record', NULL, 'live', NULL),
                (-1, 2, 'a', 101000, 'words', 'record', 'agent-a', NULL, 130000),
                (-1, 3, 'a', 101000, 'words', 'record', 'agent-a', NULL, 900000),
                (-1, 4, 'a', 101000, 'words', 'record', 'agent-a', NULL, 130001),
                (-1, 5, 'a', 101000, '', 'record', 'agent-a', NULL, 110000),
                (-1, 6, 'b', 101000, 'words', 'record', NULL, NULL, 110000),
                (-1, 7, 'a', 101000, 'words', 'road-a', 'agent-a', NULL, 110000),
                (-1, 8, 'a', 201000, 'words', 'record', 'agent-a', NULL, 210000),
                (-1, 10, 'b', 200000, 'a question', 'record', NULL, 'live', NULL),
                (-1, 9, 'a', 101000, 'words', 'record', 'agent-a', NULL, NULL),
                (-2, 1, 'a', 101000, 'words', 'record', 'agent-a', NULL, 110000)"#,
      vec![],
    )
    .await;
  database
    .run(
      r#"INSERT INTO "live_talk_traces" ("chat_id", "talk", "message_id", "kind", "code", "detail", "at")
         VALUES (-1, 'a-talk', 3, 'taken-back', 'outdated', '{}', 900000),
                (-1, 'a-talk', 9, 'taken-back', 'outdated', '{}', 900000)"#,
      vec![],
    )
    .await;

  database
    .run(
      r#"INSERT INTO "live_talk_reviews" ("talk", "chat_id", "agent", "account", "opened_at")
         VALUES ('a-talk', -1, 'agent-a', 1, 205000)"#,
      vec![],
    )
    .await;
  migrate(db).await.unwrap();

  assert_eq!(
    database
      .texts(
        r#"SELECT "chat_id"::text || ' ' || "message_id"::text FROM "messages"
           WHERE "kind" = 'live-taken-back' ORDER BY "chat_id", "message_id""#
      )
      .await,
    ["-1 2", "-1 3"]
  );
}

// A database as it stood before the mixed lines were told apart, holding these rows.
async fn before_the_mixed_lines(rows: &[&str]) -> Scratch {
  let database = Scratch::blank().await;
  let before = Migrator::migrations().iter().position(|step| step.name() == MIXED_LINES).unwrap() as u32;

  Migrator::up(database.db(), Some(before)).await.unwrap();
  for sql in rows {
    database.run(sql, vec![]).await;
  }
  database
}

// A store with no line to tell apart: an agent's line taken back, one from before the talks kept how they were
// said, and a taken back line with a part's sound but no other part of its talk.
#[tokio::test]
async fn a_store_with_no_mixed_line_comes_out_as_it_was() {
  let database = before_the_mixed_lines(&[
    r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via", "agent_name", "kind", "deleted_at", "voice_state", "live")
       VALUES (-1, -1, 9, 'a', 1000, 'words', 'record', 'agent-a', 'live-taken-back', 2000, NULL, NULL),
              (-1, -2, 9, 'a', 1000, 'words', 'record', 'agent-a', 'live', NULL, NULL, NULL),
              (-2, -1, 9, 'a', 1000, 'words', 'record', 'agent-a', 'live-taken-back', 2000, 'heard', '{"talk":"a-talk"}')"#,
    r#"INSERT INTO "message_number_marks" ("chat_id", "lowest") VALUES (-1, -7)"#,
  ])
  .await;
  let held = r#"SELECT to_jsonb(m)::text FROM "messages" m
    UNION ALL SELECT to_jsonb(k)::text FROM "message_number_marks" k ORDER BY 1"#;
  let stood = database.texts(held).await;

  migrate(database.db()).await.unwrap();

  assert_eq!(database.texts(held).await, stood);
}

// In room -1 the mixed line follows another part; in room -2 it is its talk's first, has no number of the
// hearing's, and its room has given numbers lower than any it holds.
#[tokio::test]
async fn a_line_holding_a_persons_words_and_an_agents_is_told_apart() {
  let database = before_the_mixed_lines(&[
    r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "transcript", "via", "kind", "live")
       VALUES (-1, -1, 5, 'b', 90000, 'a mark', 'first words', 'record', 'live', '{"talk":"a-talk","endedAt":100000,"id":1}'),
              (-2, -2, 6, 'c', 210000, 'a mark', 'later words', 'record', 'live', '{"talk":"b-talk","endedAt":220000,"id":3}')"#,
    r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "transcript", "voice_seconds", "voice_state", "via", "agent_name", "voice", "kind", "deleted_at", "round", "answered_sender", "answer_seconds", "reply_to_message_id", "live")
       VALUES (-1, -2, 9, 'a', 150000, 'agent words', 'person words', 2.0, 'heard', 'record', 'agent-a', 'a-voice', 'live-taken-back', 160000, 'r', 5, 1, -1, '{"talk":"a-talk","afterMs":3000,"endedAt":110000,"id":2}'),
              (-2, -1, 9, 'a', 250000, 'agent words', 'person words', 1.5, 'heard', 'record', 'agent-a', 'a-voice', 'live-taken-back', 260000, 'r', 6, 1, NULL, '{"talk":"b-talk","endedAt":200000}')"#,
    r#"INSERT INTO "message_number_marks" ("chat_id", "lowest") VALUES (-2, -5)"#,
    r#"INSERT INTO "collected_items" ("chat_id", "message_id", "sender_name", "kind", "source", "stored_path", "collected_at")
       VALUES (-1, -2, 'b', 'audio', 'file', 'part.wav', 1), (-1, -2, 'a', 'audio', 'file', 'voice.ogg', 1)"#,
    r#"INSERT INTO "live_talk_traces" ("chat_id", "talk", "message_id", "kind", "code", "detail", "at")
       VALUES (-1, 'a-talk', -2, 'voice', 'x', '{}', 1), (-1, 'a-talk', -2, 'taken-back', 'x', '{}', 1),
              (-1, 'a-talk', -2, 'other', 'x', '{}', 1)"#,
  ])
  .await;
  let db = database.db();

  migrate(db).await.unwrap();

  let lines = database
    .texts(
      r#"SELECT concat_ws('|', "chat_id", "message_id", "kind", "sender_id", "sender_name", "text", "sent_at",
                          "transcript", "voice_state", "agent_name", "voice", "deleted_at", "round",
                          "answered_sender", "answer_seconds", "reply_to_message_id", "live"::jsonb ->> 'endedAt')
         FROM "messages" WHERE "message_id" IN (-1, -2, -3, -6) AND ("chat_id", "message_id") NOT IN ((-1, -1), (-2, -2))
         ORDER BY "chat_id" DESC, "message_id" DESC"#,
    )
    .await;
  assert_eq!(
    lines,
    [
      "-1|-2|live|5|b|a mark|103000|person words|heard|110000",
      "-1|-3|live-taken-back|9|a|agent words|150000|agent-a|a-voice|160000|r|5|1|-1",
      "-2|-1|live|6|c|a mark|198500|person words|heard|200000",
      "-2|-6|live-taken-back|9|a|agent words|250000|agent-a|a-voice|260000|r|6|1",
    ]
  );
  assert_eq!(
    database
      .texts(r#"SELECT ("live"::jsonb ->> 'id' = (-"rowid")::text)::text FROM "messages" WHERE "chat_id" = -2 AND "message_id" = -1"#)
      .await,
    ["true"]
  );
  assert_eq!(
    database
      .texts(r#"SELECT "message_id" || '|' || "stored_path" FROM "collected_items" ORDER BY "stored_path""#)
      .await,
    ["-2|part.wav", "-3|voice.ogg"]
  );
  assert_eq!(
    database
      .texts(r#"SELECT "kind" || '|' || "message_id" FROM "live_talk_traces" ORDER BY "id""#)
      .await,
    ["voice|-3", "taken-back|-3", "other|-2"]
  );
  assert!(next_number(db, -1).await.unwrap() < -3);
  assert!(next_number(db, -2).await.unwrap() < -6);
}

// The flag whether a quiet instruction was one the room heard nothing of goes; the rows stand, a row written under
// the flag included, and is read as an ordinary instruction (docs/bmo-window.md, 「Quiet instruction」).
#[tokio::test]
async fn a_row_written_under_the_dropped_flag_keeps_its_number_and_words_and_loses_only_the_flag() {
  let database = Scratch::blank().await;
  let db = database.db();
  let before = Migrator::migrations()
    .iter()
    .position(|step| step.name() == INSTRUCTION_WHISPER_DROPPED)
    .unwrap() as u32
    - 1;

  Migrator::up(db, Some(before)).await.unwrap();
  database
    .run(
      r#"INSERT INTO "instructions" ("agent", "chat_id", "text", "created_at", "whisper")
         VALUES ('agent-a', -5, 'a standing order', 1, true)"#,
      vec![],
    )
    .await;
  migrate(db).await.unwrap();

  assert_eq!(
    database.texts(r#"SELECT "id"::text || '|' || "text" FROM "instructions""#).await,
    ["1|a standing order"]
  );
  assert_eq!(
    database
      .texts(
        r#"SELECT COUNT(*)::text FROM information_schema.columns
           WHERE "table_name" = 'instructions' AND "column_name" = 'whisper'"#
      )
      .await,
    ["0"]
  );
}

const VERSIONS: [&str; 59] = [
  BASELINE,
  ROOM_GRANTS,
  NO_ROOM_TONES,
  ROOM_SUPERVISORS_OFF,
  ADDED_ROOMS,
  ROOM_KEEPING,
  MESSAGE_READER,
  PERSON_ACCOUNTS,
  ROOM_MOVES,
  UNDELIVERED,
  ROOM_MOVES_BARE,
  LISTINGS,
  UNDELIVERED_FILES,
  ROOM_PROGRAMS,
  READ_COUNTS,
  ADDED_BY,
  UNLISTED_ROOMS,
  AVATAR_ROOMS,
  QUOTED_PASSAGE,
  INSTRUCTION_WHISPER,
  ROOM_CONTEXTS_DROPPED,
  INSTRUCTION_TABLES_DROPPED,
  SESSION_NOTES_DROPPED,
  MESSAGE_CAPTION,
  MESSAGE_FILE_STATE,
  MESSAGE_PLACE,
  INSTRUCTION_ATTEMPTS,
  INSTRUCTION_WHISPER_DROPPED,
  HEARD_SPEAKER,
  VOICE_LINKS,
  HELD_ROOMS,
  FEDERATION,
  ANSWER_WATCHES,
  RESENDS,
  LIVE_PARTS,
  FOLDED_ECHOES,
  UNKEPT_FILES,
  INSTRUCTION_LANE,
  SUPERVISOR_PROGRAMS,
  BRIEFED_ONCE,
  BRAIN_SIGNALS,
  ROOM_PROGRAM_LINKS,
  TALK_REVIEWS,
  LIVE_ROWS,
  WORD_TIMES,
  TAKEN_BACK_LINES,
  LINE_WORDS,
  ANSWERED_SENDER,
  LINE_WORDS_ASKED,
  NUMBERED_PARTS,
  MIXED_LINES,
  TALKS_BY_SUPERVISOR,
  GROUP_TALKS,
  GROUP_TALK_LINES,
  GROUP_TALK_DOORS,
  GROUP_TALK_ROOMS,
  SUPERVISOR_STANDINGS,
  SPOKEN_MENDED_WORDS,
  HELD_SINCE_BY_AGENT,
];

const RECORDED: &str = r#"SELECT "version" FROM "seaql_migrations" ORDER BY "version""#;

// Every column and index of the schema but the record's, in one line.
const SHAPE: &str = "SELECT COALESCE((SELECT string_agg(table_name || '.' || column_name || ' ' || data_type || ' ' || \
   is_nullable || ' ' || COALESCE(column_default, ''), ', ' ORDER BY table_name, ordinal_position) \
   FROM information_schema.columns WHERE table_schema = current_schema() AND table_name <> 'seaql_migrations'), '') \
   || ' / ' || COALESCE((SELECT string_agg(indexname || ' ' || replace(indexdef, current_schema() || '.', ''), ', ' \
   ORDER BY indexname) FROM pg_indexes WHERE schemaname = current_schema() AND tablename <> 'seaql_migrations'), '')";

// A blank schema holding the baseline's tables and a setting, recorded as an install from before 1.0.0 that ran
// the first `through` migrations of its last release.
async fn installed(through: usize) -> Scratch {
  let database = Scratch::blank().await;
  database
    .db()
    .execute_unprepared(include_str!("../../src/store/migration/baseline.sql"))
    .await
    .unwrap();
  database
    .run(
      r#"CREATE TABLE "seaql_migrations" ("version" varchar PRIMARY KEY, "applied_at" bigint NOT NULL)"#,
      vec![],
    )
    .await;
  for version in &BEFORE[..through] {
    database
      .run(
        r#"INSERT INTO "seaql_migrations" ("version", "applied_at") VALUES ($1, 1)"#,
        vec![(*version).into()],
      )
      .await;
  }
  settings::set(database.db(), "photos_look", "on").await.unwrap();
  database
}

#[tokio::test]
async fn an_install_at_the_last_release_before_the_baseline_only_has_its_record_rewritten() {
  let database = installed(BEFORE.len()).await;
  let db = database.db();

  // A schema laid down whole and a blank migrate to the same shape, migrations after the baseline included.
  let full = Scratch::blank().await;
  migrate(full.db()).await.unwrap();

  // Adoption rewrites the record to the baseline, then the migrations after it run on the standing schema.
  assert_eq!(migrate(db).await.unwrap(), 58);
  assert_eq!(database.texts(RECORDED).await, VERSIONS);
  assert_eq!(database.texts(SHAPE).await, full.texts(SHAPE).await);
  assert_eq!(database.texts(r#"SELECT "value" FROM "settings""#).await, ["on"]);

  // A second start finds every migration recorded and changes nothing.
  assert_eq!(migrate(db).await.unwrap(), 0);
  assert_eq!(database.texts(RECORDED).await, VERSIONS);
}

#[tokio::test]
async fn a_blank_schema_gets_the_baseline_as_it_is_laid_down_whole() {
  let migrated = Scratch::blank().await;
  migrate(migrated.db()).await.unwrap();
  let laid = Scratch::blank().await;
  for sql in [
    include_str!("../../src/store/migration/baseline.sql"),
    include_str!("../../src/store/migration/room_grants.sql"),
    include_str!("../../src/store/migration/no_room_tones.sql"),
    include_str!("../../src/store/migration/room_supervisors_off.sql"),
    include_str!("../../src/store/migration/added_rooms.sql"),
    include_str!("../../src/store/migration/room_keeping.sql"),
    include_str!("../../src/store/migration/message_reader.sql"),
    include_str!("../../src/store/migration/person_accounts.sql"),
    include_str!("../../src/store/migration/room_moves.sql"),
    include_str!("../../src/store/migration/undelivered.sql"),
    include_str!("../../src/store/migration/room_moves_bare.sql"),
    include_str!("../../src/store/migration/listings.sql"),
    include_str!("../../src/store/migration/undelivered_files.sql"),
    include_str!("../../src/store/migration/room_programs.sql"),
    include_str!("../../src/store/migration/read_counts.sql"),
    include_str!("../../src/store/migration/added_by.sql"),
    include_str!("../../src/store/migration/unlisted_rooms.sql"),
    include_str!("../../src/store/migration/avatar_rooms.sql"),
    include_str!("../../src/store/migration/quoted_passage.sql"),
    include_str!("../../src/store/migration/instruction_whisper.sql"),
    include_str!("../../src/store/migration/room_contexts_dropped.sql"),
    include_str!("../../src/store/migration/instruction_tables_dropped.sql"),
    include_str!("../../src/store/migration/session_notes_dropped.sql"),
    include_str!("../../src/store/migration/message_caption.sql"),
    include_str!("../../src/store/migration/message_file_state.sql"),
    include_str!("../../src/store/migration/message_place.sql"),
    include_str!("../../src/store/migration/instruction_attempts.sql"),
    include_str!("../../src/store/migration/instruction_whisper_dropped.sql"),
    include_str!("../../src/store/migration/heard_speaker.sql"),
    include_str!("../../src/store/migration/voice_links.sql"),
    include_str!("../../src/store/migration/held_rooms.sql"),
    include_str!("../../src/store/migration/federation.sql"),
    include_str!("../../src/store/migration/answer_watches.sql"),
    include_str!("../../src/store/migration/resends.sql"),
    include_str!("../../src/store/migration/live_parts.sql"),
    include_str!("../../src/store/migration/instruction_lane.sql"),
    include_str!("../../src/store/migration/supervisor_programs.sql"),
    include_str!("../../src/store/migration/brain_signals.sql"),
    include_str!("../../src/store/migration/room_program_links.sql"),
    include_str!("../../src/store/migration/talk_reviews.sql"),
    include_str!("../../src/store/migration/live_rows.sql"),
    include_str!("../../src/store/migration/word_times.sql"),
    include_str!("../../src/store/migration/line_words.sql"),
    include_str!("../../src/store/migration/answered_sender.sql"),
    include_str!("../../src/store/migration/line_words_asked.sql"),
    include_str!("../../src/store/migration/group_talks.sql"),
    include_str!("../../src/store/migration/group_talk_lines.sql"),
    include_str!("../../src/store/migration/group_talk_doors.sql"),
    include_str!("../../src/store/migration/group_talk_rooms.sql"),
    include_str!("../../src/store/migration/supervisor_standings.sql"),
    include_str!("../../src/store/migration/spoken_mended_words.sql"),
  ] {
    laid.db().execute_unprepared(sql).await.unwrap();
  }

  assert_eq!(migrated.texts(SHAPE).await, laid.texts(SHAPE).await);
}

#[tokio::test]
async fn the_tables_carry_their_indexes_and_an_instruction_names_its_agent() {
  let database = Scratch::new().await;

  assert_eq!(
    database.texts(INDEXES).await,
    [
      "answer_watches_room",
      "group_talks_open",
      "instruction_rounds_room",
      "instruction_rounds_round",
      "instruction_rounds_session",
      "instructions_kind",
      "instructions_pending",
      "instructions_round",
      "instructions_run",
      "live_talk_traces_talk",
      "messages_by_number_and_moment",
      "messages_line",
      "messages_live",
      "messages_live_room",
      "messages_reader",
      "messages_round",
      "messages_sender",
      "messages_sender_latest",
      "messages_via",
      "private_rooms_account",
      "random_draws_chat",
      "room_accounts_account",
      "room_deliveries_copy",
      "room_deliveries_message",
      "room_grants_account",
      "room_move_rows_by_room",
      "room_program_links_home",
      "run_records_run",
      "say_relays_asker",
      "say_relays_chat",
    ]
  );

  let defaults = database
    .texts(
      "SELECT column_name || ' ' || is_nullable || ' ' || COALESCE(column_default, 'none')
         FROM information_schema.columns
        WHERE table_schema = current_schema() AND table_name = 'instructions'
          AND column_name IN ('agent', 'sort', 'summary', 'round', 'run_id')
        ORDER BY column_name",
    )
    .await;

  assert_eq!(
    defaults,
    [
      "agent NO none",
      "round YES none",
      "run_id YES none",
      "sort YES none",
      "summary YES none"
    ]
  );

  database
    .run(
      r#"INSERT INTO "instructions" ("chat_id", "text", "created_at", "agent") VALUES (-7, 'said', 1, 'agent-a')"#,
      vec![],
    )
    .await;

  let row = one(database.db(), r#"SELECT "rowid", "events", "rides" FROM "instructions""#, vec![])
    .await
    .unwrap()
    .unwrap();

  assert_eq!(row.try_get::<i64>("", "rowid").unwrap(), 1);
  assert_eq!(row.try_get::<String>("", "events").unwrap(), "");
  assert_eq!(row.try_get::<i64>("", "rides").unwrap(), 0);
}

// The indexes on `messages`, each as the database states it.
const MESSAGE_INDEXES: &str = "SELECT indexname::text || ': ' || indexdef FROM pg_indexes
  WHERE schemaname = current_schema() AND tablename = 'messages' AND indexname NOT LIKE '%_pkey'
  AND indexname NOT LIKE '%_key'
  ORDER BY indexname";

#[tokio::test]
async fn a_rooms_line_is_indexed_by_time_and_its_roads_by_the_messages_that_name_one() {
  let database = Scratch::new().await;
  let stated = |indexes: Vec<String>| -> Vec<String> {
    indexes
      .iter()
      .map(|index| {
        let (name, definition) = index.split_once(": ").unwrap();
        let columns = definition.split_once(" USING btree ").unwrap().1;

        format!("{name} {columns}")
      })
      .collect()
  };

  assert_eq!(
    stated(database.texts(MESSAGE_INDEXES).await),
    [
      "messages_by_number_and_moment (message_id, sent_at)",
      "messages_line (chat_id, sent_at, rowid)",
      "messages_live (chat_id, kind, (((live)::jsonb ->> 'talk'::text)), rowid) WHERE (live IS NOT NULL)",
      "messages_live_room (chat_id, kind, rowid) WHERE (live IS NOT NULL)",
      "messages_reader (reader_account, via, chat_id)",
      "messages_round (chat_id, round)",
      "messages_sender (sender_id, chat_id)",
      "messages_sender_latest (chat_id, sender_id, sent_at)",
      "messages_via (chat_id, via, rowid) WHERE (via IS NOT NULL)",
    ]
  );
}

#[tokio::test]
async fn a_setting_is_set_read_taken_and_forgotten() {
  let database = Scratch::new().await;
  let db = database.db();

  assert_eq!(settings::get(db, "mode").await.unwrap(), None);

  settings::set(db, "mode", "owner_only").await.unwrap();
  settings::set(db, "mode", "everyone").await.unwrap();
  assert_eq!(settings::get(db, "mode").await.unwrap().as_deref(), Some("everyone"));

  assert_eq!(settings::take(db, "mode").await.unwrap().as_deref(), Some("everyone"));
  assert_eq!(settings::take(db, "mode").await.unwrap(), None);

  settings::set(db, "photos_look", "on").await.unwrap();
  settings::forget(db, "photos_look").await.unwrap();
  assert_eq!(settings::get(db, "photos_look").await.unwrap(), None);
}

// A part kept before the hearing numbered them is named by its row's number, made negative.
#[tokio::test]
async fn the_parts_kept_without_a_number_are_numbered() {
  let database = Scratch::blank().await;
  let db = database.db();
  let before = Migrator::migrations().iter().position(|step| step.name() == NUMBERED_PARTS).unwrap() as u32;

  Migrator::up(db, Some(before)).await.unwrap();
  database
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_name", "sent_at", "text", "via", "kind", "live")
         VALUES (-1, 1, 'b', 1, 'words', 'record', 'live', '{"talk":"a-talk"}'),
                (-1, 2, 'b', 1, 'words', 'record', 'live', '{"talk":"a-talk","id":7}'),
                (-1, 3, 'b', 1, 'words', 'record', 'live', '{"talk":""}'),
                (-1, 4, 'b', 1, 'words', 'record', 'live-sound', '{"talk":"a-talk"}')"#,
      vec![],
    )
    .await;
  migrate(db).await.unwrap();

  assert_eq!(
    database
      .texts(
        r#"SELECT COALESCE(CASE WHEN ("live"::jsonb ->> 'id')::bigint = -"rowid" THEN 'row' ELSE "live"::jsonb ->> 'id' END, 'none')
           FROM "messages" ORDER BY "message_id""#
      )
      .await,
    ["row", "7", "none", "none"]
  );
}

// The one moment a rest held words from stands for every agent a room was recorded as kept from
// (docs/store.md, 「The settings」).
#[tokio::test]
async fn the_moment_words_were_held_moves_to_every_agent_a_room_records() {
  let database = Scratch::blank().await;
  let db = database.db();
  let before = Migrator::migrations()
    .iter()
    .position(|step| step.name() == HELD_SINCE_BY_AGENT)
    .unwrap() as u32;

  Migrator::up(db, Some(before)).await.unwrap();
  database
    .run(
      r#"INSERT INTO "settings" ("key", "value")
         VALUES ('rest_held_since', '1700'), ('rest_room:-1:agent-a', '{}'), ('rest_room:-2:agent-a', '{}'),
                ('rest_room:-2:agent-b', '{}')"#,
      vec![],
    )
    .await;
  migrate(db).await.unwrap();

  assert_eq!(
    database
      .texts(
        r#"SELECT "key" || '=' || "value" FROM "settings" WHERE "key" LIKE 'rest\_held%' ORDER BY "key""#
      )
      .await,
    ["rest_held_since:agent-a=1700", "rest_held_since:agent-b=1700"]
  );
}
