//! Whether words a person said over a supervisor's line are meant to stop it (docs/messages.md, 「The talk of
//! several」).

use std::time::Duration;

use receiver_ports::models::Verdict;

use super::addressed::Exchange;
use super::{Group, mesh, policy, turns, words};
use crate::all;
use crate::chat::live;
use crate::receiver::Receiver;
use crate::receiver::wake::agents::{Designated, names_word};

/// The feature whose agent judges.
const FEATURE: &str = "talk-listener";

// The line the words were said over, and who speaks and hears them.
struct Aimed {
  line: i64,
  // The number the room keeps that line under.
  kept_as: i64,
  opened_after: Option<i64>,
  words: String,
  speaker: Voice,
  others: Vec<Voice>,
  person: String,
  seated: Vec<String>,
  people: Vec<String>,
  said: String,
  began: i64,
  // The person's own parts said with more to come, which are no lines before.
  pieces: Vec<i64>,
}

struct Voice {
  name: String,
  agent: Designated,
}

/// The words `seat`'s person said from `began` to `ended`, and the line of the talk they stopped. None where no line
/// sounded as they spoke, so nothing was judged.
pub async fn spoken_over(
  receiver: &Receiver,
  room: i64,
  seat: u32,
  heard: &str,
  (began, ended): (i64, i64),
) -> Option<Option<live::Cut>> {
  let aimed = aimed(receiver, room, seat, heard, (began, ended)).await?;
  let stops = stops(receiver, room, seat, &aimed).await;

  Some(stops.then(|| turns::cut(receiver, room, aimed.line, (aimed.began, ended))).flatten())
}

async fn aimed(
  receiver: &Receiver,
  room: i64,
  seat: u32,
  heard: &str,
  (began, ended): (i64, i64),
) -> Option<Aimed> {
  let state = receiver.group_talks().state(room)?;
  let far = receiver.group_talks().far(room);
  let found = receiver.group_talks().with(room, |group: &mut Group| {
    let pieces = words::pending(group, seat);
    let began = pieces.first().map_or(began, |piece| piece.sent_at);
    let line = group
      .air
      .given_way()
      .or_else(|| mesh::given_way(group))
      .or_else(|| group.echoes.latest_line(began, ended))?;
    let (by, words) = group.echoes.said_of(line)?;

    let kept_as = mesh::kept_as(group, line).unwrap_or(line);

    Some((line, kept_as, by, words, began, pieces))
  });
  let (line, kept_as, by, spoken, began, pieces) = found.flatten()?;
  let listed = receiver.agents().await.ok();
  let mut voices = Vec::new();

  for held in state.seats.iter().filter(|seat| seat.sits()) {
    let Some(agent) = &held.agent else { continue };
    let found = listed.as_ref().and_then(|listed| listed.agents.iter().find(|one| &one.name == agent));
    let Some(found) = found else { continue };

    voices.push((held.id, held.name.clone(), Designated::of(found, "")));
  }

  for one in far.iter().filter(|one| one.linked && one.theirs.agent.is_some()) {
    let agent = Designated::called(one.key(), one.theirs.called.clone());

    voices.push((one.seat, one.theirs.name.clone(), agent));
  }

  let at = voices.iter().position(|(id, ..)| *id == by)?;
  let mut voices: Vec<Voice> = voices.into_iter().map(|(_, name, agent)| Voice { name, agent }).collect();
  let speaker = voices.remove(at);
  let persons = state.people().map(|one| (one.id, one.name.clone())).chain(
    far
      .iter()
      .filter(|one| one.theirs.agent.is_none())
      .map(|one| (one.seat, one.theirs.name.clone())),
  );
  let persons: Vec<(u32, String)> = persons.collect();
  let person = persons.iter().find(|(id, _)| *id == seat).map(|(_, name)| name.clone())?;
  let mut said: Vec<&str> = pieces.iter().filter_map(words::words_of).collect();

  said.push(heard.trim());

  Some(Aimed {
    line,
    kept_as,
    opened_after: state.opened_after,
    words: spoken,
    speaker,
    others: voices,
    person,
    people: persons.iter().filter(|(id, _)| *id != seat).map(|(_, name)| name.clone()).collect(),
    seated: persons.into_iter().map(|(_, name)| name).collect(),
    said: said.join(" "),
    began,
    pieces: pieces.iter().map(|piece| piece.message_id).collect(),
  })
}

// A call by name settles it; else the model judges, and where it cannot, only an exchange under way stops the line.
async fn stops(receiver: &Receiver, room: i64, seat: u32, aimed: &Aimed) -> bool {
  if aimed.speaker.agent.called_at(&aimed.said).is_some() {
    return true;
  }

  if aimed.others.iter().any(|voice| voice.agent.called_at(&aimed.said).is_some()) {
    return false;
  }

  let why = match &receiver.units().models {
    Some(models) => {
      let judged = async {
        let asked = asked(receiver, room, aimed).await;

        models.verdict(FEATURE, &policy().judge, &asked).await
      };

      match tokio::time::timeout(Duration::from_millis(policy().judge_wait_ms), judged).await {
        Ok(Ok(verdict)) => return verdict == Verdict::Stop,
        Ok(Err(why)) => why.to_string(),
        Err(_) => "the judgement was not answered in time".to_owned(),
      }
    }
    None => "the model gateway has no key here".to_owned(),
  };

  eprintln!("chat {room}: whether words are meant for the line sounding was not judged: {why}");

  exchanging(receiver, room, seat, aimed).await
}

async fn exchanging(receiver: &Receiver, room: i64, seat: u32, aimed: &Aimed) -> bool {
  let said = aimed.said.to_lowercase();

  if aimed.people.iter().any(|person| names_word(&said, &person.to_lowercase())) {
    return false;
  }

  let exchange = words::exchanged(receiver, room, seat).await;

  exchange
    .as_ref()
    .map(|(agent, at)| Exchange { agent, at: *at })
    .is_some_and(|exchange| {
      exchange.agent == aimed.speaker.agent.name && aimed.began - exchange.at <= policy().follow_ms
    })
}

// What the judge is shown.
async fn asked(receiver: &Receiver, room: i64, aimed: &Aimed) -> String {
  let speaker = &aimed.speaker.name;
  let assistants = aimed.others.iter().map(|voice| format!("{} (assistant)", voice.name));
  let names = aimed.seated.iter().cloned().chain(assistants).collect::<Vec<_>>().join(", ");
  let before = lines_before(receiver, room, aimed).await;

  format!(
    "Speaking now: {speaker} (assistant)\nPeople: {names}\nLines before:\n{before}{speaker} is saying: {}\n{} said meanwhile: {}",
    aimed.words, aimed.person, aimed.said
  )
}

// The talk's latest lines before the one sounding, one to a line of the text.
async fn lines_before(receiver: &Receiver, room: i64, aimed: &Aimed) -> String {
  let rows = all(
    receiver.db(),
    r#"SELECT "message_id", "agent_name", "sender_name", "transcript", "text" FROM "messages"
       WHERE "chat_id" = $1 AND "deleted_at" IS NULL AND ("agent_name" IS NULL OR "kind" = $3)
         AND "message_id" <> $4
         AND "rowid" > COALESCE((SELECT "rowid" FROM "messages" WHERE "chat_id" = $1 AND "message_id" = $2 LIMIT 1), 0)
       ORDER BY "sent_at" DESC, "rowid" DESC LIMIT $5"#,
    vec![
      room.into(),
      aimed.opened_after.into(),
      live::SAID.into(),
      aimed.kept_as.into(),
      (policy().judge_lines_before + aimed.pieces.len() as i64).into(),
    ],
  )
  .await
  .unwrap_or_default();
  let mut lines: Vec<String> = rows
    .iter()
    .filter(|row| {
      row
        .try_get::<i64>("", "message_id")
        .is_ok_and(|message| !aimed.pieces.contains(&message))
    })
    .filter_map(|row| {
      let agent = row.try_get::<Option<String>>("", "agent_name").ok()?;
      let name = match agent {
        Some(agent) => std::iter::once(&aimed.speaker)
          .chain(&aimed.others)
          .find(|voice| voice.agent.name == agent)
          .map_or(agent, |voice| voice.name.clone()),
        None => row.try_get("", "sender_name").ok()?,
      };
      let transcript = row.try_get::<Option<String>>("", "transcript").ok()?;
      let words = transcript.or_else(|| row.try_get("", "text").ok())?;

      Some(format!("{name}: {words}\n"))
    })
    .take(usize::try_from(policy().judge_lines_before).unwrap_or_default())
    .collect();

  lines.reverse();
  lines.concat()
}
