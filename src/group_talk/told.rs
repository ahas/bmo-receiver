//! What a seated supervisor's session is told of the talk: who sits in it and by what rules, and, with its next
//! send, the lines it was given no turn on.

use receiver_policy::chat_round::{CHAT_ROUND, GroupLane};
use receiver_policy::fill_marks;

use super::{Composed, Far, Group, Seat, State, addressed::Forwardness};
use crate::chat::shape::Reading;
use crate::chat::unsure;
use crate::receiver::{Inbound, Receiver, rows};
use crate::{Fault, all};

fn policy() -> &'static GroupLane {
  &CHAT_ROUND.group_lane
}

/// A line of the room handed to `agent`'s session as words, which no later note of the talk repeats.
pub fn took(receiver: &Receiver, room: i64, agent: &str, message: i64) {
  receiver.group_talks().with(room, |group| {
    if let Some(seat) = group.state.supervisor_mut(agent) {
      seat.handed.insert(message);
    }
  });
}

fn seat_line(state: &State, seat: &Seat) -> String {
  match &seat.agent {
    None if seat.guest.is_some() => fill_marks(&policy().guest, &[("name", &seat.name)]),
    None => fill_marks(&policy().person, &[("name", &seat.name)]),
    Some(_) => {
      let owner = seat.account.and_then(|account| state.person(account)).map(|owner| &owner.name);

      match owner.or(seat.owner.as_ref()) {
        Some(owner) => fill_marks(&policy().supervisor_of, &[("name", &seat.name), ("owner", owner)]),
        None => fill_marks(&policy().supervisor, &[("name", &seat.name)]),
      }
    }
  }
}

// Another server's seat, as this server's own are told.
fn far_line(far: &Far) -> String {
  let name = far.theirs.name.as_str();

  match (&far.theirs.agent, &far.theirs.owner) {
    (None, _) => fill_marks(&policy().person, &[("name", name)]),
    (Some(_), Some(owner)) => fill_marks(&policy().supervisor_of, &[("name", name), ("owner", owner)]),
    (Some(_), None) => fill_marks(&policy().supervisor, &[("name", name)]),
  }
}

/// The lines a session new to the talk is opened with: the rules, who sits and how much this one speaks up.
pub async fn opening(receiver: &Receiver, room: i64, agent: &str) -> Vec<String> {
  let Some(state) = receiver.group_talks().state(room) else { return Vec::new() };
  let forwardness = super::words::forwardness_of(receiver, agent).await;
  let mut sits: Vec<String> = state
    .seats
    .iter()
    .filter(|seat| seat.sits())
    .map(|seat| seat_line(&state, seat))
    .collect();

  sits.extend(receiver.group_talks().far(room).iter().map(far_line));
  let said = policy();
  let speaks = match forwardness {
    Forwardness::Asked => &said.forward_asked,
    Forwardness::Pauses => &said.forward_pauses,
    Forwardness::Free => &said.forward_free,
  };
  let you = state.supervisor(agent).map_or(agent, |seat| seat.name.as_str());

  // What has passed is told with these lines, so the next note starts from here.
  receiver.group_talks().with(room, |group| {
    let events = group.state.events.len();

    group.composed.insert(
      agent.to_owned(),
      Composed {
        mark: None,
        lines: Vec::new(),
        events,
      },
    );
  });

  vec![
    fill_marks(&said.intro, &[("room", &room.to_string()), ("you", you), ("seats", &sits.join(", "))]),
    said.rules.clone(),
    speaks.clone(),
  ]
}

/// The lock a part of the room's talk is kept and handed under.
pub fn order(receiver: &Receiver, room: i64) -> Option<std::sync::Arc<tokio::sync::Mutex<()>>> {
  receiver.group_talks().with(room, |group| group.order.clone())
}

/// What was said in the room that `agent`'s session was given no turn on, with who came and went; none where
/// nothing has passed. It counts as told once [`told`] says its send went in. `unhanded` names the words yet to be
/// handed to the session, which these lines leave out.
pub async fn unheard(
  receiver: &Receiver,
  room: i64,
  agent: &str,
  unhanded: &(dyn Fn() -> Vec<i64> + Sync),
) -> Result<Option<String>, Fault> {
  let Some((seat, events, opened_after)) = receiver
    .group_talks()
    .with(room, |group| {
      group
        .state
        .supervisor(agent)
        .cloned()
        .map(|seat| (seat, group.state.events.clone(), group.state.opened_after))
    })
    .flatten()
  else {
    return Ok(None);
  };
  // A part is kept and handed to the room under this lock, so none is read here and missed among those waiting.
  let order = order(receiver, room);
  let ordered = match &order {
    Some(order) => Some(order.lock().await),
    None => None,
  };
  let db = receiver.db();
  let after = seat.heard.or(opened_after);
  let passed = match after {
    Some(after) => rows::messages_after(db, room, after, "").await?,
    None => rows::recent_messages(db, room, u64::MAX, "").await?,
  };
  let own: Vec<i64> = all(
    db,
    r#"SELECT "message_id" FROM "messages" WHERE "chat_id" = $1 AND "agent_name" = $2
         AND "rowid" > COALESCE((SELECT "rowid" FROM "messages" WHERE "chat_id" = $1 AND "message_id" = $3 LIMIT 1), 0)"#,
    vec![room.into(), agent.into(), after.into()],
  )
  .await?
  .iter()
  .map(|row| row.try_get("", "message_id"))
  .collect::<Result<_, _>>()?;
  let unhanded = unhanded();

  drop(ordered);

  let quiet = unsure::unwoken_sounds(db, room, &passed).await?;
  let missed: Vec<Inbound> = passed
    .iter()
    .filter(|line| {
      let id = line.message_id;

      !seat.handed.contains(&id) && !unhanded.contains(&id) && !own.contains(&id) && !quiet.contains(&id)
    })
    .cloned()
    .collect();
  let ids: Vec<i64> = passed.iter().map(|line| line.message_id).collect();
  let mut lines = events.get(seat.events_heard..).unwrap_or_default().to_vec();

  lines.extend(Reading { receiver }.lines(&missed).await?);

  let composed = Composed {
    mark: rows::mark_of(db, room, Some(&ids)).await?,
    lines: ids,
    events: events.len(),
  };

  receiver
    .group_talks()
    .with(room, |group| group.composed.insert(agent.to_owned(), composed));

  Ok((!lines.is_empty()).then(|| format!("{}\n{}", policy().heard_head, lines.join("\n"))))
}

/// `agent`'s send went in, so what its note carried counts as told.
pub async fn told(receiver: &Receiver, room: i64, agent: &str) {
  let state = receiver.group_talks().with(room, |group: &mut Group| {
    let composed = group.composed.remove(agent)?;
    let seat = group.state.supervisor_mut(agent)?;

    seat.events_heard = composed.events;

    if let Some(mark) = composed.mark {
      seat.heard = Some(mark);

      for line in composed.lines {
        seat.handed.remove(&line);
      }
    }

    Some(group.state.clone())
  });

  if let Some(Some(state)) = state
    && let Err(why) = super::save(receiver.db(), &state).await
  {
    eprintln!("chat {room}: what {agent} was told of the talk was not written down: {}", why.detail);
  }
}
