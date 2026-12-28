//! The words a text is said in (docs/voiced-notices.md, 「The words a text is said in」): a text written for the eye
//! asked of the agency's narrator in the writing rules of the `speak` and `brief` manual, and any words the engine
//! could not read asked once more.

use futures_util::future::join_all;
use receiver_policy::fill_marks;
use receiver_policy::scripts::{SCRIPTS, holds_any};
use receiver_policy::voice_briefing::VOICE_BRIEFING;
use receiver_ports::http::PortFailure;
use receiver_ports::speech::{Conversion, NewConversion, SpeechEngine};
use room_calls::output_language::{Language, foreign};

use super::briefing::cut;
use super::output_language::spoken_code;
use crate::accounts::{Concerned, concerned_with};
use crate::receiver::Receiver;

const MANUAL: &str = include_str!("../../tools/send/aloud.md");

const RULES_HEADING: &str = "## How words are said aloud\n";

/// The most characters of a text one narration takes.
pub const PART: usize = 1_200;

// The code the engine refuses a line with that it says only from written-out words.
const SPOKEN_NEEDED: &str = "spoken-needed";

/// A text on its way to the voice.
#[derive(Debug, Clone, Copy)]
pub struct Unsaid<'a> {
  /// The agent whose line it is.
  pub agent: &'a str,
  pub text: &'a str,
  /// The language it is said in; its own where none holds it.
  pub language: Option<Language>,
  /// Whether its words are already sentences said aloud, so only unread words are asked of the narrator.
  pub spoken: bool,
  /// The voice that says it.
  pub voice: &'a str,
}

/// The writing rules of the manual, as the narrator is handed them.
pub fn rules() -> &'static str {
  let from = MANUAL.split_once(RULES_HEADING).map_or("", |(_, from)| from);

  from.split_once("\n## ").map_or(from, |(rules, _)| rules).trim()
}

/// The words of a converted line the voice cannot read: those holding a letter, and in Korean those holding a
/// figure, which an English voice says as written.
pub fn unread(conversion: &Conversion) -> Vec<&str> {
  let korean = conversion.language.starts_with(Language::Korean.code());

  conversion
    .left
    .iter()
    .map(|left| left.written.as_str())
    .filter(|word| word.chars().any(char::is_alphabetic) || (korean && word.chars().any(char::is_numeric)))
    .collect()
}

/// The text the engine is to be handed for `unsaid`, part by part; a part no answer came for within the bound
/// stands as it was written.
pub async fn worded(receiver: &Receiver, engine: &dyn SpeechEngine, unsaid: Unsaid<'_>) -> String {
  let owner = match concerned_with(receiver, unsaid.agent).await {
    Concerned::Account(account) => Some(account),
    Concerned::Administrator => None,
  };
  let parts = cut(unsaid.text, PART);
  let mut said: Vec<String> = parts.iter().map(|part| (*part).to_owned()).collect();
  let work = join_all(
    said
      .iter_mut()
      .filter(|part| !part.trim().is_empty())
      .map(|part| word(receiver, engine, unsaid, owner, part)),
  );

  if tokio::time::timeout(receiver.aloud_within(), work).await.is_err() {
    eprintln!("a line of {} is said as far as it was worded: the bound passed", unsaid.agent);
  }

  said.concat()
}

// One part worded in place.
async fn word(
  receiver: &Receiver,
  engine: &dyn SpeechEngine,
  unsaid: Unsaid<'_>,
  owner: Option<i64>,
  part: &mut String,
) {
  if !unsaid.spoken && !narrate(receiver, unsaid, owner, rules(), part).await {
    return;
  }

  let asked = NewConversion {
    text: part.trim().to_owned(),
    spoken: None,
    laughs: None,
    cries: None,
    language: spoken_code(unsaid.language, part),
    voice_name: Some(unsaid.voice.to_owned()),
  };
  let mend = match engine.convert(&asked).await {
    Ok(conversion) => {
      let words = unread(&conversion);

      if words.is_empty() {
        return;
      }

      fill_marks(&VOICE_BRIEFING.unread_note, &[("words", &words.join(", "))])
    }
    Err(PortFailure::Answered {
      answer: Some(refused),
      ..
    }) if refused.code == SPOKEN_NEEDED => {
      fill_marks(&VOICE_BRIEFING.refused_note, &[("why", &refused.error)])
    }
    Err(why) => {
      eprintln!("a line of {} goes on unchecked by the voice engine: {why}", unsaid.agent);
      return;
    }
  };

  narrate(receiver, unsaid, owner, &format!("{}\n\n{mend}", rules()), part).await;
}

// The part replaced by the narrator's answer, the white space around it kept; whether it was.
async fn narrate(
  receiver: &Receiver,
  unsaid: Unsaid<'_>,
  owner: Option<i64>,
  note: &str,
  part: &mut String,
) -> bool {
  let language = unsaid.language.map_or("the language the text is written in", Language::name);
  let text = part.trim();
  let answer = match receiver.units().agency.aloud(language, text, note, owner).await {
    Ok(answer) => answer,
    Err(why) => {
      eprintln!("a line of {} is not worded for the ear: {why}", unsaid.agent);
      return false;
    }
  };
  let answer = answer.trim();

  if answer.is_empty() || !same_language(unsaid.language, text, answer) {
    eprintln!(
      "a line of {} is not worded for the ear: the answer is empty or in another language",
      unsaid.agent
    );
    return false;
  }

  let lead = part.len() - part.trim_start().len();
  let tail = part.trim_end().len();
  *part = format!("{}{answer}{}", &part[..lead], &part[tail..]);

  true
}

// Whether an answer stands in the language held, or, where none is, holds Hangul just where its text does.
fn same_language(held: Option<Language>, text: &str, answer: &str) -> bool {
  let hangul = |words: &str| words.chars().any(|one| holds_any(&SCRIPTS.hangul_letters, one));

  match held {
    Some(held) => foreign(held, answer, &[]).is_none(),
    None => hangul(text) == hangul(answer),
  }
}
