//! The languages a supervisor's outgoing words are held to, as its registration at the agency says
//! (docs/answer-checks.md, 「The language an answer goes out in」): what a send reads of them, how words read aloud
//! with no agent at work are put into one, and the line that tells a session of them.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::attach::answered_within;
use crate::receiver::Receiver;
use crate::store::settings;
use crate::{Fault, now_ms};
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::fill_marks;
use receiver_policy::voice_briefing::VOICE_BRIEFING;
use receiver_ports::agency::Scope;
use receiver_ports::http::PortFailure;
use receiver_ports::speech::{Conversion, NewConversion, SpeechEngine};
use room_calls::output_language::{Language, foreign};
use room_calls::writing::written_in;

/// The engine's code for a line in a language no engine of its voice sounds.
pub const UNSPOKEN_LANGUAGE: &str = "unspoken-language";

/// The language each kind of outgoing words is held to; none where the agent judges it itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputLanguages {
  pub message: Option<Language>,
  pub voice: Option<Language>,
  pub briefing: Option<Language>,
}

/// The agent's output languages, read afresh: the last read ones while the agency does not answer, and none at all
/// where none was ever read.
pub async fn read(receiver: &Receiver, agent: &str) -> Option<OutputLanguages> {
  match receiver.units().agency.supervisor(agent).await {
    Ok(found) => {
      let read = |setting: &str| {
        found
          .as_ref()
          .and_then(|found| found.row.get(setting))
          .and_then(Value::as_str)
          .and_then(|code| serde_json::from_value(Value::from(code)).ok())
      };
      let languages = OutputLanguages {
        message: read("messageLanguage"),
        voice: read("voiceLanguage"),
        briefing: read("briefingLanguage"),
      };

      receiver.keep_output_languages(agent, languages);

      Some(languages)
    }
    Err(why) => {
      eprintln!("the output languages of {agent} could not be read: {why}");

      receiver.kept_output_languages(agent)
    }
  }
}

/// The agent's output languages as a send is held to them: none where they were never read.
pub async fn of(receiver: &Receiver, agent: &str) -> OutputLanguages {
  read(receiver, agent).await.unwrap_or_default()
}

/// The language to name to the voice engine for `text` held to `language`: none where the words stand only by
/// what is kept as it is, so the engine reads their language off them.
pub fn spoken_code(language: Option<Language>, text: &str, closings: &str) -> Option<String> {
  language
    .filter(|language| foreign(*language, text, &[], closings).is_none())
    .map(|language| language.code().to_owned())
}

/// The language named to the voice engine for a line, `inferred` where neither the agent nor its setting said it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
  pub code: String,
  pub inferred: bool,
}

/// The language a line of `agent` is in, the first of: the one `said` for it, the agent's `setting` for this kind
/// of words, the one last surely heard in its live talk in the room `chat_id`, and the rooms' language. The last
/// two hold only where `text` is written in them.
pub fn of_line(
  receiver: &Receiver,
  agent: &str,
  chat_id: Option<i64>,
  said: Option<&str>,
  setting: Option<Language>,
  text: &str,
) -> Option<Named> {
  let told = |code: String| Named {
    code,
    inferred: false,
  };

  if let Some(code) = said {
    return Some(told(code.to_owned()));
  }

  if let Some(code) = spoken_code(setting, text, &receiver.deployment().words.closings) {
    return Some(told(code));
  }

  let heard = chat_id
    .and_then(|room| receiver.live_talks().talk_in(room, agent))
    .and_then(|talk| talk.floor.language());

  heard
    .into_iter()
    .chain([receiver.deployment().language.clone()])
    .find(|code| written_in(code, text))
    .map(|code| Named {
      code,
      inferred: true,
    })
}

/// The language a line is handed to the engine in, an inferred one only where the voice can sound it.
pub async fn named_to(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  (agent, chat_id): (&str, i64),
  said: Option<&str>,
  setting: Option<Language>,
  (text, voice): (&str, &str),
) -> Option<String> {
  let named = of_line(receiver, agent, Some(chat_id), said, setting, text)?;

  if !named.inferred {
    return Some(named.code);
  }

  let mut asked = NewConversion {
    text: text.to_owned(),
    spoken: None,
    laughs: None,
    cries: None,
    language: Some(named.code),
    voice_name: Some(voice.to_owned()),
  };

  if let Err(why) = converted(engine, &mut asked, true).await {
    eprintln!("chat {chat_id}: the language of a line of {agent} goes unchecked: {why}");
  }

  asked.language
}

/// What the engine makes of `asked`, an inferred language left unnamed where the voice has no engine that sounds
/// it, so a guess never holds back a line.
pub async fn converted(
  engine: &dyn SpeechEngine,
  asked: &mut NewConversion,
  inferred: bool,
) -> Result<Conversion, PortFailure> {
  match engine.convert(asked).await {
    Err(why) if inferred && why.code() == Some(UNSPOKEN_LANGUAGE) => {
      asked.language = None;
      engine.convert(asked).await
    }
    answer => answer,
  }
}

/// `text` in `language`: as it stands where it is, else as the gate translates it, or why there is none.
pub async fn translated(receiver: &Receiver, language: Language, text: &str) -> Result<String, String> {
  let closings = &receiver.deployment().words.closings;

  if foreign(language, text, &[], closings).is_none() {
    return Ok(text.to_owned());
  }

  let within = Duration::from_millis(VOICE_BRIEFING.translate_within_ms);
  let originals = [text.to_owned()];
  let readings = tokio::time::timeout(within, receiver.units().gate.translate(language.code(), &originals))
    .await
    .map_err(|_| format!("the gate did not translate within {} seconds", within.as_secs()))?
    .map_err(|why| format!("the gate did not translate: {why}"))?;

  readings
    .into_iter()
    .next()
    .filter(|reading| reading.whole && foreign(language, &reading.text, &[], closings).is_none())
    .map(|reading| reading.text)
    .ok_or_else(|| format!("the gate's translation is not whole in {}", language.code()))
}

/// The session a languages line went to, by its id and the generation it stood on.
#[derive(Debug, Serialize, Deserialize)]
struct Record {
  session: String,
  generation: Option<i64>,
  languages: OutputLanguages,
}

/// A languages line a round's prompt carries, recorded once the round's send is taken.
#[derive(Debug)]
pub struct Told {
  key: String,
  record: Record,
}

// The key the line told under a session scope is recorded by.
fn key(agent: &str, scope: Scope) -> String {
  match scope {
    Scope::Room { room } | Scope::OwnRoom { room } | Scope::LiveTalk { room } => {
      format!("language_told:{agent}:{}:{room}", scope.word())
    }
    _ => format!("language_told:{agent}:{}", scope.word()),
  }
}

/// The line told the agent's session under `scope` forgotten, as that session opens with nothing held.
pub async fn untold(receiver: &Receiver, agent: &str, scope: Scope) -> Result<(), Fault> {
  crate::store::settings::forget(receiver.db(), &key(agent, scope)).await
}

pub(super) async fn generation_of(receiver: &Receiver, session: &str) -> Option<i64> {
  let call = receiver.units().agency.state(session);
  let state = answered_within(receiver.answer_within(), "the session's state", call)
    .await
    .unwrap_or_default();

  state.generation.as_i64().filter(|generation| *generation > 0)
}

// One kind of words as the line names it.
fn named(language: Option<Language>) -> String {
  let said = &CHAT_ROUND.language;

  language
    .map_or_else(|| said.free.clone(), |language| fill_marks(&said.named, &[("name", language.name())]))
}

/// The line a round going on `session` under `scope` opens with, where that session and generation have not been
/// told the languages as they stand; a session never held to one is told nothing.
pub async fn line(
  receiver: &Receiver,
  agent: &str,
  scope: Scope,
  session: &str,
) -> Result<Option<(String, Told)>, Fault> {
  let Some(languages) = read(receiver, agent).await else {
    return Ok(None);
  };
  let key = key(agent, scope);
  let kept: Option<Record> = settings::get(receiver.db(), &key)
    .await?
    .and_then(|kept| serde_json::from_str(&kept).ok());
  let held = languages != OutputLanguages::default();

  if kept.is_none() && !held {
    return Ok(None);
  }

  let generation = generation_of(receiver, session).await;
  let owed = match &kept {
    Some(kept) if kept.session == session && kept.generation == generation => kept.languages != languages,
    _ => held,
  };

  if !owed {
    return Ok(None);
  }

  let said = &CHAT_ROUND.language;
  let text = fill_marks(
    &said.told,
    &[
      ("message", &named(languages.message)),
      ("voice", &named(languages.voice)),
      ("briefing", &named(languages.briefing)),
    ],
  );
  let record = Record {
    session: session.to_owned(),
    generation,
    languages,
  };

  Ok(Some((super::instructions::plain(&said.tag, &text, now_ms()), Told { key, record })))
}

/// The line recorded as told, its round's send taken by `session`, which names a session that had no generation
/// yet when the line was made.
pub async fn told(receiver: &Receiver, told: Told, session: Option<&str>) {
  let Told { key, mut record } = told;

  if record.generation.is_none() {
    if let Some(session) = session {
      record.session = session.to_owned();
    }

    record.generation = generation_of(receiver, &record.session).await;
  }

  let Ok(value) = serde_json::to_string(&record) else {
    return;
  };

  if let Err(why) = settings::set(receiver.db(), &key, &value).await {
    eprintln!("the languages told under {key} were not recorded: {}", why.detail);
  }
}
