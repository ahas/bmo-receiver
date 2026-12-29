//! The voice briefing's whole switch (docs/voiced-notices.md, 「The switches」): how a stop the engine did not take
//! is asked again; and how an answer said aloud is waited on (docs/voiced-notices.md, 「An answer said aloud」).

use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceBriefing {
  /// How long the receiver waits before asking the engine to stop again, in milliseconds.
  pub stop_again_ms: u64,
  /// How often an answer's speech is read while the engine speaks it, in milliseconds.
  pub speech_read_every_ms: u64,
  /// How long an answer's speech may go with no new sound before the answer goes out written, in milliseconds.
  pub speech_within_ms: u64,
  /// How long a line's translation into its briefing language is waited for, in milliseconds.
  pub translate_within_ms: u64,
  /// How long the words a text is said in are waited for before it is read as it stands, in milliseconds.
  pub aloud_within_ms: u64,
  /// How long the work making those words goes on, whoever still waits for them, in milliseconds.
  pub aloud_made_within_ms: u64,
  /// How long the words a sound button asks for are waited for before they are taken as far as they are worded,
  /// in milliseconds.
  pub button_within_ms: u64,
  /// How many days after a sound button's press in a room the words of its new lines are made ahead.
  pub made_ahead_days: i64,
  /// What every asking says of figures, but one on a line the engine refused.
  pub figures_note: String,
  /// The first asking's note on a written text's words the voice cannot read, `{words}` naming them.
  pub first_unread_note: String,
  /// The first asking's note on a written text the engine refused, `{why}` in the engine's sentence.
  pub first_refused_note: String,
  /// The note on unread words of a line said aloud or of an answer, `{words}` naming them.
  pub unread_note: String,
  /// The note on a refused line said aloud or a refused answer, `{why}` in the engine's sentence.
  pub refused_note: String,
  /// How a word holding figures is named, `{word}` as written and `{shape}` as it is to be written.
  pub shaped_word: String,
  /// The mark of a run of letters in such a shape, `{letters}` naming them.
  pub sounded_letters: String,
  /// The note on figures the engine reads two ways, `{words}` naming each with both readings.
  pub readings_note: String,
  /// The note an answer with spelled-out figures is read back under.
  pub read_back_note: String,
  /// The second asking's note on figures and item numbers an answer changed, `{words}` naming them.
  pub changed_note: String,
  /// The note on a text whose sentences all speak politely.
  pub polite_note: String,
  /// The note on a text whose sentences all speak casually.
  pub casual_note: String,
  /// The second asking's note on an answer that changed how the text speaks, `{words}` naming where.
  pub speech_note: String,
  /// What an agent is told once its spoken words were left written, `{reason}` saying why.
  pub unsaid_notice: String,
}

crate::part!(pub VOICE_BRIEFING: VoiceBriefing = "voice-briefing.toml");
