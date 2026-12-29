//! The last message of each of many rooms, as a list of rooms shows it (`docs/api.md`, 「Rooms」).

use bmo_text::markdown::{Block, Document, Inline, parse_markdown};
use receiver_client::{Carried, CarriedKind, LastMessage, LastWords};
use receiver_policy::fill_marks;
use receiver_policy::roads::ROADS;
use sea_orm::{DatabaseConnection, QueryResult};

use super::reads::VOICE_NOTE;
use crate::chat::live;
use crate::roads::record::FIXED_LINE;
use crate::{Fault, all};

const MOST_CHARS: usize = 200;

// The head of the name a file of the chat agent's own voice is kept under, which no person gave it.
pub const OWN_NAME: &str = "bmo:";

/// The newest conversation message of each of `rooms`, a room holding none left out. What it says is answered only
/// where `account` is a member of that room.
pub async fn read(
  db: &DatabaseConnection,
  rooms: &[i64],
  account: Option<i64>,
) -> Result<Vec<LastMessage>, Fault> {
  let rooms = rooms.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
  let sql = format!(
    r#"SELECT "r"."room", "m"."sent_at", "m"."text", "m"."kind", "m"."image_path", "m"."image_state",
         "m"."transcript", "m"."voice_state", "m"."voice_seconds", "f"."kind" AS "file_kind", "f"."source",
         {VOICE_NOTE} AS "voice_note",
         EXISTS (SELECT 1 FROM "room_accounts" "a"
           WHERE "a"."chat_id" = "r"."room" AND "a"."account" = $2::bigint AND "a"."left_at" IS NULL) AS "member"
       FROM unnest(string_to_array($1, ',')::bigint[]) AS "r"("room")
       CROSS JOIN LATERAL (SELECT * FROM "messages" "l"
         WHERE "l"."chat_id" = "r"."room" AND "l"."deleted_at" IS NULL
           AND "l"."kind" IS DISTINCT FROM 'thinking' AND "l"."kind" IS DISTINCT FROM $4
           AND "l"."kind" IS DISTINCT FROM $6 AND "l"."kind" IS DISTINCT FROM $7
         ORDER BY "l"."sent_at" DESC, "l"."rowid" DESC LIMIT 1) "m"
       LEFT JOIN LATERAL (SELECT "c"."kind", "c"."source" FROM "collected_items" "c"
         WHERE "c"."chat_id" = "m"."chat_id" AND "c"."message_id" = "m"."message_id"
         ORDER BY "c"."id" LIMIT 1) "f" ON TRUE"#
  );

  all(
    db,
    &sql,
    vec![
      rooms.into(),
      account.into(),
      ROADS.marks.voice.as_str().into(),
      FIXED_LINE.into(),
      ROADS.gathering.voice_name.as_str().into(),
      live::SOUND.into(),
      live::TAKEN_BACK.into(),
    ],
  )
  .await?
  .iter()
  .map(|row| {
    let member: bool = row.try_get("", "member")?;

    Ok(LastMessage {
      room: row.try_get("", "room")?,
      at: row.try_get("", "sent_at")?,
      message: member.then(|| said(row)).transpose()?,
    })
  })
  .collect()
}

fn said(row: &QueryResult) -> Result<LastWords, Fault> {
  let text: String = row.try_get("", "text")?;
  let source: Option<String> = row.try_get("", "source")?;
  let carried = carried(row, source.as_deref())?;
  let mut said = text.as_str();

  if let Some(carried) = &carried {
    said = unmarked(said, source.as_deref());

    if carried.kind == CarriedKind::Voice && said.trim().is_empty() {
      let transcript: Option<String> = row.try_get("", "transcript")?;

      return Ok(LastWords {
        words: plain(transcript.as_deref().unwrap_or_default()),
        carried: Some(carried.clone()),
      });
    }
  }

  Ok(LastWords {
    words: plain(said),
    carried,
  })
}

fn carried(row: &QueryResult, source: Option<&str>) -> Result<Option<Carried>, Fault> {
  let sticker = row.try_get::<Option<String>>("", "kind")?.as_deref() == Some("sticker");
  let pictured = row.try_get::<Option<String>>("", "image_path")?.is_some()
    || row.try_get::<Option<String>>("", "image_state")?.is_some();
  let voiced = row.try_get::<Option<String>>("", "voice_state")?.is_some()
    || row.try_get::<Option<f64>>("", "voice_seconds")?.is_some();

  let kind = match row.try_get::<Option<String>>("", "file_kind")?.as_deref() {
    _ if sticker => CarriedKind::Sticker,
    _ if pictured => CarriedKind::Picture,
    Some("sticker") => CarriedKind::Sticker,
    Some("image") => CarriedKind::Picture,
    Some("video" | "animation") => CarriedKind::Video,
    Some("audio") if row.try_get("", "voice_note")? => CarriedKind::Voice,
    Some("audio") => CarriedKind::Audio,
    Some(_) => CarriedKind::File,
    None if voiced => CarriedKind::Voice,
    None => return Ok(None),
  };
  let named = matches!(kind, CarriedKind::Audio | CarriedKind::File);

  Ok(Some(Carried {
    kind,
    name: source.filter(|name| named && !name.starts_with(OWN_NAME)).map(str::to_owned),
  }))
}

// The text past the mark a carried thing was kept under, where it opens with one.
fn unmarked<'a>(text: &'a str, source: Option<&str>) -> &'a str {
  let text = text.trim_start();
  let record = &ROADS.record;

  // A file's name may hold a closing bracket, so the mark filled with the name is tried first.
  if let Some(name) = source {
    for template in [&record.document_kept, &record.audio_kept] {
      if let Some(rest) = text.strip_prefix(&fill_marks(template, &[("name", name)])) {
        return rest;
      }
    }
  }

  let templates = [&record.document_kept, &record.voice_kept, &record.audio_kept]
    .into_iter()
    .filter_map(|template| template.split_once('{'))
    .map(|(head, _)| head.trim_end());

  ROADS
    .filling
    .heads
    .iter()
    .map(String::as_str)
    .chain(templates)
    .find_map(|head| past(text, head))
    .unwrap_or(text)
}

// The text past one head: a whole mark stands alone or before a space, and an opened bracket runs to its close.
fn past<'a>(text: &'a str, head: &str) -> Option<&'a str> {
  let rest = text.strip_prefix(head)?;

  if head.starts_with('[') && !head.ends_with(']') {
    let opens = head.ends_with(':') || rest.starts_with([' ', ':', ']']);

    return opens.then(|| rest.split_once(']')).flatten().map(|(_, after)| after);
  }

  (rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some(rest)
}

// The markdown's words on one line with no mark, cut to length. The rooms' own reading of markdown is taken, which
// pairs a mark closing before a particle of a language written without spaces there.
fn plain(markdown: &str) -> String {
  let mut lines = Vec::new();

  gather(&parse_markdown(markdown), &mut lines);

  let line = lines
    .iter()
    .flat_map(|line| line.trim_start().trim_start_matches('\u{2022}').split_whitespace())
    .collect::<Vec<_>>()
    .join(" ");

  line.chars().take(MOST_CHARS).collect()
}

fn gather(document: &Document, lines: &mut Vec<String>) {
  for block in &document.blocks {
    match block {
      Block::Lines(read) => lines.extend(read.iter().map(|line| words_of(line))),
      Block::Pre { text, .. } => lines.extend(text.lines().map(str::to_owned)),
      Block::Quote(inner) => gather(inner, lines),
    }
  }
}

// What the pieces of a line say, a link without its address.
fn words_of(pieces: &[Inline]) -> String {
  pieces
    .iter()
    .map(|piece| match piece {
      Inline::Text(text) | Inline::Code(text) => text.clone(),
      Inline::Pair(_, children) | Inline::Link(_, children) => words_of(children),
    })
    .collect()
}
