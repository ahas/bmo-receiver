//! An answer said aloud (docs/voiced-notices.md, 「An answer said aloud」): an agent's round asks with `speak` that
//! its own words go out as a voice note in the agent's own voice. The voice engine speaks them as a briefing of the
//! kind `speech`, the agent speaking as itself, which a listener showing the speaker plays, and the note goes out
//! on the room's road with the words beside it, the same send every other `say` of the round makes. Said in a
//! live talk, it stays on the room's record and reaches no chat service.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use receiver_codes::{Code, SendRefusal};
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::fill_marks;
use receiver_policy::voice_briefing::VOICE_BRIEFING;
use receiver_ports::http::PortFailure;
use receiver_ports::speech::{
  Briefing, BriefingAlert, Conversion, NewBriefing, NewConversion, SpeechEngine,
};
use room_calls::output_language::{Language, foreign};
use room_calls::sends::{AlertMark, SpeakInput};

use super::alerts::{Words, planned};
use super::briefing::voice_of;
use super::instructions::{self, Addressed, Queued};
use super::output_language::{UNSPOKEN_LANGUAGE, converted, of_line};
use super::talk_floor;
use crate::form::{outgoing, strip_prompt_scaffolding};
use crate::group_talk::turns;
use crate::receiver::Receiver;
use crate::roads::Road;

/// The kind of briefing an answer said aloud is: the agent speaking as itself in a room.
pub const SPEECH: &str = "speech";

/// The engine's codes for a line its check refuses as given.
const REFUSED_LINES: [&str; 2] = ["unconverted-run", UNSPOKEN_LANGUAGE];

/// The engine's code for a request it cannot read, which refuses the line where the caller named its language.
const BAD_REQUEST: &str = "bad-request";

/// The engine's code for a line that holds nothing to say once its laughter and crying are left out.
pub(super) const NOTHING_SAID: &str = "nothing-said";

/// The code of a speech whose engine is not named, is not reached or gives no answer that can be read.
const UNREACHABLE: &str = "unreachable";

/// The code of a speech the engine took and then failed to make.
const SPEAKING_FAILED: &str = "speaking-failed";

/// The code of a speech that did not end within the policy's bound.
const SPEECH_SLOW: &str = "speech-slow";

/// The kind of the instruction telling an agent its words were not said aloud, each agent's its own.
const UNSAID_KIND: &str = "speech-unsaid";

/// The unit that instruction is published by.
const UNSAID_PUBLISHER: &str = "voice";

/// How a round's answer goes out said aloud: the emotion it is said with, where the round named one, the spoken
/// words the caller wrote, the language the engine is named, the words said `instead` of written words that are not
/// in the language the agent's voice is held to, and the notification sounds its agent marked it with. The words and
/// the language stood to the engine's check when the call was made.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spoken {
  pub emotion: Option<String>,
  pub words: Option<String>,
  pub language: Option<String>,
  pub instead: Option<String>,
  pub laughs: Option<Vec<String>>,
  pub cries: Option<Vec<String>>,
  pub alerts: Vec<AlertMark>,
  /// When the call that asked for the speech was received, in epoch milliseconds.
  pub called_at: Option<i64>,
}

/// An answer's speech as the engine made it: the briefing that spoke it and its sound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Voiced {
  pub briefing: i64,
  pub sound: Vec<u8>,
}

/// Why a speech was not said: the sentence for the journal, and the code a talk's screens are told with the reason
/// the agent is told, both none where the speech was stopped or the agent has no voice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsaid {
  pub code: Option<String>,
  pub reason: Option<String>,
  pub why: String,
}

impl Unsaid {
  fn coded(code: &str, reason: String, why: String) -> Self {
    Self {
      code: Some(code.to_owned()),
      reason: Some(reason),
      why,
    }
  }

  fn silent(why: String) -> Self {
    Self {
      code: None,
      reason: None,
      why,
    }
  }

  // The engine's own code where it refused with one; the failure's own words stay in the journal. A line with nothing
  // to say is no failure to tell a screen.
  fn called(failure: &PortFailure, why: String) -> Self {
    match failure.code() {
      Some(NOTHING_SAID) => Self::silent(why),
      Some(code) => Self::coded(code, format!("the voice engine refused it ({code})"), why),
      None => Self::coded(UNREACHABLE, "the voice engine gave no answer".to_owned(), why),
    }
  }

  fn unnamed_engine() -> Self {
    let why = "no voice engine is named".to_owned();

    Self::coded(UNREACHABLE, why.clone(), why)
  }

  // A speech the engine took and ended without a sound: a stopped one is nobody's failure.
  fn ended(speech: &Briefing) -> Self {
    let why = format!("speech {} {} in the voice engine", speech.id, speech.state);

    if speech.state != "failed" {
      return Self::silent(why);
    }

    let reason = speech.failure.clone().unwrap_or_else(|| "the voice engine did not say why".to_owned());

    Self::coded(SPEAKING_FAILED, reason.clone(), format!("{why}: {reason}"))
  }
}

/// The agents told in a room that their words were not said aloud there, each until words of its are heard there.
#[derive(Clone, Default)]
pub struct UnsaidTold(Arc<Mutex<HashSet<(String, i64)>>>);

impl UnsaidTold {
  // Whether this is the first failure since the agent was last heard in the room, which it is now marked told of.
  fn mark(&self, agent: &str, chat_id: i64) -> bool {
    self
      .0
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert((agent.to_owned(), chat_id))
  }

  /// The agent's words heard in the room, or a telling that was not queued: the next failure is told.
  pub fn clear(&self, agent: &str, chat_id: i64) {
    self
      .0
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .remove(&(agent.to_owned(), chat_id));
  }
}

/// The agent told, once until it is heard there again, that its words stand written in the room and why: on its live
/// talk's lane where it holds one there, and on the road `via` its round was read on.
pub async fn tell_agent(receiver: &Receiver, agent: &str, chat_id: i64, via: Option<&str>, reason: &str) {
  if !receiver.unsaid_told().mark(agent, chat_id) {
    return;
  }

  let text = fill_marks(&VOICE_BRIEFING.unsaid_notice, &[("reason", reason.trim_end_matches('.'))]);
  let kind = format!("{UNSAID_KIND}:{agent}");
  let lane = match receiver.live_talks().talk_in(chat_id, agent) {
    Some(_) => Addressed::Live,
    None => Addressed::Room,
  };
  let queued = Queued {
    kind: Some(&kind),
    publisher: Some(UNSAID_PUBLISHER),
    via,
    lane,
    ..Queued::default()
  };

  match instructions::queue(receiver.db(), agent, chat_id, &text, &queued).await {
    Ok(_) => {
      if let Some(pass) = receiver.pass() {
        pass.kick();
      }
    }
    Err(why) => {
      receiver.unsaid_told().clear(agent, chat_id);
      eprintln!("chat {chat_id}: {agent} was not told its words were not said aloud: {}", why.detail);
    }
  }
}

// The emotion named, where it names one: a word of the set an answer is said with, or the refusal naming the set.
fn emotion_of(input: &SpeakInput) -> Result<Option<String>, SendRefusal> {
  let Some(named) = input.emotion.as_deref().map(str::trim).filter(|named| !named.is_empty()) else {
    return Ok(None);
  };

  if CHAT_ROUND.voice.knows(named) {
    return Ok(Some(named.to_owned()));
  }

  Err(SendRefusal::SpeakEmotion {
    emotion: named.to_owned(),
    emotions: CHAT_ROUND.voice.emotions.join(", "),
  })
}

/// A field of a call that holds something: trimmed, none where it is blank.
pub fn given(field: Option<&str>) -> Option<&str> {
  field.map(str::trim).filter(|field| !field.is_empty())
}

/// Why words asked into a room did not go: the sentence their asker is answered with and, where they ended before
/// they were given to the room, the code a live talk's trace keeps of it.
pub struct Unspoken {
  pub code: Option<&'static str>,
  pub why: String,
}

// The code of an end that is no refusal of its own.
const UNCHECKED: &str = "unchecked";

impl From<SendRefusal> for Unspoken {
  fn from(refusal: SendRefusal) -> Self {
    Unspoken {
      code: Some(refusal.code()),
      why: refusal.to_string(),
    }
  }
}

impl From<String> for Unspoken {
  fn from(why: String) -> Self {
    Unspoken {
      code: Some(UNCHECKED),
      why,
    }
  }
}

/// Which words of a converted line keep it from going out without spoken words.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Holds {
  /// Those the voice cannot read and those the engine reads two ways.
  All,
  /// Those the engine reads two ways.
  TwoWays,
  Nothing,
}

/// The round a send is asked in: its session and the moment it took its words.
pub type Round = (Option<String>, Option<i64>);

/// The rounds whose live talk line was held for a word read two ways and has not been said since, by room and
/// agent.
#[derive(Clone, Default)]
pub struct HeldOnce(Arc<Mutex<HashMap<(i64, String), Round>>>);

impl HeldOnce {
  fn holds(&self, chat_id: i64, agent: &str, round: &Round) -> bool {
    let held = self.0.lock().unwrap_or_else(PoisonError::into_inner);

    held.get(&(chat_id, agent.to_owned())) == Some(round)
  }

  fn hold(&self, chat_id: i64, agent: &str, round: Round) {
    self
      .0
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .insert((chat_id, agent.to_owned()), round);
  }

  fn let_go(&self, chat_id: i64, agent: &str) {
    self
      .0
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .remove(&(chat_id, agent.to_owned()));
  }
}

/// A line put to the engine's check before it goes out: refused in the engine's own sentence where it cannot be said
/// as given, or, with no spoken words, where the conversion leaves a word that `holds` names.
/// `named` is whether the caller named the line's language, `inferred` whether the language `asked` names is a
/// guess, which is left out of `asked` where the voice cannot sound it. A check that fails otherwise stops only a line with
/// spoken words, which nothing else has held to the written ones.
pub async fn checked(
  engine: &dyn SpeechEngine,
  asked: &mut NewConversion,
  named: bool,
  inferred: bool,
  holds: Holds,
) -> Result<(), Unspoken> {
  let why = match converted(engine, asked, inferred).await {
    Ok(conversion) => {
      let left = held_back(&conversion, holds);

      if asked.spoken.is_none() && !left.is_empty() {
        return Err(
          SendRefusal::SpeakUnread {
            words: left.join(", "),
          }
          .into(),
        );
      }

      return Ok(());
    }
    // Words of laughter or crying alone pass: the speech itself says what a voice makes of them.
    Err(why) if why.code() == Some(NOTHING_SAID) => return Ok(()),
    Err(PortFailure::Answered {
      answer: Some(answer),
      ..
    }) if REFUSED_LINES.contains(&answer.code.as_str()) || (named && answer.code == BAD_REQUEST) => {
      return Err(
        SendRefusal::SpeakUnconverted {
          found: answer.error,
        }
        .into(),
      );
    }
    Err(why) => why,
  };

  if asked.spoken.is_some() {
    return Err(format!("the voice engine did not check the spoken words: {why}").into());
  }

  eprintln!("a line goes out unchecked by the voice engine: {why}");

  Ok(())
}

// The words of a converted line that `holds` keeps it back for, each named once, one read two ways with both
// readings.
fn held_back(conversion: &Conversion, holds: Holds) -> Vec<String> {
  let mut named = vec![];

  if holds == Holds::Nothing {
    return named;
  }

  for left in &conversion.left {
    let name = if !left.readings.is_empty() {
      format!("{} ({})", left.written, left.readings.join(" / "))
    } else if holds == Holds::All && left.unread {
      left.written.clone()
    } else {
      continue;
    };

    if !named.contains(&name) {
      named.push(name);
    }
  }

  named
}

/// `speak` asked in the agent's own round for the room `chat_id`: how its words go out said aloud, or the one
/// sentence saying why they cannot — an emotion outside the set, no voice engine named, no voice of the agent's own,
/// words the engine's check refuses, or words not in `language`, the agent's voice language. The road's voice verb
/// is asked of it by the send itself.
pub async fn said_aloud(
  receiver: &Receiver,
  agent: &str,
  chat_id: i64,
  input: &SpeakInput,
  language: Option<Language>,
  round: Round,
) -> Result<Spoken, Unspoken> {
  let emotion = emotion_of(input)?;
  let engine = receiver.units().speech_engine().await.ok_or(SendRefusal::SpeakNoEngine)?;
  let voice = voice_of(receiver, agent).await.ok_or_else(|| SendRefusal::SpeakVoiceless {
    agent: agent.to_owned(),
  })?;

  let closings = &receiver.deployment().words.closings;
  let other = language.and_then(|held| Some((held, foreign(held, &input.text, &input.as_is, closings)?)));
  let (words, instead, named) = match other {
    Some((held, sentence)) => (None, Some(instead_of(input, held, sentence, closings)?), None),
    None => (given(input.spoken.as_deref()), None, given(input.language.as_deref())),
  };
  let text = instead.clone().unwrap_or_else(|| outgoing(&strip_prompt_scaffolding(&input.text)));
  let said_in = match &instead {
    Some(_) => None,
    None => of_line(receiver, agent, Some(chat_id), named, language, &text),
  };
  let inferred = said_in.as_ref().is_some_and(|one| one.inferred);
  let words = words.map(str::to_owned);
  let mut asked = NewConversion {
    text,
    spoken: words.clone(),
    laughs: input.laughs.clone(),
    cries: input.cries.clone(),
    language: match &instead {
      Some(_) => language.map(|held| held.code().to_owned()),
      None => said_in.map(|one| one.code),
    },
    voice_name: live_service(receiver, agent, chat_id).await.is_none().then_some(voice),
  };

  // A refusal holds back a live talk's first sound, so there only a two-way word, whose wrong reading says
  // something else, holds a line, and only once: the round's next line goes out as the conversion reads it.
  let live = said_live(receiver, chat_id);
  let holds = match live {
    false => Holds::All,
    true if receiver.held_once().holds(chat_id, agent, &round) => Holds::Nothing,
    true => Holds::TwoWays,
  };

  if let Err(why) = checked(engine.as_ref(), &mut asked, named.is_some(), inferred, holds).await {
    if live
      && why.code
        == Some(
          SendRefusal::SpeakUnread {
            words: String::new(),
          }
          .code(),
        )
    {
      receiver.held_once().hold(chat_id, agent, round);
    }

    return Err(why);
  }

  receiver.held_once().let_go(chat_id, agent);

  Ok(Spoken {
    emotion,
    words,
    language: asked.language,
    instead,
    laughs: input.laughs.clone(),
    cries: input.cries.clone(),
    alerts: input.alerts.clone(),
    called_at: None,
  })
}

// The words said instead of written words that are not in the voice language: the spoken words the call carries, in
// that language, which no check holds against the written ones.
fn instead_of(
  input: &SpeakInput,
  language: Language,
  sentence: String,
  closings: &str,
) -> Result<String, SendRefusal> {
  let code = language.code().to_owned();
  let Some(given) = given(input.spoken.as_deref()) else {
    return Err(SendRefusal::SpeakOtherLanguage {
      language: code,
      sentence,
    });
  };

  match foreign(language, given, &input.as_is, closings) {
    None => Ok(outgoing(&strip_prompt_scaffolding(given))),
    Some(sentence) => Err(SendRefusal::SpokenLanguage {
      language: code,
      sentence,
    }),
  }
}

// The account an agent speaks for in the room: its seat's owner in a talk of several, else its talk of one's.
fn speaking_for(receiver: &Receiver, chat_id: i64, agent: &str) -> Option<i64> {
  match receiver.group_talks().owner_of(chat_id, agent) {
    Some(owner) => owner,
    None => receiver.live_talks().account_in(chat_id, agent),
  }
}

// The speech service that says an agent's words in a live talk, with the talk's account: none where the room holds
// no talk of the agent's or its registration names no live voice.
async fn live_service(receiver: &Receiver, agent: &str, chat_id: i64) -> Option<(i64, i64)> {
  let account = speaking_for(receiver, chat_id, agent)?;
  let agents = receiver.agents().await.ok()?;
  let registered = agents.agents.iter().find(|one| one.name == agent)?;
  let service = registered.row.get("liveVoice").and_then(serde_json::Value::as_i64)?;

  Some((service, account))
}

/// Whether words said in the room are heard in a live talk: one held open there, whichever agent it is with, or one
/// whose web may still come back to it.
pub fn said_live(receiver: &Receiver, chat_id: i64) -> bool {
  receiver.live_talks().held_in(chat_id) || receiver.talk_lanes().awaited(chat_id)
}

/// Whether what `agent` says aloud in the room is said in a live talk: its own talk there, held or still awaited,
/// or the room's talk of several it sits in.
pub fn in_talk(receiver: &Receiver, room: i64, agent: &str) -> bool {
  let lanes = receiver.talk_lanes();

  receiver.live_talks().floor_in(room, agent).is_some()
    || receiver.group_talks().seats(room, agent)
    || (lanes.awaited(room) && lanes.standing_in(room, agent).is_some())
}

/// The road a line `agent` says aloud in a talk goes out on: the record, save for a talk of one in a room whose own
/// road is the federation. A talk of several hears a line as it is made, which the record alone lets it.
pub async fn talk_road(receiver: &Receiver, room: i64, agent: &str) -> Result<Road, String> {
  if receiver.group_talks().seats(room, agent) {
    return Ok(Road::Record);
  }

  Ok(match receiver.roads().answering(room, None).await? {
    Some(Road::Federation) => Road::Federation,
    _ => Road::Record,
  })
}

// The sounds the words are heard with, as the engine takes them; a mark let go is told in the journal.
fn sounded(chat_id: i64, words: Words, marks: &[AlertMark], live: bool) -> Vec<BriefingAlert> {
  let plan = planned(words, marks, live);

  for mark in &plan.misplaced {
    eprintln!("chat {chat_id}: a `{}` sound has no sentence to be heard before", mark.sound.name());
  }

  let sounds = plan.sounds.into_iter().map(|sound| BriefingAlert {
    sound: sound.alert.name().to_owned(),
    at: sound.at,
  });

  sounds.collect()
}

/// The answer's words handed to the engine as a `speech` of the room in the agent's own voice, which it takes at
/// once, answered with the registered service that says it, none for the engine's own voice; why not where there is no engine, no voice or it refused. The key names one outgoing line, so only a try
/// of that line again takes the same speech. `replaced` are the held lines this one takes the place of, which it is
/// made ahead of.
pub async fn taken(
  receiver: &Receiver,
  agent: &str,
  chat_id: i64,
  text: &str,
  spoken: &Spoken,
  key: Option<String>,
  replaced: &[talk_floor::Held],
) -> Result<(Briefing, Option<i64>), Unsaid> {
  let engine = receiver.units().speech_engine().await.ok_or_else(Unsaid::unnamed_engine)?;
  let voice = voice_of(receiver, agent)
    .await
    .ok_or_else(|| Unsaid::silent(format!("{agent} has no voice")))?;
  let service = live_service(receiver, agent, chat_id).await;
  let text = spoken.instead.as_deref().unwrap_or(text);
  // A registered service's sound is its own, and the engine joins none into it.
  let alerts = if service.is_none() && receiver.sounds_alerts_for(agent) {
    let words = spoken.words.as_deref().map_or(Words::Written(text), Words::Spoken);

    sounded(chat_id, words, &spoken.alerts, said_live(receiver, chat_id))
  } else {
    vec![]
  };

  // A registered service makes its own sound, so the engine orders none of it.
  let floor = service.is_none().then(|| receiver.live_talks().floor_in(chat_id, agent)).flatten();
  let group = service.is_none().then(|| turns::making_order(receiver, chat_id, agent)).flatten();
  let (talk, ahead_of) = match group {
    Some((talk, behind)) => (Some(talk), behind),
    None => (floor.map(|talk| talk.key.clone()), replaced.iter().map(|line| line.briefing).collect()),
  };

  engine
    .brief(&NewBriefing {
      voice_name: voice,
      text: text.to_owned(),
      spoken: spoken.words.clone(),
      laughs: spoken.laughs.clone(),
      cries: spoken.cries.clone(),
      language: spoken.language.clone(),
      chat_id,
      message_id: None,
      kind: SPEECH.to_owned(),
      title: None,
      emotion: spoken.emotion.clone(),
      // A talk of several plays its supervisors itself (`group_talk::turns`).
      plays: receiver.group_talks().owner_of(chat_id, agent).is_none(),
      key,
      asked_by: agent.to_owned(),
      service: service.map(|(id, _)| id),
      service_account: service.map(|(_, account)| account),
      talk_account: speaking_for(receiver, chat_id, agent),
      talk,
      ahead_of,
      alerts,
    })
    .await
    .map(|briefing| (briefing, service.map(|(id, _)| id)))
    .map_err(|why| Unsaid::called(&why, format!("the voice engine did not take the speech: {why}")))
}

/// A taken speech's sound once it is done, or why there is none: a failure of the engine, or a speech that went the
/// policy's bound with no new sound and no new state, which is stopped. A line may wait its turn for long.
/// A line that goes on has no bound here: the engine ends it, its text bounded and a reading that runs away cut at a
/// ceiling of frames.
pub async fn made(receiver: &Receiver, chat_id: i64, taken: Briefing) -> Result<Voiced, Unsaid> {
  let engine = receiver.units().speech_engine().await.ok_or_else(Unsaid::unnamed_engine)?;
  let every = Duration::from_millis(VOICE_BRIEFING.speech_read_every_ms);
  let within = receiver.speech_within();
  let mut heard = tokio::time::Instant::now();
  let mut standing = taken;

  loop {
    match standing.state.as_str() {
      "done" => break,
      "failed" | "stopped" => return Err(Unsaid::ended(&standing)),
      _ if heard.elapsed() >= within => {
        if let Err(why) = engine.stop(standing.id).await {
          eprintln!("chat {chat_id}: speech {} was not stopped: {why}", standing.id);
        }

        return Err(Unsaid::coded(
          SPEECH_SLOW,
          format!("the speech made no new sound for {} seconds", within.as_secs()),
          format!("speech {} made no new sound for {} seconds", standing.id, within.as_secs()),
        ));
      }
      _ => {}
    }

    tokio::time::sleep(every).await;
    let read = engine
      .briefing(standing.id)
      .await
      .map_err(|why| Unsaid::called(&why, format!("speech {} could not be read: {why}", standing.id)))?;

    if (&read.state, read.sound_bytes) != (&standing.state, standing.sound_bytes) {
      heard = tokio::time::Instant::now();
    }

    standing = read;
  }

  let sound = engine.sound(standing.id).await.map_err(|why| {
    Unsaid::called(&why, format!("the sound of speech {} could not be fetched: {why}", standing.id))
  })?;

  Ok(Voiced {
    briefing: standing.id,
    sound,
  })
}

/// The speech told the line it went out as, so the line carries its own voice; a failure is the journal's alone,
/// since the note is in the room either way.
pub async fn name_line(receiver: &Receiver, chat_id: i64, briefing: i64, message_id: i64) {
  let Some(engine) = receiver.units().speech_engine().await else {
    return;
  };

  if let Err(why) = engine.name_line(briefing, message_id).await {
    eprintln!("chat {chat_id}: speech {briefing} was not told its line {message_id}: {why}");
  }
}
