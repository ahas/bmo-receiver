//! Where the agent's work stands, told to the talk session from what the receiver and the units already hold, so
//! no working session is asked anything (docs/messages.md, 「Where the work stands」).

use std::time::Duration;

use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::fill_marks;

use super::elsewhere::cut;
use super::lane::Lane;
use super::loops::Seen;
use super::{other_work, standing};
use crate::receiver::Receiver;
use crate::{Fault, accounts, all};

/// The `[work]` lines for the talk in `room`, none where it may be told nothing: a room that may see all the
/// agent's work is told it with or without the exchange, another only its working session's, with the exchange.
pub async fn lines(
  receiver: &Receiver,
  room: i64,
  agent: &str,
  exchange: bool,
) -> Result<Option<String>, Fault> {
  let alone = accounts::holds_the_served_alone(receiver, agent, room).await;

  if !alone && !exchange {
    return Ok(None);
  }

  let said = &CHAT_ROUND.live_lane;
  let mut lines = match alone {
    true => other_work::lines(receiver, agent, &Lane::live(agent, room).key()).await?,
    false => vec![working_lane(receiver, room, agent).await?],
  };

  if lines.is_empty() {
    lines.push(said.work_idle.clone());
  }

  // Only a talk's first send waits on the items, bounded; a later one tells what was last read and reads behind it.
  let kept = receiver.talk_lanes().work_items(room, agent);
  let reading = {
    let receiver = receiver.clone();
    let agent = agent.to_owned();

    tokio::spawn(async move { read_items(&receiver, room, &agent).await })
  };

  match kept {
    Some(kept) => lines.extend(kept),
    None => match tokio::time::timeout(Duration::from_millis(said.work_items_wait_ms), reading).await {
      Ok(Ok(Some(items))) => lines.extend(items),
      _ => lines.push(said.work_items_unread.clone()),
    },
  }

  if exchange {
    lines.extend(handed(receiver, room, agent).await?);
  }

  Ok(Some(lines.join("\n")))
}

// What the room's working session does, by the loop's own rule, so a room it may not see is told only that it is
// busy.
async fn working_lane(receiver: &Receiver, room: i64, agent: &str) -> Result<String, Fault> {
  let said = &CHAT_ROUND.live_lane;
  let working = Lane::of_room(receiver.db(), agent, room).await?;

  Ok(match receiver.loops().doing_of(&working.key(), room) {
    Some(Seen::Open(chat, doing)) => {
      let title = crate::receiver::rows::chat_title(receiver.db(), chat).await?.unwrap_or_default();
      let tools: Vec<&str> = doing.tools.iter().map(|tool| tool.text.as_str()).collect();
      let marks = [
        ("state", doing.state),
        ("room", &chat.to_string()),
        ("title", &title),
        ("tools", &tools.join("; ")),
      ];

      fill_marks(&said.work_now, &marks)
    }
    Some(Seen::Elsewhere) => said.work_elsewhere.clone(),
    None => said.work_idle.clone(),
  })
}

// What the talk handed its working session that no round has done with.
async fn handed(receiver: &Receiver, room: i64, agent: &str) -> Result<Option<String>, Fault> {
  let said = &CHAT_ROUND.live_lane;
  let rows = all(
    receiver.db(),
    r#"SELECT "summary" FROM "instructions"
       WHERE "agent" = $1 AND "chat_id" = $2 AND "publisher" = $3 AND "lane" IS NULL AND "summary" IS NOT NULL
         AND "delivered_at" IS NULL ORDER BY "id""#,
    vec![agent.into(), room.into(), said.tag.as_str().into()],
  )
  .await?;
  let asked = rows
    .iter()
    .map(|row| row.try_get::<String>("", "summary"))
    .collect::<Result<Vec<_>, _>>()?;

  Ok((!asked.is_empty()).then(|| fill_marks(&said.work_handed, &[("asked", &asked.join("; "))])))
}

// The line of the items standing for the room, kept for its talk; none where they were not read.
async fn read_items(receiver: &Receiver, room: i64, agent: &str) -> Option<Option<String>> {
  let bound = receiver.answer_within();
  let standing = match tokio::time::timeout(bound, standing::read(receiver, agent, room)).await {
    Ok(Ok(standing)) => standing,
    Ok(Err(why)) => {
      eprintln!("chat {room}: where the work stands was not read: {why}");
      return None;
    }
    Err(_) => {
      eprintln!("chat {room}: where the work stands was not answered in {bound:?}");
      return None;
    }
  };
  let line = worded(standing);

  receiver.talk_lanes().keep_work_items(room, agent, &line);

  Some(line)
}

fn worded(standing: standing::Standing) -> Option<String> {
  let said = &CHAT_ROUND.live_lane;
  let words = &CHAT_ROUND.standing;
  let running = standing.in_progress.into_iter().map(|entry| {
    let role = entry.role.as_deref().unwrap_or("a role");
    let stand = fill_marks(&words.running, &[("role", role)]);

    (entry, stand)
  });
  let stopped = standing.stopped.into_iter().map(|entry| {
    let why = entry.why.as_deref().unwrap_or_default();
    let stand = fill_marks(&words.stopped, &[("why", why)]);

    (entry, stand)
  });
  let waiting = standing.not_started.into_iter().map(|entry| (entry, words.waiting.clone()));
  let finished = standing.finished.into_iter().map(|entry| (entry, words.finished.clone()));
  let items: Vec<String> = running
    .chain(stopped)
    .chain(waiting)
    .chain(finished)
    .take(said.work_items_most)
    .map(|(entry, stand)| {
      let title = cut(&entry.title, said.work_items_title_chars);
      let marks = [("item", &entry.item.to_string()[..]), ("title", &title), ("stand", &stand)];

      fill_marks(&said.work_item, &marks)
    })
    .collect();

  (!items.is_empty()).then(|| fill_marks(&said.work_items, &[("items", &items.join("; "))]))
}
