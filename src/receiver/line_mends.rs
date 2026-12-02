//! Taking back lines the record misfiled as an agent's (docs/messages.md, 「The archive」; docs/api.md,
//! 「Messages」): a room's rows kept with an agent that the one decision now reads as a person's — one kept in
//! `human-reader`, the voice a room is never answered by, or a record line of an agent whose sender is a person's
//! number — lose their agent and take their person's name, from the record alone. The pass says its whole list
//! before it writes, `dryRun` writing nothing; when files are asked it takes up what the room was left holding
//! nothing of, a mended row whose file was never kept asked of the room's chat service by the number its delivery
//! there was answered under, and every voice note of the room whose hearing the record says failed heard again. A
//! line whose sender is nobody the record, the deployment or the web unit knows as a person — an agent's own
//! number among them — stands untouched, the avatar voice and the name tag with it.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use bmo_chat_client::{ChatCapability, ChatMediaRequest};
use receiver_client::{FillOutcome, FilledFile, LineMend, LineMends, MendedRow, Reheard};
use sea_orm::DatabaseConnection;

use super::file_fills::{self, Answer};
use super::{Receiver, agent_pictures, hearing, ownership, rows};
use crate::roads::record::FIXED_LINE;
use crate::roads::{Road, added};
use crate::{Fault, one, run};

// One voice note of the room whose recording stands and was never heard.
struct Unheard {
  message_id: i64,
  sent_at: i64,
  path: String,
}

// One misfiled line as the record holds it.
struct Misfiled {
  message_id: i64,
  sent_at: i64,
  sender: i64,
  agent: String,
}

/// The room's rows kept as an agent's that the one decision now reads as a person's, oldest first: one
/// handed over in `human-reader`, the voice of a person's own words which no room is answered by, or a record
/// line whose sender proves a person's number (never a mere `via`: elsewhere a record line of an agent is real
/// where its sender is no person's number). The receiver's own fixed lines stand apart from the record clause,
/// and so does every line whose sender the record, the deployment and the web unit together make nobody a
/// person — an agent's own number among them — the avatar voice and the name tag holding the rest.
async fn misfiled(receiver: &Receiver, room: i64) -> Result<Vec<Misfiled>, Fault> {
  let db = receiver.db();
  let reader = ownership::reader_voice();
  let held = crate::all(
    db,
    r#"SELECT "message_id", "sent_at", "sender_id", "agent_name", ("voice" = $2) AS "by_reader"
       FROM "messages"
       WHERE "chat_id" = $1 AND "agent_name" IS NOT NULL AND "sender_id" IS NOT NULL
         AND ("voice" = $2 OR ("via" = $3 AND "voice" IS NULL AND "kind" IS DISTINCT FROM $4))
       ORDER BY "message_id""#,
    vec![room.into(), reader.clone().into(), Road::Record.key().into(), FIXED_LINE.into()],
  )
  .await?;
  let mut names: HashMap<i64, bool> = HashMap::new();
  let mut found = vec![];

  for row in held {
    let by_reader: bool = row.try_get("", "by_reader").unwrap_or(false);
    let sender: i64 = row.try_get("", "sender_id")?;
    // The person's voice is a person's line whoever wears the number; a record line must prove its sender one.
    let person = match names.get(&sender) {
      Some(person) => *person,
      None => {
        let proved = by_reader || ownership::a_persons_number(receiver, sender).await?;

        names.insert(sender, proved);
        proved
      }
    };

    if !person {
      continue;
    }

    found.push(Misfiled {
      message_id: row.try_get("", "message_id")?,
      sent_at: row.try_get("", "sent_at")?,
      sender,
      agent: row.try_get("", "agent_name")?,
    });
  }

  Ok(found)
}

/// The room's voice notes whose recording stands on the disk and whose row says its hearing failed — the state
/// `hearing::heard` leaves when the listening tool gives nothing — oldest first. A note with no recording kept is
/// none to hear, and one already heard stands untouched.
async fn unheard(receiver: &Receiver, room: i64) -> Result<Vec<Unheard>, Fault> {
  let held = crate::all(
    receiver.db(),
    r#"SELECT m."message_id", m."sent_at",
              (SELECT c."stored_path" FROM "collected_items" c
                WHERE c."chat_id" = m."chat_id" AND c."message_id" = m."message_id"
                  AND c."kind" = 'audio' AND c."stored_path" IS NOT NULL AND c."stored_path" <> ''
                ORDER BY c."id" LIMIT 1) AS "path"
         FROM "messages" m
         WHERE m."chat_id" = $1 AND m."voice_state" = $2 AND m."transcript" IS NULL
           AND m."deleted_at" IS NULL
         ORDER BY m."message_id""#,
    vec![room.into(), "failed".into()],
  )
  .await?;

  let mut notes = vec![];

  for row in held {
    // A note the room holds no recording of is none to hear; the rest are taken up.
    let Some(path) = row.try_get::<Option<String>>("", "path")? else { continue };

    notes.push(Unheard {
      message_id: row.try_get("", "message_id")?,
      sent_at: row.try_get("", "sent_at")?,
      path,
    });
  }

  Ok(notes)
}

/// The room's unheard voice notes heard again, oldest first: each row is told as the hearing tells it, and a dry
/// run lists the notes it would take without hearing any of them.
async fn hearing_again(
  receiver: &Receiver,
  room: i64,
  notes: &[Unheard],
  dry_run: bool,
) -> Result<Vec<Reheard>, Fault> {
  let mut told = vec![];

  for note in notes {
    if dry_run {
      told.push(Reheard {
        message: note.message_id,
        sent_at: note.sent_at,
        state: None,
        seconds: None,
        reason: None,
      });

      continue;
    }

    let said = hearing::heard(receiver, room, note.message_id, Path::new(&note.path)).await?;

    told.push(Reheard {
      message: note.message_id,
      sent_at: note.sent_at,
      state: Some(if said.heard { "heard" } else { "failed" }.to_owned()),
      seconds: said.seconds,
      reason: said.reason,
    });
    receiver.news().message(room, note.message_id);
  }

  Ok(told)
}

/// The name a person's mended line takes: the one the room's record last showed that sender by on a line of
/// nobody's agent (rows filed as an agent's carry the agent's sending name, not the person's), else the name
/// the record holds for that sender, else the user the web unit links them to, else their number
/// (docs/messages.md, 「The archive」).
async fn persons_name(receiver: &Receiver, room: i64, sender: i64) -> String {
  let db = receiver.db();

  let shown = one(
    db,
    r#"SELECT "sender_name" FROM "messages"
       WHERE "chat_id" = $1 AND "sender_id" = $2 AND "agent_name" IS NULL AND "via" <> $3
       ORDER BY "sent_at" DESC, "message_id" DESC LIMIT 1"#,
    vec![room.into(), sender.into(), Road::Record.key().into()],
  )
  .await
  .ok()
  .flatten()
  .and_then(|row| row.try_get::<String>("", "sender_name").ok());

  if let Some(name) = shown.filter(|name| !name.trim().is_empty()) {
    return name;
  }

  let named = one(db, r#"SELECT "name" FROM "people_names" WHERE "sender_id" = $1"#, vec![sender.into()])
    .await
    .ok()
    .flatten()
    .and_then(|row| row.try_get::<String>("", "name").ok());

  if let Some(name) = named.filter(|name| !name.trim().is_empty()) {
    return name;
  }

  match receiver.units().web.user_of_sender(sender).await {
    Ok(Some(user)) if !user.trim().is_empty() => user,
    _ => sender.to_string(),
  }
}

// A mended row's file asked of the room's road by the number the delivery there was answered under, kept as a
// late file is and heard where it is a voice note; what the road answered, or none where it holds no number
// for the line.
async fn fetch_files(
  receiver: &Receiver,
  room: i64,
  road: &str,
  line: i64,
  sent_at: i64,
) -> Result<(Vec<FilledFile>, Option<Answer>), (Fault, Option<String>)> {
  let db = receiver.db();
  let copy = one(
    db,
    r#"SELECT "provider_message_id" FROM "room_deliveries"
       WHERE "chat_id" = $1 AND "message_id" = $2 AND "provider" = $3 AND "provider_message_id" IS NOT NULL
       ORDER BY "id" LIMIT 1"#,
    vec![room.into(), line.into(), road.into()],
  )
  .await
  .map_err(|why| (why, None))?
  .and_then(|row| row.try_get::<i64>("", "provider_message_id").ok());
  let Some(copy) = copy else {
    return Ok((vec![], None));
  };
  let service = receiver
    .roads()
    .chats()
    .road(road)
    .ok_or_else(|| (Fault::new(format!("no chat service stands under {road}")), None))?;
  let page = match service
    .message_files(&ChatMediaRequest {
      room_id: room,
      message_id: copy,
      sent_at: Some(sent_at),
    })
    .await
  {
    Ok(page) if !page.items.is_empty() => page,
    Ok(_) => {
      return Ok((vec![], Some(Answer::of(FillOutcome::None, None))));
    }
    Err(why) => {
      return match file_fills::answered_failure(&why) {
        Some(answer) => Ok((vec![], Some(answer))),
        None => Err((Fault::new(why.to_string()), Some(why.to_string()))),
      };
    }
  };
  let Some(kept) = rows::message(db, room, line, "").await.map_err(|why| (why, None))? else {
    return Ok((vec![], None));
  };

  crate::receiver::files::keep(db, receiver.data_root(), &kept, &page.items)
    .await
    .map_err(|why| (why, None))?;

  // The row was a person's line all along: what its file carries is heard for them as for any person's note.
  if let Err(why) = hearing::hear(receiver, &kept, &page.items).await {
    eprintln!("bmo-receiver: a mended line's file in room {room} was not heard: {why}");
  }

  receiver.news().message(room, line);

  let files = file_fills::held_files(db, room, line).await.map_err(|why| (why, None))?;

  Ok((files, Some(Answer::of(FillOutcome::Filled, None))))
}

/// Which of the mended rows hold no file of their own yet: no stored picture, no kept file row, not a thinking
/// block nor a deleted line.
async fn bare(db: &DatabaseConnection, room: i64, line: i64) -> Result<bool, Fault> {
  Ok(
    one(
      db,
      r#"SELECT 1 AS "one" FROM "messages"
         WHERE "chat_id" = $1 AND "message_id" = $2
           AND "image_path" IS NULL AND "deleted_at" IS NULL AND "kind" IS DISTINCT FROM 'thinking'
           AND NOT EXISTS (SELECT 1 FROM "collected_items" c WHERE c."chat_id" = $1 AND c."message_id" = $2)"#,
      vec![room.into(), line.into()],
    )
    .await?
    .is_some(),
  )
}

/// The pass over one room: the misfiled list, then, unless it is a dry run, each row written back as its
/// person's, its file asked again where bare and files are asked, and the agent's picture let off a number that
/// no longer stands as its own anywhere. Where files are asked, the room's unheard voice notes are heard again
/// too, whether or not the room had a misfiled row at all.
pub async fn mend(receiver: &Receiver, room: i64, asked: &LineMend) -> Result<LineMends, Fault> {
  let db = receiver.db();
  let found = misfiled(receiver, room).await?;
  let notes = match asked.fetch_files {
    true => unheard(receiver, room).await?,
    false => vec![],
  };
  let road = match asked.fetch_files {
    true => receiver.roads().room_road(room).await,
    false => None,
  };
  let fetching = match road.as_deref() {
    Some(road) => receiver
      .roads()
      .declaration(road)
      .await
      .is_some_and(|declared| added::can(&declared, ChatCapability::FetchMedia)),
    None => false,
  };
  let mut rows = vec![];
  let mut unreached = None;
  let mut unworn = HashSet::new();

  for line in found {
    let name = persons_name(receiver, room, line.sender).await;
    let mut reached = MendedRow {
      message: line.message_id,
      sent_at: line.sent_at,
      sender: Some(line.sender),
      agent: line.agent.clone(),
      name,
      files: vec![],
      outcome: None,
      reason: None,
      unworn: false,
    };

    if asked.dry_run {
      rows.push(reached);
      continue;
    }

    run(
      db,
      r#"UPDATE "messages" SET "agent_name" = NULL, "sender_name" = $3
         WHERE "chat_id" = $1 AND "message_id" = $2"#,
      vec![room.into(), line.message_id.into(), reached.name.clone().into()],
    )
    .await?;
    receiver.news().message(room, line.message_id);

    if asked.fetch_files && fetching && bare(db, room, line.message_id).await? {
      match fetch_files(receiver, room, road.as_deref().unwrap_or_default(), line.message_id, line.sent_at)
        .await
      {
        Ok((files, answer)) => {
          reached.files = files;

          if let Some(answer) = answer {
            file_fills::record(db, room, line.message_id, &answer, &reached.files).await?;
            reached.outcome = Some(answer.outcome);
            reached.reason = answer.reason;
          }
        }
        Err((why, lost)) => match lost {
          Some(why) => {
            unreached = Some(why);
            rows.push(reached);
            break;
          }
          None => return Err(why),
        },
      }
    }

    // The number loses the agent's picture once it stands as no line of that agent's anywhere, on any road.
    if unworn.insert((line.agent.clone(), line.sender))
      && agent_pictures::let_off(db, receiver.news(), &line.agent, line.sender)
        .await
        .unwrap_or(false)
    {
      reached.unworn = true;
    }

    rows.push(reached);
  }

  let reheard = hearing_again(receiver, room, &notes, asked.dry_run).await?;

  Ok(LineMends {
    room,
    dry_run: asked.dry_run,
    rows,
    reheard,
    unreached,
  })
}
