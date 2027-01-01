//! The receiver's migrations, from the 1.0.0 baseline, run by SeaORM's migrator in the order the list below
//! names them, which keeps the ones it ran in its own table beside the receiver's (`docs/store.md`, 「The
//! database」).

use bmo_app_store::adopt;
use sea_orm_migration::prelude::*;
use sea_orm_migration::sea_orm::DatabaseConnection;

pub mod m20261124_000060_baseline;
pub mod m20261125_000061_room_grants;
pub mod m20261127_000062_no_room_tones;
pub mod m20261128_000063_room_supervisors_off;
pub mod m20261201_000064_added_rooms;
pub mod m20261201_000065_room_keeping;
pub mod m20261201_000066_message_reader;
pub mod m20261201_000067_person_accounts;
pub mod m20261202_000068_room_moves;
pub mod m20261202_000069_undelivered;
pub mod m20261202_000070_room_moves_bare;
pub mod m20261202_000071_listings;
pub mod m20261202_000072_undelivered_files;
pub mod m20261204_000073_room_programs;
pub mod m20261207_000074_read_counts;
pub mod m20261208_000075_added_by;
pub mod m20261208_000076_unlisted_rooms;
pub mod m20261209_000077_avatar_rooms;
pub mod m20261211_000078_quoted_passage;
pub mod m20261211_000079_instruction_whisper;
pub mod m20261211_000080_room_contexts_dropped;
pub mod m20261211_000081_instruction_tables_dropped;
pub mod m20261211_000082_session_notes_dropped;
pub mod m20261214_000083_message_caption;
pub mod m20261214_000084_message_file_state;
pub mod m20261215_000085_message_place;
pub mod m20261217_000086_instruction_attempts;
pub mod m20261217_000087_instruction_whisper_dropped;
pub mod m20261218_000088_heard_speaker;
pub mod m20261221_000089_voice_links;
pub mod m20261221_000090_held_rooms;
pub mod m20261221_000091_federation;
pub mod m20261221_000092_answer_watches;
pub mod m20261222_000093_resends;
pub mod m20261223_000094_live_parts;
mod m20261223_000095_folded_echoes;
mod m20261223_000096_unkept_files;
mod m20261224_000097_instruction_lane;
mod m20261224_000098_supervisor_programs;
mod m20261224_000099_briefed_once;
pub mod m20261224_000100_brain_signals;
mod m20261225_000101_room_program_links;
mod m20261227_000102_talk_reviews;
mod m20261228_000103_live_rows;
mod m20261228_000104_word_times;
mod m20261228_000105_taken_back_lines;
mod m20261229_000106_line_words;
mod m20261229_000107_answered_sender;
mod m20261229_000108_line_words_asked;
mod m20261229_000109_numbered_parts;
mod m20261230_000110_mixed_lines;
mod m20261231_000111_talks_by_supervisor;
mod m20261231_000112_group_talks;
mod m20261231_000113_group_talk_lines;
mod m20261231_000114_group_talk_doors;
mod m20261231_000115_group_talk_rooms;
mod m20261231_000116_supervisor_standings;
mod m20261231_000117_spoken_mended_words;
mod m20270101_000118_held_since_by_agent;

/// The table the migrator keeps its record in, which is no part of the receiver's shape.
pub const RECORD_TABLE: &str = "seaql_migrations";

/// The migration that makes the schema whole.
pub const BASELINE: &str = m20261124_000060_baseline::NAME;

/// The migration that stands the room grants: a room member's rights over its people, beside its membership.
pub const ROOM_GRANTS: &str = m20261125_000061_room_grants::NAME;
/// The migration that drops the room tone layer's table.
pub const NO_ROOM_TONES: &str = m20261127_000062_no_room_tones::NAME;
pub const ROOM_SUPERVISORS_OFF: &str = m20261128_000063_room_supervisors_off::NAME;
pub const ADDED_ROOMS: &str = m20261201_000064_added_rooms::NAME;
/// The migration that keeps each chat service's and each room's choice whether a room on no list is kept.
pub const ROOM_KEEPING: &str = m20261201_000065_room_keeping::NAME;
/// The migration that keeps whose messenger account read a message in.
pub const MESSAGE_READER: &str = m20261201_000066_message_reader::NAME;
/// The migration that keeps each person's own keeping choice and the account each room was added through.
pub const PERSON_ACCOUNTS: &str = m20261201_000067_person_accounts::NAME;
/// The migration that keeps the moves of a room onto another number.
pub const ROOM_MOVES: &str = m20261202_000068_room_moves::NAME;
/// The migration that keeps why a message did not go to one of its room's chat services.
pub const UNDELIVERED: &str = m20261202_000069_undelivered::NAME;
pub const ROOM_MOVES_BARE: &str = m20261202_000070_room_moves_bare::NAME;
/// The migration that keeps what each chat service last listed, so a reading answers off it and the list is read
/// again beside the reading.
pub const LISTINGS: &str = m20261202_000071_listings::NAME;
/// The migration that keeps, beside why a message did not go, which of its files did not go and how large each was.
pub const UNDELIVERED_FILES: &str = m20261202_000072_undelivered_files::NAME;
/// The migration that keeps which rooms keep a program of their own, and each room's brief.
pub const ROOM_PROGRAMS: &str = m20261204_000073_room_programs::NAME;
/// The migration that keeps how many people other than its sender have read a message, by the chat service that
/// told it.
pub const READ_COUNTS: &str = m20261207_000074_read_counts::NAME;
/// The migration that keeps the account that added each room from a chat service.
pub const ADDED_BY: &str = m20261208_000075_added_by::NAME;
/// The migration that keeps which rooms the console leaves off its room list.
pub const UNLISTED_ROOMS: &str = m20261208_000076_unlisted_rooms::NAME;
/// The migration that keeps each room's avatar switch.
pub const AVATAR_ROOMS: &str = m20261209_000077_avatar_rooms::NAME;
/// The migration that keeps the part of an answered message a reply quotes.
pub const QUOTED_PASSAGE: &str = m20261211_000078_quoted_passage::NAME;
/// The migration that keeps whether a quiet instruction is a whisper, one the room hears nothing of.
pub const INSTRUCTION_WHISPER: &str = m20261211_000079_instruction_whisper::NAME;
/// The migration that drops the record of the room block a session read.
pub const ROOM_CONTEXTS_DROPPED: &str = m20261211_000080_room_contexts_dropped::NAME;
/// The migration that drops the two instruction staging tables nothing reads.
pub const INSTRUCTION_TABLES_DROPPED: &str = m20261211_000081_instruction_tables_dropped::NAME;
/// The migration that drops the record of the situation note a session held.
pub const SESSION_NOTES_DROPPED: &str = m20261211_000082_session_notes_dropped::NAME;
/// The migration that keeps the words typed with a file.
pub const MESSAGE_CAPTION: &str = m20261214_000083_message_caption::NAME;
/// The migration that keeps where a message's file stands while none is kept.
pub const MESSAGE_FILE_STATE: &str = m20261214_000084_message_file_state::NAME;
/// The migration that keeps the place a message shares.
pub const MESSAGE_PLACE: &str = m20261215_000085_message_place::NAME;
/// The migration that renames the instruction row's carrying column to its attempt count.
pub const INSTRUCTION_ATTEMPTS: &str = m20261217_000086_instruction_attempts::NAME;
/// The migration that drops the flag whether a quiet instruction was one the room heard nothing of.
pub const INSTRUCTION_WHISPER_DROPPED: &str = m20261217_000087_instruction_whisper_dropped::NAME;
/// The migration that keeps who a live talk's voice recognised as the speaker of a voice message.
pub const HEARD_SPEAKER: &str = m20261218_000088_heard_speaker::NAME;
pub const VOICE_LINKS: &str = m20261221_000089_voice_links::NAME;
/// The migration that keeps which unit holds a room.
pub const HELD_ROOMS: &str = m20261221_000090_held_rooms::NAME;
/// The migration that keeps the federated rooms this server holds.
pub const FEDERATION: &str = m20261221_000091_federation::NAME;
/// The migration that keeps the answer watches.
pub const ANSWER_WATCHES: &str = m20261221_000092_answer_watches::NAME;
pub const LIVE_PARTS: &str = m20261223_000094_live_parts::NAME;
pub const FOLDED_ECHOES: &str = m20261223_000095_folded_echoes::NAME;
/// The migration that says of the lines sent before their files were kept that the file cannot arrive.
pub const UNKEPT_FILES: &str = m20261223_000096_unkept_files::NAME;
pub const INSTRUCTION_LANE: &str = m20261224_000097_instruction_lane::NAME;
/// The migration that keeps each supervisor's own choice of a program of its own in a room.
pub const SUPERVISOR_PROGRAMS: &str = m20261224_000098_supervisor_programs::NAME;
/// The one that leaves each agent one moment of the deployment briefing.
pub const BRIEFED_ONCE: &str = m20261224_000099_briefed_once::NAME;
/// The one that makes the queue of what the brain is told, and the index a kind queued once is found by.
pub const BRAIN_SIGNALS: &str = m20261224_000100_brain_signals::NAME;
/// The migration that keeps which rooms are linked to another room's program.
pub const ROOM_PROGRAM_LINKS: &str = m20261225_000101_room_program_links::NAME;
/// The migration that keeps each live talk to be looked back over and what went wrong in it.
pub const TALK_REVIEWS: &str = m20261227_000102_talk_reviews::NAME;
/// The migration that indexes the lines a live talk kept.
pub const LIVE_ROWS: &str = m20261228_000103_live_rows::NAME;
/// The migration that keeps when each word of a spoken message is said.
pub const WORD_TIMES: &str = m20261228_000104_word_times::NAME;
/// The migration that marks the lines a live talk had already taken back.
pub const TAKEN_BACK_LINES: &str = m20261228_000105_taken_back_lines::NAME;
/// The migration that keeps the words made for each line said.
pub const LINE_WORDS: &str = m20261229_000106_line_words::NAME;
/// The migration that keeps whose words alone an agent's line answered.
pub const ANSWERED_SENDER: &str = m20261229_000107_answered_sender::NAME;
/// The migration that keeps when a sound button last asked for a line's words.
pub const LINE_WORDS_ASKED: &str = m20261229_000108_line_words_asked::NAME;
/// The migration that numbers the parts of a live talk kept without a number.
pub const NUMBERED_PARTS: &str = m20261229_000109_numbered_parts::NAME;
/// The migration that tells apart the lines that held a person's words and an agent's under one number.
pub const MIXED_LINES: &str = m20261230_000110_mixed_lines::NAME;
/// The migration that keeps a live talk's records by room and supervisor.
pub const TALKS_BY_SUPERVISOR: &str = m20261231_000111_talks_by_supervisor::NAME;
/// The migration that keeps the talks of several.
pub const GROUP_TALKS: &str = m20261231_000112_group_talks::NAME;
/// The migration that keeps which messages were lines of a talk of several.
pub const GROUP_TALK_LINES: &str = m20261231_000113_group_talk_lines::NAME;
/// The migration that keeps invitations and guests' links of talks of several.
pub const GROUP_TALK_DOORS: &str = m20261231_000114_group_talk_doors::NAME;
/// The migration that keeps the shared rooms of talks in rooms with an outside messenger.
pub const GROUP_TALK_ROOMS: &str = m20261231_000115_group_talk_rooms::NAME;
/// The migration that keeps where a supervisor's account has gone from a room.
pub const SUPERVISOR_STANDINGS: &str = m20261231_000116_supervisor_standings::NAME;
/// The migration that keeps the mended words of spoken messages.
pub const SPOKEN_MENDED_WORDS: &str = m20261231_000117_spoken_mended_words::NAME;
/// The migration that keeps the moment a closed road held a word for each agent.
pub const HELD_SINCE_BY_AGENT: &str = m20270101_000118_held_since_by_agent::NAME;
/// The migration that keeps what a message that did not go is sent again from.
pub const RESENDS: &str = m20261222_000093_resends::NAME;

/// The record an install from before 1.0.0 holds once every migration of its last release ran. Its schema
/// is the baseline's.
pub const BEFORE: [&str; 59] = [
  "m20261017_000001_receiver",
  "m20261017_000002_record_numbers",
  "m20261017_000003_room_windows",
  "m20261017_000004_people_reads",
  "m20261019_000005_message_metadata",
  "m20261019_000006_collected_file_ids",
  "m20261020_000007_millisecond_times",
  "m20261022_000008_news_briefs",
  "m20261023_000009_room_providers",
  "m20261023_000010_room_modes",
  "m20261023_000011_message_line_index",
  "m20261023_000012_draft_process",
  "m20261024_000013_message_voice",
  "m20261026_000014_draft_send_from",
  "m20261026_000015_draft_turn_seconds",
  "m20261026_000016_people_languages",
  "m20261026_000017_draft_reads",
  "m20261027_000018_avatar_sets",
  "m20261027_000019_record_numbers",
  "m20261027_000020_record_acts",
  "m20261027_000021_forwards",
  "m20261027_000022_room_situations",
  "m20261027_000023_message_situations",
  "m20261027_000023_voice_transcripts",
  "m20261028_000024_message_image_state",
  "m20261028_000026_instructions_agent_only",
  "m20261028_000027_draft_turn_seconds_removed",
  "m20261029_000028_people_languages_dropped",
  "m20261029_000029_room_situations_read_through",
  "m20261029_000030_room_settings_dropped",
  "m20261030_000031_draft_round_sessions",
  "m20261102_000032_instruction_causes",
  "m20261103_000033_room_supervisors",
  "m20261106_000034_session_notes",
  "m20261106_000035_instruction_publisher",
  "m20261109_000036_draft_off",
  "m20261109_000037_thinking_kind",
  "m20261110_000038_draft_per_supervisor",
  "m20261111_000039_room_archives",
  "m20261111_000040_sticker_kind",
  "m20261112_000041_no_light_turn",
  "m20261112_000042_instruction_carrying",
  "m20261112_000043_double_slots",
  "m20261113_000044_no_stand_in",
  "m20261114_000045_message_file_asks",
  "m20261115_000046_draft_versions",
  "m20261116_000047_room_accounts",
  "m20261116_000048_private_rooms",
  "m20261116_000049_draft_stages_off",
  "m20261116_000050_draft_rounds_by_room",
  "m20261116_000051_agent_avatar_sets",
  "m20261116_000052_people_names",
  "m20261117_000053_sticker_messages",
  "m20261117_000054_double_slots_dropped",
  "m20261117_000055_relays_wait_on_orders",
  "m20261118_000056_fixed_line_messages",
  "m20261119_000057_retire_draft_process",
  "m20261120_000058_room_tones",
  "m20261121_000059_keep_mark_texts",
];

pub struct Migrator;

#[async_trait::async_trait]
impl MigratorTrait for Migrator {
  fn migrations() -> Vec<Box<dyn MigrationTrait>> {
    vec![
      Box::new(m20261124_000060_baseline::Migration),
      Box::new(m20261125_000061_room_grants::Migration),
      Box::new(m20261127_000062_no_room_tones::Migration),
      Box::new(m20261128_000063_room_supervisors_off::Migration),
      Box::new(m20261201_000064_added_rooms::Migration),
      Box::new(m20261201_000065_room_keeping::Migration),
      Box::new(m20261201_000066_message_reader::Migration),
      Box::new(m20261201_000067_person_accounts::Migration),
      Box::new(m20261202_000068_room_moves::Migration),
      Box::new(m20261202_000069_undelivered::Migration),
      Box::new(m20261202_000070_room_moves_bare::Migration),
      Box::new(m20261202_000071_listings::Migration),
      Box::new(m20261202_000072_undelivered_files::Migration),
      Box::new(m20261204_000073_room_programs::Migration),
      Box::new(m20261207_000074_read_counts::Migration),
      Box::new(m20261208_000075_added_by::Migration),
      Box::new(m20261208_000076_unlisted_rooms::Migration),
      Box::new(m20261209_000077_avatar_rooms::Migration),
      Box::new(m20261211_000078_quoted_passage::Migration),
      Box::new(m20261211_000079_instruction_whisper::Migration),
      Box::new(m20261211_000080_room_contexts_dropped::Migration),
      Box::new(m20261211_000081_instruction_tables_dropped::Migration),
      Box::new(m20261211_000082_session_notes_dropped::Migration),
      Box::new(m20261214_000083_message_caption::Migration),
      Box::new(m20261214_000084_message_file_state::Migration),
      Box::new(m20261215_000085_message_place::Migration),
      Box::new(m20261217_000086_instruction_attempts::Migration),
      Box::new(m20261217_000087_instruction_whisper_dropped::Migration),
      Box::new(m20261218_000088_heard_speaker::Migration),
      Box::new(m20261221_000089_voice_links::Migration),
      Box::new(m20261221_000090_held_rooms::Migration),
      Box::new(m20261221_000091_federation::Migration),
      Box::new(m20261221_000092_answer_watches::Migration),
      Box::new(m20261222_000093_resends::Migration),
      Box::new(m20261223_000094_live_parts::Migration),
      Box::new(m20261223_000095_folded_echoes::Migration),
      Box::new(m20261223_000096_unkept_files::Migration),
      Box::new(m20261224_000097_instruction_lane::Migration),
      Box::new(m20261224_000098_supervisor_programs::Migration),
      Box::new(m20261224_000099_briefed_once::Migration),
      Box::new(m20261224_000100_brain_signals::Migration),
      Box::new(m20261225_000101_room_program_links::Migration),
      Box::new(m20261227_000102_talk_reviews::Migration),
      Box::new(m20261228_000103_live_rows::Migration),
      Box::new(m20261228_000104_word_times::Migration),
      Box::new(m20261228_000105_taken_back_lines::Migration),
      Box::new(m20261229_000106_line_words::Migration),
      Box::new(m20261229_000107_answered_sender::Migration),
      Box::new(m20261229_000108_line_words_asked::Migration),
      Box::new(m20261229_000109_numbered_parts::Migration),
      Box::new(m20261230_000110_mixed_lines::Migration),
      Box::new(m20261231_000111_talks_by_supervisor::Migration),
      Box::new(m20261231_000112_group_talks::Migration),
      Box::new(m20261231_000113_group_talk_lines::Migration),
      Box::new(m20261231_000114_group_talk_doors::Migration),
      Box::new(m20261231_000115_group_talk_rooms::Migration),
      Box::new(m20261231_000116_supervisor_standings::Migration),
      Box::new(m20261231_000117_spoken_mended_words::Migration),
      Box::new(m20270101_000118_held_since_by_agent::Migration),
    ]
  }
}

/// Every migration a database has not run yet, run on it, after an install from before 1.0.0 is taken as it
/// stands; how many there were.
pub async fn migrate(db: &DatabaseConnection) -> Result<usize, DbErr> {
  adopt(db, RECORD_TABLE, &BEFORE, BASELINE).await?;
  let pending = Migrator::get_pending_migrations(db).await?.len();

  Migrator::up(db, None).await?;

  Ok(pending)
}
