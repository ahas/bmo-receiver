//! Taking back lines the record misfiled as an agent's (docs/messages.md, 「The archive」; docs/api.md,
//! 「Messages」). The list is the shape of the two faults that made those rows, read off each row and the room
//! as its road answers it now: a row kept in `human-reader`, the voice a room is never answered by, is its
//! person's whoever wears the number; a row kept in the agent's avatar voice is the person's where its number
//! says no agent speaks there and that same number stands in the room's own record as somebody's line with no
//! agent on it, which is how a service stamping every line of a person's account in that voice filed a member's
//! line as the agent's; and a row the record holds with no voice is a person's where its sender is one of the
//! readings the receiver has of a person. The receiver's own keeps stand: its fixed line, and an agent's send
//! under the number that road filed that agent. Such a row loses its agent and takes its person's name, from
//! the record alone. The pass says its whole list before it writes, `dryRun` writing nothing; when files are
//! asked it takes up what the room was left holding nothing of, a row whose file was never kept asked of the
//! room's chat service by the number its delivery there was answered under, that number alone at first and the
//! row's own second only where the road gives nothing, and every voice note of the room whose hearing the record
//! says failed heard again.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use bmo_chat_client::{ChatCapability, ChatMediaRequest, MessageFile, Page};
use receiver_client::{FillOutcome, FilledFile, LineMend, LineMends, MendedRow, Refilled, Reheard};
use receiver_ports::chat::Chat;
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

/// The room's rows kept as an agent's that no longer stand as one, oldest first, each clause the shape of a fault
/// that made it: a row kept in `human-reader`, the voice of a person's own words which no room is answered by, is
/// its person's whoever wears the number; a row kept in the agent's avatar voice is the person's where the number
/// says no agent speaks there, neither the room's `identity` nor one this road files an agent's words under, and
/// where that same number stands in the room's own record as somebody's line with no agent on it, the record's
/// own witness that the number is a person's, which is how a service that stamps every line of a person's
/// account's person in that voice filed a member's line as the agent's; and a row the record itself holds with no
/// voice at all is a person's only where its sender is one of the
/// readings the receiver has of a person, the deployment's owner, an account's record identity or a sender the web
/// unit links to a user, since elsewhere a record line of an agent is real. The receiver's own keeps stand apart:
/// its fixed line by the query, and an agent's send by the number that road filed that agent under.
async fn misfiled(receiver: &Receiver, room: i64) -> Result<Vec<Misfiled>, Fault> {
  let db = receiver.db();
  let reader = ownership::reader_voice();
  let avatar = ownership::avatar_voice();
  let held = crate::all(
    db,
    r#"SELECT m."message_id", m."sent_at", m."sender_id", m."via", m."agent_name", m."voice"
       FROM "messages" m
       WHERE m."chat_id" = $1 AND m."agent_name" IS NOT NULL AND m."sender_id" IS NOT NULL
         AND m."kind" IS DISTINCT FROM $2
         AND (m."voice" = $3
              OR (m."voice" = $4 AND EXISTS (
                   SELECT 1 FROM "messages" p
                    WHERE p."chat_id" = m."chat_id" AND p."sender_id" = m."sender_id"
                      AND p."agent_name" IS NULL))
              OR (m."via" = $5 AND m."voice" IS NULL))
       ORDER BY m."message_id""#,
    vec![
      room.into(),
      FIXED_LINE.into(),
      reader.clone().into(),
      avatar.clone().into(),
      Road::Record.key().into(),
    ],
  )
  .await?;
  let identity = receiver.roads().identity_in(room).await;
  let mut found = vec![];

  for row in held {
    let line = Misfiled {
      message_id: row.try_get("", "message_id")?,
      sent_at: row.try_get("", "sent_at")?,
      sender: row.try_get("", "sender_id")?,
      agent: row.try_get("", "agent_name")?,
    };
    let via: String = row.try_get("", "via")?;
    let voice: Option<String> = row.try_get("", "voice")?;
    let filed = ownership::agent_of_number(receiver, &via, line.sender).await?;

    // The agent's own send, kept on its road under the number that road filed that agent: its own line.
    if filed.as_deref() == Some(line.agent.as_str()) {
      continue;
    }

    let person = match voice.as_deref() {
      Some(voice) if Some(voice) == reader.as_deref() => true,
      Some(voice) if Some(voice) == avatar.as_deref() => identity != Some(line.sender) && filed.is_none(),
      _ => via == Road::Record.key() && ownership::a_persons_number(receiver, line.sender).await?,
    };

    if person {
      found.push(line);
    }
  }

  Ok(found)
}

/// A row the room holds neither words nor file for, whose copy the room's road answered a number under: what a
/// hand-over left the room with nothing of.
struct Nothing {
  message_id: i64,
  sent_at: i64,
}

/// The room's rows holding nothing at all, oldest first: no words, no picture, no kept file, not a line the
/// receiver said itself, and a delivery the room's road took and answered a number for. Those are the rows a
/// skipped keeping left empty, and the road is asked by the number its answer gave, as a mended row is. A row an
/// earlier ask left with nothing is taken again: a past ask is no proof the copy is gone, only that the way it was
/// asked fetched nothing.
async fn nothing_held(receiver: &Receiver, room: i64, road: &str) -> Result<Vec<Nothing>, Fault> {
  let held = crate::all(
    receiver.db(),
    r#"SELECT m."message_id", m."sent_at"
         FROM "messages" m
         WHERE m."chat_id" = $1 AND m."text" = '' AND m."image_path" IS NULL AND m."deleted_at" IS NULL
           AND m."kind" IS DISTINCT FROM 'thinking'
           AND NOT EXISTS (SELECT 1 FROM "collected_items" c
                            WHERE c."chat_id" = m."chat_id" AND c."message_id" = m."message_id")
           AND EXISTS (SELECT 1 FROM "room_deliveries" d
                        WHERE d."chat_id" = m."chat_id" AND d."message_id" = m."message_id"
                          AND d."provider" = $2 AND d."provider_message_id" IS NOT NULL)
           AND NOT EXISTS (SELECT 1 FROM "message_file_asks" a
                            WHERE a."chat_id" = m."chat_id" AND a."message_id" = m."message_id"
                              AND a."files" > 0)
         ORDER BY m."message_id""#,
    vec![room.into(), road.into()],
  )
  .await?;
  let mut rows = vec![];

  for row in held {
    rows.push(Nothing {
      message_id: row.try_get("", "message_id")?,
      sent_at: row.try_get("", "sent_at")?,
    });
  }

  Ok(rows)
}

/// The room's voice notes whose recording stands on the disk and whose row says its hearing failed, the state
/// `hearing::heard` leaves when the listening tool gives nothing, oldest first. A note with no recording kept is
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
  // The copy is asked by its number alone first. A service that reads the room through a person's account looks a
  // line up by the second named on an ask whenever one is named, and a row whose file was never kept often names
  // a second the line is not found under, which answers nothing at all. Where that ask gives nothing, the same
  // copy is asked again naming the second the row holds, which is how a one-to-one with a service's own account
  // finds its line; what the record then holds is the road's last word.
  let page = match ask_copy(service, room, copy, None).await {
    Given::Files(page) => page,
    Given::Nothing(_) => match ask_copy(service, room, copy, Some(sent_at)).await {
      Given::Files(page) => page,
      Given::Nothing(answer) => return Ok((vec![], Some(answer))),
      Given::Unreachable(why) => return Err((Fault::new(why.clone()), Some(why))),
    },
    Given::Unreachable(why) => return Err((Fault::new(why.clone()), Some(why))),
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

/// What one ask of a copy the room's road holds came to.
enum Given {
  Files(Page<MessageFile>),
  Nothing(Answer),
  Unreachable(String),
}

/// The room's road asked for one copy's files, naming the second the line was sent in only where `sent_at` gives
/// one: asked by its number alone, a service reading the room through a person's account takes the number for the
/// line it holds, and asked with a second it looks the line up under that second instead
/// (docs/room-files.md, 「Files filled in later」).
async fn ask_copy(service: &Arc<dyn Chat>, room: i64, copy: i64, sent_at: Option<i64>) -> Given {
  let asked = ChatMediaRequest {
    room_id: room,
    message_id: copy,
    sent_at,
  };

  match service.message_files(&asked).await {
    Ok(page) if !page.items.is_empty() => Given::Files(page),
    Ok(_) => Given::Nothing(Answer::of(FillOutcome::None, None)),
    Err(why) => match file_fills::answered_failure(&why) {
      Some(answer) => Given::Nothing(answer),
      None => Given::Unreachable(why.to_string()),
    },
  }
}

// One row's file asked of the room's road by the number its delivery there was answered under, kept and heard, and
// recorded as asked: what came back, and what the road answered. The record of the ask is the mending's own, so a
// row an earlier ask left empty carries what this one fetched.
async fn refill(
  receiver: &Receiver,
  room: i64,
  road: &str,
  line: i64,
  sent_at: i64,
) -> Result<(Vec<FilledFile>, Option<Answer>), (Fault, Option<String>)> {
  let (files, answer) = fetch_files(receiver, room, road, line, sent_at).await?;

  if let Some(answer) = &answer {
    file_fills::record_over(receiver.db(), room, line, answer, &files)
      .await
      .map_err(|why| (why, None))?;
  }

  Ok((files, answer))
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
/// no longer stands as its own anywhere. Where files are asked the room is asked whole: its rows holding neither
/// words nor file are filled from the copies its road holds, and its unheard voice notes are heard again, whether
/// or not the room had a misfiled row at all.
pub async fn mend(receiver: &Receiver, room: i64, asked: &LineMend) -> Result<LineMends, Fault> {
  let db = receiver.db();
  let found = misfiled(receiver, room).await?;
  let road = match asked.fetch_files {
    true => receiver.roads().room_road(room).await.unwrap_or_default(),
    false => String::new(),
  };
  let fetching = receiver
    .roads()
    .declaration(&road)
    .await
    .is_some_and(|declared| added::can(&declared, ChatCapability::FetchMedia));
  let asking = asked.fetch_files && fetching;
  let notes = match asked.fetch_files {
    true => unheard(receiver, room).await?,
    false => vec![],
  };
  let empty = match asking {
    true => nothing_held(receiver, room, &road).await?,
    false => vec![],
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

    if asking && bare(db, room, line.message_id).await? {
      match refill(receiver, room, &road, line.message_id, line.sent_at).await {
        Ok((files, answer)) => {
          reached.files = files;

          if let Some(answer) = answer {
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

  let mut refilled = vec![];

  for line in empty {
    let mut reached = Refilled {
      message: line.message_id,
      sent_at: line.sent_at,
      files: vec![],
      outcome: None,
      reason: None,
    };

    if asked.dry_run {
      refilled.push(reached);
      continue;
    }

    match refill(receiver, room, &road, line.message_id, line.sent_at).await {
      Ok((files, answer)) => {
        reached.files = files;

        if let Some(answer) = answer {
          reached.outcome = Some(answer.outcome);
          reached.reason = answer.reason;
        }
      }
      Err((why, lost)) => match lost {
        Some(why) => {
          unreached = Some(why);
          refilled.push(reached);
          break;
        }
        None => return Err(why),
      },
    }

    receiver.news().message(room, line.message_id);
    refilled.push(reached);
  }

  let reheard = hearing_again(receiver, room, &notes, asked.dry_run).await?;

  Ok(LineMends {
    room,
    dry_run: asked.dry_run,
    rows,
    refilled,
    reheard,
    unreached,
  })
}
