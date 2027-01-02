//! The first words of a talk's answer (docs/messages.md, 「The live talk」): as a part ends, a listener's reaction
//! of a few words is asked of a program beside the talk's session and said aloud at once, ahead of the session's
//! answer. An ask that brings nothing in time leaves the part answered as it is without one.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::fill_marks;
use receiver_policy::roads::ROADS;
use receiver_ports::agency::FirstWordsAsk;
use room_calls::sends::SpeakInput;
use serde_json::json;
use tokio::sync::watch;
use tokio::time::{Instant, timeout, timeout_at};

use super::conversation::Saying;
use super::lane::Lane;
use super::{live, output_language, spoken};
use crate::receiver::{Receiver, hearing};
use crate::{Fault, all, now_ms, one};

const GUIDANCE: &str = include_str!("../../deploy/guidance/first-words.md");

// The word the program answers where it has nothing to say.
const NONE: &str = "none";

// The asks of a talk kept for the parts and lines they belong to.
const KEPT: usize = 16;

/// First words heard said aloud: the part they open the answer to, the line they went out as, and when they were
/// asked for and came.
#[derive(Clone, Debug)]
pub struct Said {
  pub words: String,
  pub line: i64,
  pub part: i64,
  pub asked_at: i64,
  pub came_at: i64,
}

#[derive(Clone, Debug)]
enum State {
  Asking,
  Claimed,
  Said(Said),
  Unsaid,
}

#[derive(Debug)]
struct Ask {
  part: i64,
  deadline: Instant,
  asked_at: i64,
  state: watch::Sender<State>,
}

impl Ask {
  // Moves an ask still open for words to `to`.
  fn leave_asking(&self, to: State) -> bool {
    self.state.send_if_modified(|state| {
      let open = matches!(state, State::Asking);

      if open {
        *state = to;
      }

      open
    })
  }

  async fn settled(&self, bound: Duration) -> Option<Said> {
    let mut state = self.state.subscribe();
    let settled = state.wait_for(|state| matches!(state, State::Said(_) | State::Unsaid));

    match &*timeout(bound, settled).await.ok()?.ok()? {
      State::Said(said) => Some(said.clone()),
      _ => None,
    }
  }
}

// An ask whose task ends, however it does, is waited for no longer.
struct Closing(Arc<Ask>);

impl Drop for Closing {
  fn drop(&mut self) {
    self.0.state.send_if_modified(|state| {
      let open = matches!(state, State::Asking | State::Claimed);

      if open {
        *state = State::Unsaid;
      }

      open
    });
  }
}

#[derive(Debug, Default)]
struct Kept {
  asks: VecDeque<Arc<Ask>>,
  // The asks in a row that failed or came late.
  strikes: u32,
}

/// What a talk keeps of the first words asked for in it.
#[derive(Clone, Debug, Default)]
pub struct Asks(Arc<Mutex<Kept>>);

impl Asks {
  fn kept(&self) -> MutexGuard<'_, Kept> {
    self.0.lock().unwrap_or_else(PoisonError::into_inner)
  }

  // A new ask for the part, none where the talk asks no more.
  fn begin(&self, part: i64, bound: Duration) -> Option<Arc<Ask>> {
    let mut kept = self.kept();

    if kept.strikes >= CHAT_ROUND.live_lane.first_words_failures {
      return None;
    }

    let ask = Arc::new(Ask {
      part,
      deadline: Instant::now() + bound,
      asked_at: now_ms(),
      state: watch::Sender::new(State::Asking),
    });

    kept.asks.push_back(ask.clone());

    if kept.asks.len() > KEPT {
      kept.asks.pop_front();
    }

    Some(ask)
  }

  fn of(&self, part: i64) -> Option<Arc<Ask>> {
    self.kept().asks.iter().rev().find(|ask| ask.part == part).cloned()
  }

  fn claimed(&self) -> Vec<Arc<Ask>> {
    let kept = self.kept();

    kept
      .asks
      .iter()
      .filter(|ask| matches!(*ask.state.borrow(), State::Claimed))
      .cloned()
      .collect()
  }

  fn line(&self, line: i64) -> Option<Said> {
    self.kept().asks.iter().find_map(|ask| match &*ask.state.borrow() {
      State::Said(said) if said.line == line => Some(said.clone()),
      _ => None,
    })
  }

  // How an ask ended, counted; whether the talk stops asking by it.
  fn ended(&self, why: Option<Why>) -> bool {
    let mut kept = self.kept();

    match why {
      Some(Why::Late | Why::Failed) => {
        kept.strikes += 1;
        kept.strikes == CHAT_ROUND.live_lane.first_words_failures
      }
      Some(Why::Busy | Why::NotStanding | Why::Unread) => false,
      _ => {
        kept.strikes = 0;
        false
      }
    }
  }
}

// Why an ask brought no words to hear.
#[derive(Clone, Copy, Debug, strum::IntoStaticStr)]
#[strum(serialize_all = "kebab-case")]
enum Why {
  Late,
  Failed,
  Busy,
  NotStanding,
  // The part was not made out, so there was nothing to ask about.
  Unread,
  // The program had nothing to say.
  None,
  // Newer words came, he speaks on, or the talk is over.
  Newer,
  Speaking,
  Over,
  // The words could not be voiced or sent, or are held for newer ones.
  Unsaid,
  Held,
}

/// Asks for the first words of the answer to the part `message`, the talk's latest, whose speech ran up to
/// `ended`: whether an ask is on its way.
pub fn ask(receiver: &Receiver, talk: &Arc<live::Talk>, message: i64, ended: i64) -> bool {
  let (room, agent) = (talk.room, talk.supervisor.as_str());
  let lanes = receiver.talk_lanes();
  let Some(within) = receiver.first_words_within() else { return false };

  // Who of several speaks first is not settled here, and held lines are decided on before anything new is said.
  if receiver.group_talks().seats(room, agent)
    || !lanes.answers(room, agent)
    || !talk.floor.held().is_empty()
  {
    return false;
  }

  let (Some(session), Some(asks)) = (lanes.session(room, agent), lanes.first_words(room, agent)) else {
    return false;
  };
  let slack = Duration::from_millis(CHAT_ROUND.live_lane.first_words_slack_ms);
  let Some(ask) = asks.begin(message, within + slack) else { return false };
  let (receiver, talk) = (receiver.clone(), talk.clone());
  let going = receiver.sends().going();

  tokio::spawn(async move {
    let _going = going;
    let _closing = Closing(ask.clone());
    let came = attempt(&receiver, &talk, &session.id, &ask, within, ended).await;
    let why = came.as_ref().err().copied();
    let room = talk.room;

    eprintln!(
      "chat {room}: first words {}",
      json!({
        "messageId": ask.part,
        "said": came.is_ok(),
        "why": why.map(<&str>::from),
        "askedAt": ask.asked_at,
        "at": now_ms(),
      })
    );

    if asks.ended(why) {
      let most = CHAT_ROUND.live_lane.first_words_failures;

      eprintln!("chat {room}: first words are asked no more in this talk, {most} in a row failed or late");
    }

    if let Ok(said) = came {
      ask.state.send_replace(State::Said(said));
    }
  });

  true
}

async fn attempt(
  receiver: &Receiver,
  talk: &live::Talk,
  session: &str,
  ask: &Ask,
  within: Duration,
  ended: i64,
) -> Result<Said, Why> {
  let room = talk.room;
  let prompt = match prompt(receiver, talk, ask.part).await {
    Ok(prompt) => prompt.ok_or(Why::Unread)?,
    Err(why) => {
      eprintln!("chat {room}: the lines for the first words were not read: {}", why.detail);

      return Err(Why::Failed);
    }
  };
  let asked = asking(prompt, within);
  let agency = receiver.units().agency.clone();
  let answer = match timeout_at(ask.deadline, agency.first_words(session, &asked)).await {
    Err(_) => return Err(Why::Late),
    Ok(Err(why)) => {
      eprintln!("chat {room}: the first words were not answered: {why}");

      return Err(Why::Failed);
    }
    Ok(Ok(answer)) => answer,
  };
  let words = answer.text.map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "));
  let Some(words) = words.filter(|words| !words.is_empty()) else {
    return Err(match answer.why.as_deref() {
      Some("late") => Why::Late,
      Some("busy") => Why::Busy,
      Some("not-standing") => Why::NotStanding,
      _ => Why::Failed,
    });
  };

  let said = words.trim_matches(|one: char| !one.is_alphanumeric());

  if said.is_empty() || said.eq_ignore_ascii_case(NONE) {
    return Err(Why::None);
  }

  let came_at = now_ms();

  passable(receiver, talk, ask.part, ended)?;

  if !ask.leave_asking(State::Claimed) {
    return Err(Why::Late);
  }

  let line = say(receiver, talk, ask.part, &words).await?;

  Ok(Said {
    words,
    line,
    part: ask.part,
    asked_at: ask.asked_at,
    came_at,
  })
}

fn passable(receiver: &Receiver, talk: &live::Talk, part: i64, ended: i64) -> Result<(), Why> {
  let (room, agent) = (talk.room, talk.supervisor.as_str());
  let standing = receiver.live_talks().talk_in(room, agent);

  if !standing.is_some_and(|standing| standing.floor.same(&talk.floor))
    || !receiver.talk_lanes().answers(room, agent)
  {
    return Err(Why::Over);
  }

  if talk.floor.latest().is_some_and(|(latest, _)| latest != part) {
    return Err(Why::Newer);
  }

  if talk.floor.speaks_since().is_some_and(|since| since > ended) {
    return Err(Why::Speaking);
  }

  Ok(())
}

fn asking(prompt: String, within: Duration) -> FirstWordsAsk {
  FirstWordsAsk {
    system: GUIDANCE.to_owned(),
    prompt,
    within_ms: within.as_millis() as u64,
  }
}

// What the ask says of the part: the language to say it in, the room's latest lines, its words and whether they
// may be written down wrong; none for a part not made out.
async fn prompt(receiver: &Receiver, talk: &live::Talk, part: i64) -> Result<Option<String>, Fault> {
  let lane = &CHAT_ROUND.live_lane;
  let db = receiver.db();
  let read = one(
    db,
    r#"SELECT "transcript", "live"::jsonb ->> 'languageClear' AS "clear" FROM "messages"
       WHERE "chat_id" = $1 AND "message_id" = $2"#,
    vec![talk.room.into(), part.into()],
  )
  .await?;
  let Some(read) = read else { return Ok(None) };
  let Some(words) = read.try_get::<Option<String>>("", "transcript")? else {
    return Ok(None);
  };
  let misheard = read.try_get::<Option<String>>("", "clear")?.as_deref() == Some("false");
  let rows = all(
    db,
    r#"SELECT "message_id", "agent_name", "text", "transcript" FROM "messages"
       WHERE "chat_id" = $1 AND "message_id" <> $2 AND "deleted_at" IS NULL
         AND ("kind" IS NULL OR "kind" IN ($3, $4))
       ORDER BY "sent_at" DESC, "rowid" DESC LIMIT $5"#,
    vec![
      talk.room.into(),
      part.into(),
      live::LIVE.into(),
      live::SAID.into(),
      (lane.first_words_lines as i64).into(),
    ],
  )
  .await?;
  let mut lines = Vec::with_capacity(rows.len());

  for row in rows.iter().rev() {
    let mine = row
      .try_get::<Option<String>>("", "agent_name")?
      .is_some_and(|name| name == talk.supervisor);
    let text: String = row.try_get("", "text")?;
    let heard: Option<String> = row.try_get("", "transcript")?;
    let said = match heard {
      Some(heard) if !mine => heard,
      _ if text == ROADS.marks.voice || text == ROADS.marks.picture => continue,
      _ => hearing::unmarked(db, talk.room, row.try_get("", "message_id")?, text).await?,
    };
    let line = match mine {
      true => &lane.first_words_mine,
      false => &lane.first_words_theirs,
    };

    lines.push(fill_marks(line, &[("words", &said)]));
  }

  let voice = output_language::of(receiver, &talk.supervisor).await.voice;
  let language = voice
    .map(|held| held.code().to_owned())
    .or_else(|| receiver.talk_lanes().language(talk.room, &talk.supervisor))
    .unwrap_or_else(|| lane.first_words_language.clone());

  let mut prompt = fill_marks(
    &lane.first_words_prompt,
    &[("language", &language), ("lines", &lines.join("\n")), ("words", &words)],
  );

  if misheard {
    prompt.push('\n');
    prompt.push_str(&lane.first_words_misheard);
  }

  Ok(Some(prompt))
}

// The words said aloud on the talk's own lane, answered with the line they went out as.
async fn say(receiver: &Receiver, talk: &live::Talk, part: i64, words: &str) -> Result<i64, Why> {
  let (room, agent) = (talk.room, talk.supervisor.as_str());
  let conversations = receiver
    .runner()
    .and_then(|runner| runner.lane(&Lane::live(agent, room).key()))
    .ok_or(Why::Over)?;
  let input = SpeakInput {
    chat: Some(room),
    via: None,
    text: words.to_owned(),
    spoken: None,
    language: None,
    emotion: None,
    reply_to: None,
    as_is: Vec::new(),
    laughs: None,
    cries: None,
    alerts: Vec::new(),
    about: None,
    urgent: false,
  };
  let voice = output_language::of(receiver, agent).await.voice;
  let called_at = now_ms();
  // A round of its own, so a line held once here takes nothing from the answer's.
  let round = (Some(format!("first-words:{part}")), None);
  let spoken = spoken::said_aloud(receiver, agent, room, &input, voice, round).await.map_err(|why| {
    eprintln!("chat {room}: the first words were not voiced: {}", why.code.unwrap_or_default());

    Why::Unsaid
  })?;
  let said = Saying {
    words: input.text,
    send: None,
    reply_to: None,
    via: None,
    spoken: Some(spoken::Spoken {
      called_at: Some(called_at),
      ..spoken
    }),
    unread: Vec::new(),
  };

  match conversations.say(&conversations, room, room, said).await {
    Ok(sent) => sent.message_id.ok_or(Why::Held),
    Err(why) => {
      eprintln!("chat {room}: the first words were not sent: {why}");

      Err(Why::Unsaid)
    }
  }
}

/// The first words said aloud for the part `message`, waited for up to the ask's own bound; none where none were
/// asked for or none are heard.
pub async fn said(receiver: &Receiver, room: i64, agent: &str, message: i64) -> Option<String> {
  let ask = receiver.talk_lanes().first_words(room, agent)?.of(message)?;
  let mut state = ask.state.subscribe();
  let open = state.wait_for(|state| !matches!(state, State::Asking));

  if timeout_at(ask.deadline, open).await.is_err() {
    ask.leave_asking(State::Unsaid);
  }

  ask.settled(receiver.speech_within()).await.map(|said| said.words)
}

/// The first words that went out as the line `message` of the talk named `talk`, where that line is such.
pub async fn line(receiver: &Receiver, room: i64, talk: &str, message: i64) -> Option<Said> {
  let talk = receiver.live_talks().named(talk)?;
  let asks = receiver.talk_lanes().first_words(room, &talk.supervisor)?;

  // A line may be told as sounding before its saying has returned.
  for ask in asks.claimed() {
    ask.settled(receiver.speech_within()).await;
  }

  asks.line(message)
}

/// Stands the program of the talk's session ahead of its first ask.
pub fn warm(receiver: &Receiver, room: i64, agent: &str, session: &str) {
  if receiver.first_words_within().is_none() || receiver.group_talks().seats(room, agent) {
    return;
  }

  let asked = asking(CHAT_ROUND.live_lane.first_words_warm.clone(), Duration::ZERO);
  let (agency, session) = (receiver.units().agency.clone(), session.to_owned());
  let going = receiver.sends().going();

  tokio::spawn(async move {
    let _going = going;

    if let Err(why) = agency.first_words(&session, &asked).await {
      eprintln!("chat {room}: the program for the first words was not stood: {why}");
    }
  });
}
