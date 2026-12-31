//! Whether words a person said over a supervisor's line are meant to stop it (docs/messages.md, 「The talk of
//! several」).

use std::time::Duration;

use receiver_policy::roads::ROADS;
use receiver_ports::models::Verdict;

use super::addressed::Exchange;
use super::mesh::LineName;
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

// A supervisor of the talk: the name its seat shows and the key it is known by, with what it is called where
// another server told it.
struct Voice {
  name: String,
  key: String,
  called: Option<Vec<String>>,
}

/// What words said over a line did.
#[derive(Default)]
pub struct Judged {
  /// The supervisor they stopped.
  pub stopped: Option<Stopped>,
  /// The line cut, where it still played.
  pub cut: Option<live::Cut>,
}

/// A supervisor words stopped.
pub struct Stopped {
  /// The key it is known by here.
  pub key: String,
  // Its line as every server names it, and the moment the words were said, for the other servers.
  told: Option<((LineName, u32), (i64, i64))>,
  // Its line and how far it was heard, where its words had not come to be marked with the cut.
  unmarked: Option<(LineName, f64)>,
}

/// The words that stopped `stopped` kept as the message `words`: the other servers told under that number, and
/// the words marked with the cut where the line's own words came before them or come later.
pub async fn kept_as(receiver: &Receiver, room: i64, stopped: &Stopped, words: i64) {
  receiver.group_talks().with(room, |group| {
    if let Some((stops, span)) = &stopped.told {
      mesh::stopped(group, stops, *span, Some(words));
    }

    if let Some((line, seconds)) = &stopped.unmarked {
      mesh::awaits_text(group, line.clone(), words, *seconds);
    }
  });
  mesh::mark_cuts(receiver, room).await;
}

/// The words `seat`'s person said from `began` to `ended`, judged, and the line of the talk they stop stopped. None
/// where no line sounded as they spoke, so nothing was judged.
pub async fn spoken_over(
  receiver: &Receiver,
  room: i64,
  seat: u32,
  heard: &str,
  (began, ended): (i64, i64),
) -> Option<Judged> {
  let aimed = aimed(receiver, room, seat, heard, (began, ended)).await?;

  if !stops(receiver, room, seat, &aimed).await {
    return Some(Judged::default());
  }

  let span = (aimed.began, ended);
  let (of, speaker) = (aimed.line, &aimed.speaker);
  let (cut, unmarked) = match speaker.called {
    None => (turns::stop(receiver, room, &speaker.key, of, span).await, None),
    Some(_) => far_cut(receiver, room, of, aimed.began).await,
  };

  let told = receiver.group_talks().with(room, |group| {
    let stops = mesh::stops_of(group, of)?;

    mesh::stopped(group, &stops, span, None);
    Some((stops, span))
  });

  Some(Judged {
    stopped: Some(Stopped {
      key: speaker.key.clone(),
      told: told.flatten(),
      unmarked,
    }),
    cut,
  })
}

// Another server's line cut, or what is left to mark once its words come. Its length is known to that server
// alone.
async fn far_cut(
  receiver: &Receiver,
  room: i64,
  of: i64,
  began: i64,
) -> (Option<live::Cut>, Option<(LineName, f64)>) {
  let Some(far) = mesh::cut(receiver, room, of, began) else { return (None, None) };
  let Some((message_id, words)) = far.kept else {
    return (None, Some((far.line, far.seconds)));
  };
  let cut = live::Cut {
    message_id,
    seconds: far.seconds,
    at: None,
  };

  (Some(live::placed(receiver.db(), room, cut, &words, None).await), None)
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
      .or_else(|| group.echoes.latest_line(began, ended))
      // A line waiting for more of its sound is not over, though nothing of it sounded as they spoke.
      .or_else(|| group.air.still_said(ended))
      .or_else(|| mesh::still_said(group, ended))?;
    let (by, words) = group.echoes.said_of(line)?;

    let kept_as = mesh::kept_as(group, line).unwrap_or(line);

    Some((line, kept_as, by, words, began, pieces))
  });
  let (line, kept_as, by, spoken, began, pieces) = found.flatten()?;
  let mut voices = Vec::new();

  for held in state.seats.iter().filter(|seat| seat.sits()) {
    let Some(agent) = &held.agent else { continue };
    let voice = Voice {
      name: held.name.clone(),
      key: agent.clone(),
      called: None,
    };

    voices.push((held.id, voice));
  }

  for one in far.iter().filter(|one| one.linked && one.theirs.agent.is_some()) {
    let voice = Voice {
      name: one.theirs.name.clone(),
      key: one.key(),
      called: Some(one.theirs.called.clone()),
    };

    voices.push((one.seat, voice));
  }

  let at = voices.iter().position(|(id, _)| *id == by)?;
  let mut voices: Vec<Voice> = voices.into_iter().map(|(_, voice)| voice).collect();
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

// The words judged within `judge_wait_ms`; where they cannot be, only an exchange under way stops the line.
async fn stops(receiver: &Receiver, room: i64, seat: u32, aimed: &Aimed) -> bool {
  let wait = Duration::from_millis(policy().judge_wait_ms);
  let why = match tokio::time::timeout(wait, judged(receiver, room, aimed)).await {
    Ok(Ok(stops)) => return stops,
    Ok(Err(why)) => why,
    Err(_) => "the judgement was not answered in time".to_owned(),
  };

  eprintln!("chat {room}: whether words are meant for the line sounding was not judged: {why}");

  exchanging(receiver, room, seat, aimed).await
}

// A call by name settles it; else the model judges.
async fn judged(receiver: &Receiver, room: i64, aimed: &Aimed) -> Result<bool, String> {
  let listed = receiver.agents().await.map_err(|why| format!("the agents were not listed: {why}"))?;
  let called = |voice: &Voice| {
    let agent = match &voice.called {
      Some(names) => Some(Designated::called(voice.key.clone(), names.clone())),
      None => listed
        .agents
        .iter()
        .find(|one| one.name == voice.key)
        .map(|one| Designated::of(one, "")),
    };

    agent.is_some_and(|agent| agent.called_at(&aimed.said).is_some())
  };

  if called(&aimed.speaker) {
    return Ok(true);
  }

  if aimed.others.iter().any(called) {
    return Ok(false);
  }

  let models = receiver.units().models.as_ref().ok_or("the model gateway has no key here")?;
  let asked = asked(receiver, room, aimed).await;
  let verdict = models.verdict(FEATURE, &policy().judge, &asked).await.map_err(|why| why.to_string())?;

  Ok(verdict == Verdict::Stop)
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
      exchange.agent == aimed.speaker.key && aimed.began - exchange.at <= policy().follow_ms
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
         AND "message_id" <> $4 AND COALESCE("transcript", "text") NOT IN ('', $6, $7)
         AND "rowid" > COALESCE((SELECT "rowid" FROM "messages" WHERE "chat_id" = $1 AND "message_id" = $2 LIMIT 1), 0)
       ORDER BY "sent_at" DESC, "rowid" DESC LIMIT $5"#,
    vec![
      room.into(),
      aimed.opened_after.into(),
      live::SAID.into(),
      aimed.kept_as.into(),
      (policy().judge_lines_before + aimed.pieces.len() as i64).into(),
      ROADS.marks.voice.as_str().into(),
      ROADS.marks.picture.as_str().into(),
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
          .find(|voice| voice.key == agent)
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
