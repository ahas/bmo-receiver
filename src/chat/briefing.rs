//! The voice briefing (docs/voiced-notices.md, 「The voice briefing」): its two switches, each account's choice of
//! how a briefing reads, the engine's summaries stopped when the whole one is switched off, the voice an agent
//! speaks in, a notice round's summary handed to the voice engine, and a line's full reading made or answered as it
//! stands there whichever way the switch stands. The engine speaks and keeps every briefing; this decides when one
//! is spoken.

use pulldown_cmark::{Event, Parser, Tag};
use receiver_codes::{SendRefusal, VoiceFact, VoiceRefusal};
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::fill_marks;
use receiver_policy::voice_briefing::VOICE_BRIEFING;
use receiver_ports::http::Answer;
use receiver_ports::speech::{Briefing, MOST_CHARACTERS, NewBriefing, NewConversion, SpeechEngine};
use sea_orm::ConnectionTrait;
use std::sync::Arc;
use tokio::task::JoinHandle;

use room_calls::output_language::{Language, foreign};
use room_calls::sends::{Asker, BriefInput, BriefKind};

use super::handed;
use super::notices::{Voiced, queue_notice};
use super::output_language::{self, named_to, of_line, translated};
use super::spoken::{Holds, NOTHING_SAID, SPEECH, checked, given};
use super::talk_lane;
use super::wording::{ToSay, making, mark_asked};
use crate::Fault;
use crate::accounts::{Concerned, concerned_with};
use crate::receiver::{Inbound, NotReceived, Receiver, hearing, line_words};
use crate::store::settings;

/// The setting the whole briefing is switched by, on unless it holds `off`.
pub const SWITCH: &str = "voice_briefing";

/// The setting whether a summary plays by itself is switched by, on unless it holds `off`.
pub const AUTOPLAY: &str = "voice_briefing_autoplay";

// The setting holding when the whole briefing was last switched off, in epoch milliseconds.
const OFF_AT: &str = "voice_briefing_off_at";

// The setting an account's choice stands under, holding `whole`; no row reads as a summary.
fn reading_key(account: i64) -> String {
  format!("voice_briefing_reading:{account}")
}

const WHOLE: &str = "whole";

/// The kind of briefing spoken unasked, the only one the whole switch governs.
pub const SUMMARY: &str = "summary";

/// The kind of briefing a person asks for from a line, made whichever way the switch stands.
pub const FULL: &str = "full";

/// The kind the owner's line about the switch stands under, one waiting at a time.
const SWITCH_KIND: &str = "voice-briefing";

// How short a line's first sentence is for its second to be spoken with it.
const SHORT_OPENING: usize = 40;

/// Whether a switch is on: any value but `off`, and no row at all.
pub async fn on(receiver: &Receiver, key: &str) -> bool {
  settings::get(receiver.db(), key).await.ok().flatten().as_deref() != Some("off")
}

/// The two switches as they stand.
pub async fn switches(receiver: &Receiver) -> (bool, bool) {
  (on(receiver, SWITCH).await, on(receiver, AUTOPLAY).await)
}

/// Whether the account chose to hear each message whole.
pub async fn chosen_whole(db: &impl ConnectionTrait, account: i64) -> Result<bool, Fault> {
  Ok(settings::get(db, &reading_key(account)).await?.as_deref() == Some(WHOLE))
}

/// The account's choice kept: whole, or the summary no row stands for.
pub async fn choose_whole(db: &impl ConnectionTrait, account: i64, whole: bool) -> Result<(), Fault> {
  let key = reading_key(account);

  if whole {
    settings::set(db, &key, WHOLE).await
  } else {
    settings::forget(db, &key).await
  }
}

/// Whether the account that owns the agent chose whole readings; an agent no account owns reads as a summary.
pub async fn reads_whole(receiver: &Receiver, agent: &str) -> Result<bool, Fault> {
  match concerned_with(receiver, agent).await {
    Concerned::Account(account) => chosen_whole(receiver.db(), account).await,
    Concerned::Administrator => Ok(false),
  }
}

/// When the whole briefing was last switched off, in epoch milliseconds; none where it never was.
pub async fn off_at(receiver: &Receiver) -> Result<Option<i64>, NotReceived> {
  let held = settings::get(receiver.db(), OFF_AT).await?;
  let at =
    held.map(|at| at.parse().map_err(|_| crate::Fault::new("the time of the switch off cannot be read")));

  Ok(at.transpose()?)
}

/// One switch set; setting the whole briefing off keeps the time of it and stops every summary the engine holds,
/// and moving it queues its line for the owner's private chat, where a write that changes nothing says nothing.
pub async fn set(receiver: &Receiver, key: &str, value: bool) -> Result<(), NotReceived> {
  let was = on(receiver, key).await;

  settings::set(receiver.db(), key, if value { "on" } else { "off" }).await?;

  if key == SWITCH && !value {
    settings::set(receiver.db(), OFF_AT, &crate::now_ms().to_string()).await?;
    silence(receiver);
  }

  if key == SWITCH && was != value {
    let fact = if value { VoiceFact::BriefingOn } else { VoiceFact::BriefingOff };
    let notice = Voiced {
      fact: fact.to_string(),
      kind: Some(SWITCH_KIND.to_owned()),
      events: vec![],
      rides: false,
    };

    let what = "the voice briefing's switch";

    let rooms =
      crate::accounts::concerned_rooms(receiver, crate::accounts::Concerned::Administrator, what).await;

    for room in &rooms {
      queue_notice(receiver, *room, &notice).await?;
    }

    if !rooms.is_empty() {
      super::restart::kick(receiver);
    }
  }

  Ok(())
}

/// Every summary the engine holds that has not ended stopped, as the whole briefing switched off asks, and no full
/// reading a person asked for: asked now, and where the engine did not take the stop, asked again at the policy's
/// pace for as long as the switch stays off. Nothing waits on it, since a call to an engine that is down waits
/// until it listens.
pub fn silence(receiver: &Receiver) {
  let receiver = receiver.clone();

  tokio::spawn(async move {
    // The engine is read anew at each asking, so the asking ends once nothing fills the slot.
    while let Some(engine) = receiver.units().speech_engine().await {
      if stopped(engine.as_ref()).await {
        return;
      }

      tokio::time::sleep(receiver.voice_stop_pace()).await;

      if switched_back_on(&receiver).await {
        println!("voice briefing: switched on again, so its stop is asked no more");
        return;
      }
    }
  });
}

/// The engine asked once to stop every room's summaries; whether it did.
async fn stopped(engine: &dyn SpeechEngine) -> bool {
  match engine.stop_kind(SUMMARY).await {
    Ok(stopped) => {
      println!("voice briefing: switched off, {} summaries stopped", stopped.len());
      true
    }
    Err(why) => {
      eprintln!(
        "voice briefing: switched off, but the engine did not stop its summaries, asked again: {why}"
      );
      false
    }
  }
}

/// Whether the whole switch reads on again; a store that cannot be read leaves it off, so the stop is still asked.
async fn switched_back_on(receiver: &Receiver) -> bool {
  settings::get(receiver.db(), SWITCH)
    .await
    .is_ok_and(|value| value.as_deref() != Some("off"))
}

/// A summary handed to the engine while the whole switch stands on; none where it is off. One the engine took
/// while the switch was being set off is stopped with the rest, since the switch is read again once it is taken.
async fn hand_over_summary(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  summary: &NewBriefing,
) -> Option<Answer<Briefing>> {
  if !on(receiver, SWITCH).await {
    return None;
  }

  let taken = engine.brief(summary).await;

  if taken.is_ok() && !on(receiver, SWITCH).await {
    silence(receiver);
  }

  Some(taken)
}

/// The voice an agent's lines are spoken in, the one its registration names; none where it names none.
pub async fn voice_of(receiver: &Receiver, agent: &str) -> Option<String> {
  let agents = receiver.agents().await.ok()?;
  let registered = agents.agents.iter().find(|one| one.name == agent)?;

  registered
    .row
    .get("voice")
    .and_then(serde_json::Value::as_str)
    .map(str::trim)
    .filter(|voice| !voice.is_empty())
    .map(str::to_owned)
}

// The label an agent is named by in a refusal.
async fn label_of(receiver: &Receiver, agent: &str) -> String {
  let agents = receiver.agents().await.ok();

  agents
    .and_then(|agents| agents.agents.into_iter().find(|one| one.name == agent))
    .and_then(|registered| registered.label)
    .filter(|label| !label.trim().is_empty())
    .unwrap_or_else(|| agent.to_owned())
}

/// The opening of a line, spoken for a notice round whose `brief` gave no summary: its first sentence, or its first
/// two where the first is short.
pub fn line_opening(text: &str) -> String {
  let mut sentences: Vec<String> = vec![];
  let mut current = String::new();
  let mut characters = text.chars().peekable();

  while let Some(character) = characters.next() {
    if character == '\n' {
      sentences.push(std::mem::take(&mut current));
      continue;
    }

    current.push(character);

    let ends = matches!(character, '.' | '?' | '!' | '…')
      && characters.peek().is_none_or(|next| next.is_whitespace());

    if ends {
      sentences.push(std::mem::take(&mut current));
    }
  }

  sentences.push(current);

  let sentences: Vec<&str> = sentences.iter().map(|one| one.trim()).filter(|one| !one.is_empty()).collect();
  let first = sentences.first().copied().unwrap_or_default();

  match sentences.get(1) {
    Some(second) if first.chars().count() < SHORT_OPENING => format!("{first} {second}"),
    _ => first.to_owned(),
  }
}

/// What a notice round's summary says: the emotion it is said with where one is known, its title where it has one,
/// and its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
  pub emotion: Option<String>,
  pub title: Option<String>,
  pub text: String,
}

// A briefing spoken unasked of a line, with no title or emotion, playing by itself as the second switch stands.
async fn unasked(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  agent: &str,
  voice: String,
  (stated, language): (Option<&str>, Option<Language>),
  (chat_id, message_id): (i64, i64),
  text: String,
) -> NewBriefing {
  let line = (text.as_str(), voice.as_str());
  let language = named_to(receiver, engine, (agent, chat_id), stated, language, line).await;

  NewBriefing {
    voice_name: voice,
    language,
    title: None,
    text,
    chat_id,
    message_id: Some(message_id),
    kind: SUMMARY.to_owned(),
    emotion: None,
    plays: on(receiver, AUTOPLAY).await,
    key: None,
    asked_by: agent.to_owned(),
    spoken: None,
    laughs: None,
    cries: None,
    service: None,
    service_account: None,
    talk_account: None,
    talk: None,
    ahead_of: vec![],
    alerts: vec![],
  }
}

/// A notice round's lines no `brief` covered, oldest first, spoken at its end: each read whole where the account
/// chose so, else the newest one's opening as the summary.
pub async fn speak_unbriefed(
  receiver: &Receiver,
  agent: &str,
  chat_id: i64,
  mut lines: Vec<(i64, String)>,
) {
  match reads_whole(receiver, agent).await {
    Ok(true) => speak_whole(receiver, agent, chat_id, lines).await,
    Ok(false) => {
      if let Some((message_id, line)) = lines.pop() {
        speak_summary(receiver, agent, chat_id, message_id, &line, None).await;
      }
    }
    Err(why) => eprintln!("notice round in {chat_id}: nothing is spoken: {}", why.detail),
  }
}

/// A notice turn's summary handed to the voice engine: the summary the `brief` tool gave, or the line's opening
/// where the round ended without one, in the words it is said in. Whether it plays by itself is the second switch
/// as it stands then. All of it goes on behind the round's end, and where a translation fails nothing is read.
pub async fn speak_summary(
  receiver: &Receiver,
  agent: &str,
  chat_id: i64,
  message_id: i64,
  line: &str,
  summary: Option<Summary>,
) {
  let Some(engine) = receiver.units().speech_engine().await else {
    return;
  };
  let Some(voice) = voice_of(receiver, agent).await else {
    return;
  };
  let said = match hearing::unmarked(receiver.db(), chat_id, message_id, line.to_owned()).await {
    Ok(said) => said,
    Err(why) => {
      eprintln!("notice round in {chat_id}: no summary is spoken: {}", why.detail);
      return;
    }
  };
  // A script of the agent's and a line that went out as a voice note are sentences said aloud already.
  let speech = said_as_speech(engine.as_ref(), chat_id, message_id).await;
  let spoken = summary.is_some() || said != line || speech.is_some();
  // A script of the agent's is its own words, not the ones a language was stated for.
  let stated = speech.flatten().filter(|_| summary.is_none());
  let Summary {
    emotion,
    title,
    text,
  } = summary.unwrap_or_else(|| Summary {
    emotion: None,
    title: None,
    text: line_opening(&said),
  });

  if text.trim().is_empty() {
    return;
  }

  let language = output_language::of(receiver, agent).await.briefing;
  let title = title.filter(|title| {
    language.is_none_or(|held| foreign(held, title, &[], &receiver.deployment().words.closings).is_none())
  });
  if !on(receiver, SWITCH).await {
    println!("notice round in {chat_id}: the voice briefing was switched off, so no summary is spoken");
    return;
  }

  let (receiver, agent) = (receiver.clone(), agent.to_owned());

  let stated = stated.filter(|_| language.is_none());

  tokio::spawn(async move {
    let to_say = ToSay {
      agent: agent.clone(),
      text,
      language,
      said: stated.clone(),
      spoken,
      voice: voice.clone(),
    };

    match ear_words(&receiver, &engine, (chat_id, message_id), to_say).await {
      Ok(None) => eprintln!("notice round in {chat_id}: no summary is spoken: a reading is open"),
      Ok(Some(text)) => {
        let briefing = NewBriefing {
          title,
          emotion,
          ..unasked(
            &receiver,
            engine.as_ref(),
            &agent,
            voice,
            (stated.as_deref(), language),
            (chat_id, message_id),
            text,
          )
          .await
        };

        summarised(&receiver, engine.as_ref(), &briefing).await;
      }
      Err(why) => eprintln!("notice round in {chat_id}: no summary is spoken: {why}"),
    }
  });
}

// How a line that went out as the agent's own speech was said: the language stated for it, where one was. None for a
// line that did not; a line a round keeps carries no voice mark to tell it by.
async fn said_as_speech(
  engine: &dyn SpeechEngine,
  chat_id: i64,
  message_id: i64,
) -> Option<Option<String>> {
  match engine.of_line(chat_id, message_id, SPEECH).await {
    Ok(speeches) => speeches.first().map(|one| one.language.clone().filter(|code| code != "und")),
    Err(why) => {
      eprintln!("chat {chat_id}: the speech of line {message_id} is not looked up: {why}");
      None
    }
  }
}

// The words a line nobody scripted is read in: put into the briefing language where it is not in it, then worded
// for the ear; none where a reading stayed open.
async fn ear_words(
  receiver: &Receiver,
  engine: &Arc<dyn SpeechEngine>,
  line: (i64, i64),
  mut to_say: ToSay,
) -> Result<Option<String>, String> {
  if let Some(language) = to_say.language {
    to_say.text = translated(receiver, language, &to_say.text).await?;
  }

  let making = making(receiver, engine.clone(), line, to_say);

  Ok(making.within(receiver.aloud_within(), receiver.settled_within()).await)
}

// Each line read whole from its own words, one after another so their order holds, behind the round's end; a line
// that cannot be translated is not read.
async fn speak_whole(receiver: &Receiver, agent: &str, chat_id: i64, lines: Vec<(i64, String)>) {
  let Some(engine) = receiver.units().speech_engine().await else {
    return;
  };
  let Some(voice) = voice_of(receiver, agent).await else {
    return;
  };
  let language = output_language::of(receiver, agent).await.briefing;
  let mut said = vec![];

  for (message_id, line) in lines {
    match hearing::unmarked(receiver.db(), chat_id, message_id, line.clone()).await {
      Ok(unmarked) => {
        let speech = said_as_speech(engine.as_ref(), chat_id, message_id).await;
        let spoken = unmarked != line || speech.is_some();
        // A line put into the held language is no longer in the one it was said in.
        let stated = speech.flatten().filter(|_| language.is_none());

        said.push((message_id, unmarked, spoken, stated));
      }
      Err(why) => eprintln!("notice round in {chat_id}: message {message_id} is not read: {}", why.detail),
    }
  }

  let (receiver, agent) = (receiver.clone(), agent.to_owned());

  tokio::spawn(async move {
    for (message_id, line, spoken, stated) in said {
      if !on(&receiver, SWITCH).await {
        return;
      }

      let to_say = ToSay {
        agent: agent.clone(),
        text: line,
        language,
        said: stated.clone(),
        spoken,
        voice: voice.clone(),
      };
      let text = match ear_words(&receiver, &engine, (chat_id, message_id), to_say).await {
        Ok(Some(text)) => text,
        Ok(None) => {
          eprintln!("notice round in {chat_id}: message {message_id} is not read: a reading is open");
          continue;
        }
        Err(why) => {
          eprintln!("notice round in {chat_id}: message {message_id} is not read: {why}");
          continue;
        }
      };

      for part in cut(&text, MOST_CHARACTERS).into_iter().filter(|part| !part.trim().is_empty()) {
        let (voice, text) = (voice.clone(), part.to_owned());
        let briefing = unasked(
          &receiver,
          engine.as_ref(),
          &agent,
          voice.clone(),
          (stated.as_deref(), language),
          (chat_id, message_id),
          text,
        )
        .await;

        summarised(&receiver, engine.as_ref(), &briefing).await;
      }
    }
  });
}

// The byte offset of the character after the first `characters` of the text, its end where it holds no more.
fn offset_after(text: &str, characters: usize) -> usize {
  text.char_indices().nth(characters).map_or(text.len(), |(at, _)| at)
}

// The offsets just past each blank line of the text that stands in no code block.
fn paragraph_ends(text: &str) -> Vec<usize> {
  let code: Vec<_> = Parser::new(text)
    .into_offset_iter()
    .filter(|(event, _)| matches!(event, Event::Start(Tag::CodeBlock(_))))
    .map(|(_, range)| range)
    .collect();
  let mut end = 0;

  text
    .split_inclusive('\n')
    .filter_map(|line| {
      let start = end;

      end += line.len();
      (line.trim().is_empty() && !code.iter().any(|block| block.contains(&start))).then_some(end)
    })
    .collect()
}

/// The offsets just past each sentence that ends inside the text: at a full-width end mark, or at another one
/// followed by white space.
pub fn sentence_ends(text: &str) -> impl Iterator<Item = usize> + '_ {
  text.char_indices().filter_map(|(at, character)| {
    let end = at + character.len_utf8();
    let ends = match character {
      '。' | '？' | '！' => true,
      '.' | '?' | '!' | '…' => text[end..].starts_with(char::is_whitespace),
      _ => false,
    };

    ends.then_some(end)
  })
}

/// The text in consecutive parts of at most `most` characters that join back into it: each cut at a blank line
/// outside a code block, else at a line's end, else at a sentence's end, else at the limit.
pub fn cut(text: &str, most: usize) -> Vec<&str> {
  let paragraphs = paragraph_ends(text);
  let mut parts = vec![];
  let mut start = 0;

  loop {
    let rest = &text[start..];
    let limit = offset_after(rest, most);

    if limit == rest.len() {
      parts.push(rest);
      return parts;
    }

    let head = &rest[..limit];
    let length = paragraphs
      .iter()
      .rev()
      .find(|end| **end > start && **end <= start + limit)
      .map(|end| end - start)
      .or_else(|| head.rfind('\n').map(|at| at + 1))
      .or_else(|| sentence_ends(head).last())
      .unwrap_or(limit);

    parts.push(&rest[..length]);
    start += length;
  }
}

// A notice round's summary handed over, the journal told how it went.
async fn summarised(receiver: &Receiver, engine: &dyn SpeechEngine, briefing: &NewBriefing) {
  let chat_id = briefing.chat_id;

  match hand_over_summary(receiver, engine, briefing).await {
    Some(Ok(taken)) => println!("notice round in {chat_id}: summary taken as briefing {}", taken.id),
    Some(Err(why)) => eprintln!("notice round in {chat_id} could not be summarised: {why}"),
    None => {
      println!("notice round in {chat_id}: the voice briefing was switched off, so no summary is spoken")
    }
  }
}

// Whether a line's full reading in the engine still stands: not failed or stopped, and not in another language than
// the briefing language. One the engine keeps no words of is left standing.
fn stands(standing: &Briefing, language: Option<Language>, closings: &str) -> bool {
  !["failed", "stopped"].contains(&standing.state.as_str())
    && language.is_none_or(|held| {
      standing.text.as_deref().is_none_or(|text| foreign(held, text, &[], closings).is_none())
    })
}

/// Whether a round of this agent may be summarised at all: the switch on, a voice engine named and the agent's
/// registration naming a voice.
pub async fn speaks(receiver: &Receiver, agent: &str) -> bool {
  receiver.units().speech_engine().await.is_some()
    && on(receiver, SWITCH).await
    && voice_of(receiver, agent).await.is_some()
}

/// Whether somebody spoke in a round's new messages (docs/voiced-notices.md, 「The summary of a notice round」):
/// neither an agent's line, which the row's agent or the handed line's stamp names, nor a line the service
/// itself put in the room, which stands under no sender (`docs/messages.md`, 「The archive」).
pub fn somebody_spoke(batch: &[Inbound], agents: &std::collections::HashSet<i64>) -> bool {
  batch.iter().any(|message| {
    message.sender_id.is_some() && message.agents_own != Some(true) && !agents.contains(&message.message_id)
  })
}

/// Where a line's full reading stands: being made or ready to be heard, with the engine's briefing, or silent, where
/// the line holds nothing to say and no briefing was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
  pub state: &'static str,
  /// The engine's briefing.
  pub briefing: Option<i64>,
}

impl Reading {
  fn of(briefing: &Briefing) -> Self {
    Self {
      state: if briefing.state == "done" { "ready" } else { "making" },
      briefing: Some(briefing.id),
    }
  }
}

/// Why a line's full reading was not launched: a voice refusal, or no agent's line at that place.
#[derive(Debug)]
pub enum Unread {
  Refused(VoiceRefusal),
  NoLine,
  Failed(NotReceived),
}

impl From<NotReceived> for Unread {
  fn from(why: NotReceived) -> Self {
    Self::Failed(why)
  }
}

// An agent's line as the archive keeps it: its written words, what its sound says, and the agent.
struct Line {
  text: Option<String>,
  transcript: Option<String>,
  agent: String,
}

// A line and the agent whose line it is: an archived line names its agent, and a line under the deployment's sender
// name is the configured agent's. None where the message is no agent's line with words of its own.
async fn line_of(receiver: &Receiver, chat_id: i64, message_id: i64) -> Result<Option<Line>, NotReceived> {
  let line = crate::one(
    receiver.db(),
    r#"SELECT "text", "transcript", "agent_name", "sender_name" FROM "messages"
       WHERE "chat_id" = $1 AND "message_id" = $2"#,
    vec![chat_id.into(), message_id.into()],
  )
  .await?;
  let Some(line) = line else { return Ok(None) };
  let column = |name: &str| -> Result<Option<String>, NotReceived> {
    line.try_get("", name).map_err(|why| NotReceived::from(crate::Fault::from(why)))
  };
  let worded = |words: Option<String>| words.filter(|words| !words.trim().is_empty());
  let (text, transcript) = (worded(column("text")?), worded(column("transcript")?));
  let sender = column("sender_name")?;
  let deployment = receiver.deployment();
  let agent = column("agent_name")?.or_else(|| {
    (sender.as_deref() == Some(deployment.sender_name.as_str())).then(|| deployment.agent.clone())
  });
  let Some(agent) = agent.filter(|_| text.is_some() || transcript.is_some()) else {
    return Ok(None);
  };

  Ok(Some(Line {
    text,
    transcript,
    agent,
  }))
}

/// The words a line is said in, and the language the voice is named for them; none where it reads it off them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineWords {
  pub text: String,
  pub language: Option<String>,
}

// What a line is said in: the words its own speech kept, else the text they are to be made from.
struct Saying {
  engine: Arc<dyn SpeechEngine>,
  agent: String,
  voice: String,
  voice_language: Option<Language>,
  // The language the line was already said in, where its speech keeps one.
  said_in: Option<String>,
  words: Words,
}

enum Words {
  Kept(String),
  ToMake(ToSay),
}

// Read the one way by every road that says a line as it stands, so all find the same words kept.
async fn saying(receiver: &Receiver, chat_id: i64, message_id: i64) -> Result<Saying, Unread> {
  let Line {
    text,
    transcript,
    agent,
  } = line_of(receiver, chat_id, message_id).await?.ok_or(Unread::NoLine)?;
  let Some(voice) = voice_of(receiver, &agent).await else {
    return Err(Unread::Refused(VoiceRefusal::Voiceless {
      label: label_of(receiver, &agent).await,
    }));
  };
  let unreachable = |reason: String| Unread::Refused(VoiceRefusal::Unreachable { reason });
  let Some(engine) = receiver.units().speech_engine().await else {
    return Err(unreachable("no voice engine is configured".to_owned()));
  };
  let speeches = engine
    .of_line(chat_id, message_id, SPEECH)
    .await
    .map_err(|why| unreachable(why.to_string()))?;
  let languages = output_language::of(receiver, &agent).await;
  let kept = speeches
    .iter()
    .filter_map(|one| one.spoken.as_ref())
    .find(|words| !words.trim().is_empty())
    .cloned();
  let worded_speech = speeches
    .iter()
    .find(|one| one.spoken.as_ref().is_some_and(|words| !words.trim().is_empty()));
  let said_in = worded_speech
    .or_else(|| speeches.first())
    .and_then(|one| one.language.as_deref())
    .filter(|code| *code != "und")
    .map(str::to_owned);
  let words = match kept {
    Some(kept) => Words::Kept(kept),
    None => {
      let (said, spoken) = match (transcript, text) {
        (Some(transcript), _) => (transcript, true),
        (None, Some(text)) => {
          let said = hearing::unmarked(receiver.db(), chat_id, message_id, text.clone())
            .await
            .map_err(NotReceived::from)?;
          // A speech kept with no words of its own said the written ones.
          let spoken = said != text || !speeches.is_empty();

          (said, spoken)
        }
        (None, None) => return Err(Unread::NoLine),
      };
      // Named as the full reading names it, where the line stands in it, so both find the same words kept.
      let language = languages
        .briefing
        .filter(|held| foreign(*held, &said, &[], &receiver.deployment().words.closings).is_none());

      Words::ToMake(ToSay {
        agent: agent.clone(),
        text: said,
        language,
        said: said_in.clone(),
        spoken,
        voice: voice.clone(),
      })
    }
  };

  Ok(Saying {
    engine,
    agent,
    voice,
    voice_language: languages.voice,
    said_in,
    words,
  })
}

/// The words a line is to be said in by a caller that makes its sound itself: those the voice engine kept of the
/// line's own speech, else what its sound said or its written words worded for the ear.
pub async fn spoken_words(receiver: &Receiver, chat_id: i64, message_id: i64) -> Result<LineWords, Unread> {
  let Saying {
    engine,
    agent,
    voice,
    voice_language,
    said_in,
    words,
  } = saying(receiver, chat_id, message_id).await?;
  let text = match words {
    Words::Kept(kept) => kept,
    Words::ToMake(to_say) => {
      let making = making(receiver, engine.clone(), (chat_id, message_id), to_say.clone());

      mark_asked(receiver, &making, (chat_id, message_id), &to_say);

      making
        .within(receiver.button_within(), receiver.settled_within())
        .await
        .ok_or(Unread::Refused(VoiceRefusal::Undecided))?
    }
  };

  let said = said_in.as_deref();
  let line = (text.as_str(), voice.as_str());
  let language = named_to(receiver, engine.as_ref(), (&agent, chat_id), said, voice_language, line).await;

  Ok(LineWords { language, text })
}

/// The words of a line just said made ahead of its sound button, where one was pressed in the room of late: one
/// line at a time, and none while a talk stands. All of it goes on behind the send, ending as the handle does.
pub fn make_ahead(receiver: &Receiver, chat_id: i64, message_id: i64) -> JoinHandle<()> {
  let receiver = receiver.clone();

  tokio::spawn(async move {
    let since = crate::now_ms() - VOICE_BRIEFING.made_ahead_days * 86_400_000;

    match line_words::asked_since(receiver.db(), chat_id, since).await {
      Ok(true) => {}
      Ok(false) => return,
      Err(why) => {
        eprintln!("chat {chat_id}: the words of line {message_id} are not made ahead: {why}");
        return;
      }
    }

    let turn = receiver.wordings().ahead.clone();
    let _turn = turn.lock().await;
    let Ok(Saying {
      engine,
      words: Words::ToMake(to_say),
      ..
    }) = saying(&receiver, chat_id, message_id).await
    else {
      return;
    };

    if talk_lane::standing(&receiver, crate::now_ms()) > 0 {
      return;
    }

    making(&receiver, engine, (chat_id, message_id), to_say).made().await;
  })
}

/// A line's full reading: answered as it stands in the engine where one is waiting, speaking or done, made from
/// the line's own words otherwise. Only an agent's own line, in a voice its registration names, has one; a person
/// asks for it, so the whole switch is never read for it.
pub async fn reading(receiver: &Receiver, chat_id: i64, message_id: i64) -> Result<Reading, Unread> {
  let line = line_of(receiver, chat_id, message_id).await?.ok_or(Unread::NoLine)?;
  let (Some(text), agent) = (line.text, line.agent) else {
    return Err(Unread::NoLine);
  };
  let Some(voice) = voice_of(receiver, &agent).await else {
    return Err(Unread::Refused(VoiceRefusal::Voiceless {
      label: label_of(receiver, &agent).await,
    }));
  };
  let unreachable = |reason: String| Unread::Refused(VoiceRefusal::Unreachable { reason });
  let Some(engine) = receiver.units().speech_engine().await else {
    return Err(unreachable("no voice engine is configured".to_owned()));
  };
  let standing = engine
    .of_line(chat_id, message_id, FULL)
    .await
    .map_err(|why| unreachable(why.to_string()))?;

  let language = output_language::of(receiver, &agent).await.briefing;

  // A reading that stands for nothing is launched anew by asking for it again.
  if let Some(standing) = standing
    .first()
    .filter(|standing| stands(standing, language, &receiver.deployment().words.closings))
  {
    return Ok(Reading::of(standing));
  }

  let said = hearing::unmarked(receiver.db(), chat_id, message_id, text.clone())
    .await
    .map_err(NotReceived::from)?;
  let speech = said_as_speech(engine.as_ref(), chat_id, message_id).await;
  let spoken = said != text || speech.is_some();
  let stated = speech.flatten().filter(|_| language.is_none());
  let to_say = ToSay {
    said: stated.clone(),
    spoken,
    agent: agent.clone(),
    text: said,
    language,
    voice: voice.clone(),
  };
  // A line not worded for the ear is read as it stands; only a translation or an open reading stops it.
  let text = ear_words(receiver, &engine, (chat_id, message_id), to_say).await.map_err(|why| {
    eprintln!("chat {chat_id}: message {message_id} is not read: {why}");

    Unread::Refused(VoiceRefusal::Untranslated {
      language: language.map(|held| held.code().to_owned()).unwrap_or_default(),
    })
  })?;
  let text = text.ok_or(Unread::Refused(VoiceRefusal::Undecided))?;
  let line = (text.as_str(), voice.as_str());
  let named =
    named_to(receiver, engine.as_ref(), (&agent, chat_id), stated.as_deref(), language, line).await;
  let briefing = NewBriefing {
    voice_name: voice,
    language: named,
    text,
    chat_id,
    message_id: Some(message_id),
    kind: FULL.to_owned(),
    title: None,
    emotion: None,
    plays: false,
    key: None,
    asked_by: agent,
    spoken: None,
    laughs: None,
    cries: None,
    service: None,
    service_account: None,
    talk_account: None,
    talk: None,
    ahead_of: vec![],
    alerts: vec![],
  };
  match engine.brief(&briefing).await {
    Ok(taken) => Ok(Reading::of(&taken)),
    Err(why) if why.code() == Some(NOTHING_SAID) => Ok(Reading {
      state: "silent",
      briefing: None,
    }),
    Err(why) => Err(unreachable(why.to_string())),
  }
}

/// A voice briefing the agent asks for its own line (docs/voiced-notices.md, 「The voice briefing」): a summary of
/// the last line of a notice round while that round works, or a line's full reading given ahead of its chip.
/// Nothing is handed to another room's supervisor: a briefing is made only in the agent's own round, for a line
/// of its own.
pub async fn briefed(
  receiver: &Receiver,
  asker: &Asker,
  input: &BriefInput,
) -> Result<Vec<String>, String> {
  let agent = asker
    .agent_name
    .as_deref()
    .map(str::trim)
    .filter(|agent| !agent.is_empty())
    .ok_or_else(|| "no agent's round asks this briefing".to_owned())?
    .to_owned();

  if asker.job || !handed::own_round(receiver, asker) {
    return Err(
      "a briefing is made only in the agent's own round: call brief from a round working in the room of its line"
        .to_owned(),
    );
  }

  let chat = asker
    .room
    .ok_or_else(|| "no room names this briefing: call it in the room whose line it is".to_owned())?;
  let line = line_of(receiver, chat, input.message).await.map_err(|why| why.to_string())?;
  let Some(Line {
    text: Some(_),
    agent: line_agent,
    ..
  }) = line
  else {
    return Err(format!("no line {} of {agent} stands in chat {chat} to brief", input.message));
  };

  if line_agent.trim() != agent {
    return Err(format!("no line {} of {agent} stands in chat {chat} to brief", input.message));
  }

  if input.text.trim().is_empty() {
    return Err("the briefing has no words to say: write the words the voice reads in `text`".to_owned());
  }

  let emotion = match input.emotion.as_deref().map(str::trim).filter(|named| !named.is_empty()) {
    Some(named) if CHAT_ROUND.voice.knows(named) => Some(named.to_owned()),
    Some(named) => {
      return Err(
        SendRefusal::BriefEmotion {
          emotion: named.to_owned(),
          emotions: CHAT_ROUND.voice.emotions.join(", "),
        }
        .to_string(),
      );
    }
    None => None,
  };

  let Some(engine) = receiver.units().speech_engine().await else {
    return Err(SendRefusal::BriefNoEngine.to_string());
  };
  let Some(voice) = voice_of(receiver, &agent).await else {
    return Err(
      SendRefusal::BriefVoiceless {
        agent: agent.clone(),
      }
      .to_string(),
    );
  };

  let language = output_language::of(receiver, &agent).await.briefing;
  let other = language.and_then(|held| {
    let sentence = [Some(input.text.as_str()), input.title.as_deref()]
      .into_iter()
      .flatten()
      .find_map(|words| foreign(held, words, &input.as_is, &receiver.deployment().words.closings))?;

    Some(SendRefusal::OutputLanguage {
      language: held.code().to_owned(),
      sentence,
    })
  });

  if let Some(refusal) = other {
    return Err(refusal.to_string());
  }

  let named = given(input.language.as_deref());
  let spoken_in = of_line(receiver, &agent, Some(chat), named, language, &input.text);
  let inferred = spoken_in.as_ref().is_some_and(|one| one.inferred);
  let spoken = given(input.spoken.as_deref()).map(str::to_owned);
  let mut asked = NewConversion {
    text: input.text.clone(),
    spoken: spoken.clone(),
    laughs: input.laughs.clone(),
    cries: input.cries.clone(),
    language: spoken_in.map(|one| one.code),
    voice_name: Some(voice.clone()),
  };
  let kind = match input.kind {
    BriefKind::Summary => SUMMARY,
    BriefKind::Full => FULL,
  };
  let conversations = receiver
    .runner()
    .and_then(|runner| runner.round_conversations(&agent, asker.session.as_deref(), chat))
    .filter(|_| handed::round_room(asker) == Some(chat));
  let whole = conversations.as_ref().is_some_and(|conversations| conversations.notice_round(chat))
    && on(receiver, SWITCH).await
    && reads_whole(receiver, &agent).await.map_err(|why| why.detail)?;
  // Whether this briefing is one that plays unasked: a summary, or a line's whole reading where one is chosen.
  let automatic = match input.kind {
    BriefKind::Summary => true,
    BriefKind::Full => {
      whole
        && conversations
          .as_ref()
          .is_some_and(|conversations| conversations.unbriefed_notice_line(chat, input.message))
    }
  };

  if whole && input.kind == BriefKind::Summary {
    return Err(SendRefusal::BriefWhole.to_string());
  }

  if automatic {
    let unsaid = input.kind == BriefKind::Summary
      && !conversations
        .as_ref()
        .is_some_and(|conversations| conversations.notice_line(chat, input.message));

    if unsaid {
      return Err(format!(
        "message {} is not the last line of a notice round of {agent} in chat {chat}: a summary is made only for \
           that line, after saying it in the notice round",
        input.message
      ));
    }

    if !on(receiver, SWITCH).await {
      return Ok(vec![fill_marks(&CHAT_ROUND.brief.off, &[("message", &input.message.to_string())])]);
    }

    checked(engine.as_ref(), &mut asked, named.is_some(), inferred, Holds::All)
      .await
      .map_err(|why| why.why)?;

    let briefing = NewBriefing {
      voice_name: voice,
      language: asked.language,
      text: input.text.clone(),
      chat_id: chat,
      message_id: Some(input.message),
      kind: SUMMARY.to_owned(),
      title: input
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_owned),
      emotion,
      plays: on(receiver, AUTOPLAY).await,
      key: None,
      asked_by: agent.clone(),
      spoken,
      laughs: input.laughs.clone(),
      cries: input.cries.clone(),
      service: None,
      service_account: None,
      talk_account: None,
      talk: None,
      ahead_of: vec![],
      alerts: vec![],
    };

    let taken = match hand_over_summary(receiver, engine.as_ref(), &briefing).await {
      Some(Ok(taken)) => taken,
      Some(Err(why)) => return Err(format!("the voice engine did not take the briefing: {why}")),
      None => {
        return Ok(vec![fill_marks(&CHAT_ROUND.brief.off, &[("message", &input.message.to_string())])]);
      }
    };

    if let Some(conversations) = conversations {
      match input.kind {
        BriefKind::Summary => conversations.summarised(chat, input.message),
        BriefKind::Full => conversations.read_whole(chat, input.message),
      }
    }

    Ok(vec![fill_marks(
      &CHAT_ROUND.brief.made,
      &[("kind", kind), ("id", &taken.id.to_string()), ("message", &input.message.to_string())],
    )])
  } else {
    let standing = engine
      .of_line(chat, input.message, FULL)
      .await
      .map_err(|why| format!("the voice engine did not answer: {why}"))?;

    if let Some(standing) = standing
      .first()
      .filter(|standing| stands(standing, language, &receiver.deployment().words.closings))
    {
      return Ok(vec![fill_marks(
        &CHAT_ROUND.brief.standing,
        &[("message", &input.message.to_string()), ("id", &standing.id.to_string())],
      )]);
    }

    checked(engine.as_ref(), &mut asked, named.is_some(), inferred, Holds::All)
      .await
      .map_err(|why| why.why)?;

    let briefing = NewBriefing {
      voice_name: voice,
      language: asked.language,
      text: input.text.clone(),
      chat_id: chat,
      message_id: Some(input.message),
      kind: FULL.to_owned(),
      title: None,
      emotion,
      plays: false,
      key: None,
      asked_by: agent.clone(),
      spoken,
      laughs: input.laughs.clone(),
      cries: input.cries.clone(),
      service: None,
      service_account: None,
      talk_account: None,
      talk: None,
      ahead_of: vec![],
      alerts: vec![],
    };
    let taken = engine
      .brief(&briefing)
      .await
      .map_err(|why| format!("the voice engine did not take the briefing: {why}"))?;

    Ok(vec![fill_marks(
      &CHAT_ROUND.brief.made,
      &[("kind", kind), ("id", &taken.id.to_string()), ("message", &input.message.to_string())],
    )])
  }
}
