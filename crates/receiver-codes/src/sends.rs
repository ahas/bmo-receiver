//! A send refused before anything went (docs/messages.md, 「What an agent can send back」; docs/chat-mcp.md).
//! One stopped on purpose, for the state of its round, opens its sentence with a mark that `held_back` reads.

use bmo_chat_client::ChatCapability;
use http::StatusCode;
use strum::{IntoStaticStr, VariantNames};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error, IntoStaticStr, VariantNames)]
#[strum(serialize_all = "kebab-case")]
pub enum SendRefusal {
  /// The road the room is answered on does not perform the verb, as its chat service declares.
  #[error("the road {road} does not perform `{}`", verb_word(.verb))]
  VerbRefused { road: String, verb: ChatCapability },
  /// Another agent answers the room, and the asker does not.
  #[error("another agent answers this room, so {agent} cannot send into it")]
  AnotherAgentsRoom { agent: String },
  /// The room is read-only: it is read in the owner's account alone, and no agent sends into it.
  #[error("the room {room} is read-only, read in the owner's account alone, so nothing is sent into it")]
  ReadOnlyRoom { room: i64 },
  /// The room is archived and locked: its record stands and nothing more is said in it.
  #[error("the room {room} is archived and locked, so nothing is sent into it")]
  ArchivedRoom { room: i64 },
  /// The asker's role gives no sending.
  #[error("the role of {agent} gives no sending")]
  RoleWithoutSends { agent: String },
  /// The road refused a sticker; the list says which there are.
  #[error("{refusal} (--list shows the stickers there are)")]
  Sticker { refusal: String },
  /// Not one picture of a send went.
  #[error("{road}: not one picture went")]
  NoPicture { road: String },
  /// The road cannot send under the asking agent's name.
  #[error("{road} cannot send under the name of {agent}")]
  SpeakerRefused { road: String, agent: String },
  /// The road gave the asking agent no number, so it cannot send under that name.
  #[error("{road} gave {agent} no number, so it cannot send under that name")]
  Unnumbered { road: String, agent: String },
  /// A picture named by neither a web address nor a file of the data root.
  #[error("{url} is neither a web address nor a file of the data root")]
  NotAnAddress { url: String },
  /// A file named outside the asker's data root.
  #[error("{path} is outside the data root of {agent}, so it is not sent")]
  OutsideDataRoot { path: String, agent: String },
  /// A file of the data root that is not there.
  #[error("{path} is not a file on this machine")]
  MissingFile { path: String },
  /// A picture named by a web address that could not be fetched.
  #[error("the picture at {url} could not be fetched")]
  PictureUnfetched { url: String },
  /// A file the send went with could not be kept beside its message.
  #[error("the file {name} could not be kept")]
  FileNotKept { name: String },
  /// The files of a send into a room the record alone holds were not kept, so its line was taken back.
  #[error("nothing was sent, since the line was taken back: {why}; send it again once that is mended")]
  LineTakenBack { why: String },
  /// A message stands without a file it was sent with, or a chat service did not take it.
  #[error(
    "{} did not arrive whole: {why}; it already stands in the room, so do not send the whole of it again",
    numbered(.message)
  )]
  FileUnattached { message: Option<i64>, why: String },
  /// A send of files whose service did not say whether it took them.
  #[error(
    "{road} did not say whether the files went: {why}; they may already be in the room, so look there before \
     sending them again"
  )]
  MayHaveGone { road: String, why: String },
  /// A file of another room's folder, which belongs to that room.
  #[error("the file belongs to the room {room}, so it is not sent here")]
  OtherRoomsFile { room: i64 },
  /// A job asked to send a room's file, which a check never takes.
  #[error("a job never sends a file a room keeps; make the material for the check yourself")]
  JobSendsRoomFile,
  /// The agent's session asked a send into a room while its quiet round works there: a round no room's words
  /// opened that holds only agent-only rows, of which nothing goes into the room.
  #[error(
    "[held back: quiet] this is a quiet round of {agent} in the room {room}: no one in the room called you, and the instructions it \
     carries are for you alone, so nothing is sent into the room from it; act on them with your other tools and \
     put no words in the room"
  )]
  Quiet { agent: String, room: i64 },
  /// The agent's session asked a send into the room it is being closed in, from the send that closes it, of which
  /// nothing goes into the room.
  #[error(
    "[held back: closing] this send closes the session of {agent}, so nothing is sent into the room {room} from it; finish the work \
     with your other tools and put no words in the room"
  )]
  Closing { agent: String, room: i64 },
  /// A send asked for a round that no longer stands, or holds nothing yet to speak with.
  #[error(
    "[held back: no-round] nothing was sent: no round of {agent} that can speak stands in the room {room} now, so calling again in \
    this turn will not help; end this turn, and say it in your next round, which opens with what is still \
    waiting for you"
  )]
  NoRound { agent: String, room: i64 },
  /// A send of a round its agent's reset overtook.
  #[error(
    "[held back: overtaken] nothing was sent: {agent} was reset after this round began, so nothing the round \
     does is kept any more: end the round without another call"
  )]
  Overtaken { agent: String },
  /// The agent's round asked a send into a room where a person said words its program has not read; `words` are
  /// their lines.
  #[error(
    "[held back: new-words] nothing was sent into the room {room}: these words came there that you had not read:\n{words}\nThey may \
     show once more as new messages. Answer them together with what you were saying, once; where they have nothing \
     to do with it, make the same call again unchanged"
  )]
  NewWords { room: i64, words: String },
  /// `speak` named an emotion outside the set an answer is said with.
  #[error("{emotion} is not an emotion an answer is said with; name one of {emotions}, or none")]
  SpeakEmotion { emotion: String, emotions: String },
  /// `speak` asked by an agent whose registration names no voice.
  #[error("{agent} has no voice of its own, so its answer goes out written; nothing was marked")]
  SpeakVoiceless { agent: String },
  /// `speak` asked where no voice engine is named, so nothing is spoken.
  #[error("no voice engine is named, so the answer goes out written; nothing was marked")]
  SpeakNoEngine,
  /// The voice engine's check refused a line of `speak` or `brief`; the engine's sentence says what to mend.
  #[error("{found}")]
  SpeakUnconverted { found: String },
  /// A line of `brief` or `speak` sent with no spoken words though the conversion leaves a word read two ways, or,
  /// outside a live talk, words the voice cannot read.
  #[error(
    "the voice cannot read {words}: write the whole line in `spoken` as it is said, those words as they sound in \
     the line's language and a word named with two readings as the one the sentence means, and call again"
  )]
  SpeakUnread { words: String },
  /// `brief` asked for a summary in a notice round whose account hears every line whole.
  #[error(
    "this account hears every notice whole, so no summary is made: call brief again with kind full and the whole \
     line written as a spoken script"
  )]
  BriefWhole,
  /// `brief` named an emotion outside the set a briefing is said with.
  #[error("{emotion} is not an emotion a briefing is said with; name one of {emotions}, or none")]
  BriefEmotion { emotion: String, emotions: String },
  /// `brief` asked by an agent whose registration names no voice.
  #[error("{agent} has no voice of its own, so no briefing was made for its line")]
  BriefVoiceless { agent: String },
  /// `brief` asked where no voice engine is named, so no briefing was made.
  #[error("no voice engine is named, so no briefing was made")]
  BriefNoEngine,
  /// Words of the agent's own that are not in the language its setting holds them to.
  #[error(
    "what goes out here is written in {language}, and this is not: “{sentence}”. Write it again in {language}; a \
     translation that was asked for or a quoted original goes in asIs exactly as the words hold it, and code and \
     commands go in backticks"
  )]
  OutputLanguage { language: String, sentence: String },
  /// The written words of a `speak` that are not in the voice language, with no spoken words beside them.
  #[error(
    "what is said aloud here is in {language}, and `text` is not: “{sentence}”. Keep `text` as it is written and \
     give in `spoken` the words to say in {language}"
  )]
  SpeakOtherLanguage { language: String, sentence: String },
  /// Spoken words, or a sound's transcript, that are not in the voice language.
  #[error(
    "what is said aloud here is in {language}, and this is not: “{sentence}”. Say it in {language} with speak; a \
     translation that was asked for or a quoted original goes in asIs exactly as the words hold it"
  )]
  SpokenLanguage { language: String, sentence: String },
  /// A sound file sent with no transcript where what is said is held to a language.
  #[error(
    "what is said aloud here is in {language}: give in `transcript` what the sound says, or say the words with speak"
  )]
  VoiceUntranscribed { language: String },
  /// A phrase of `asIs` the words do not hold.
  #[error("the words do not hold “{phrase}” as asIs names it: write each phrase exactly as they hold it")]
  AsIsAbsent { phrase: String },
  /// A word of `laughs` or `cries` the words do not hold.
  #[error("the words do not hold “{phrase}” as {list} names it: write it exactly as they hold it")]
  NoiseAbsent { list: String, phrase: String },
}

/// The code of a send stopped on purpose, read from the mark its sentence opens with; none for a refusal, which
/// the send failed on.
pub fn held_back(said: &str) -> Option<&str> {
  said.strip_prefix("[held back: ")?.split_once("] ").map(|(code, _)| code)
}

// A message as a refusal names it, by its number where it has one.
fn numbered(message: &Option<i64>) -> String {
  message.map_or_else(|| "the message".to_owned(), |number| format!("message {number}"))
}

impl SendRefusal {
  fn answers(&self) -> StatusCode {
    match self {
      Self::NotAnAddress { .. } | Self::MissingFile { .. } => StatusCode::BAD_REQUEST,
      Self::OutsideDataRoot { .. } => StatusCode::FORBIDDEN,
      Self::PictureUnfetched { .. }
      | Self::FileNotKept { .. }
      | Self::LineTakenBack { .. }
      | Self::FileUnattached { .. }
      | Self::MayHaveGone { .. } => StatusCode::BAD_GATEWAY,
      Self::AnotherAgentsRoom { .. }
      | Self::ReadOnlyRoom { .. }
      | Self::RoleWithoutSends { .. }
      | Self::OtherRoomsFile { .. }
      | Self::JobSendsRoomFile => StatusCode::FORBIDDEN,
      Self::VerbRefused { .. }
      | Self::Sticker { .. }
      | Self::NoPicture { .. }
      | Self::SpeakerRefused { .. }
      | Self::Unnumbered { .. }
      | Self::ArchivedRoom { .. }
      | Self::Quiet { .. }
      | Self::Closing { .. }
      | Self::NoRound { .. }
      | Self::Overtaken { .. }
      | Self::NewWords { .. }
      | Self::SpeakVoiceless { .. }
      | Self::SpeakNoEngine
      | Self::BriefVoiceless { .. }
      | Self::BriefNoEngine
      | Self::BriefWhole => StatusCode::CONFLICT,
      Self::SpeakEmotion { .. }
      | Self::BriefEmotion { .. }
      | Self::AsIsAbsent { .. }
      | Self::NoiseAbsent { .. } => StatusCode::BAD_REQUEST,
      Self::SpeakUnconverted { .. }
      | Self::SpeakUnread { .. }
      | Self::OutputLanguage { .. }
      | Self::SpeakOtherLanguage { .. }
      | Self::SpokenLanguage { .. }
      | Self::VoiceUntranscribed { .. } => StatusCode::UNPROCESSABLE_ENTITY,
    }
  }
}

coded!(SendRefusal);
refused!(SendRefusal);

// A capability as the chat protocol names it on the wire.
fn verb_word(verb: &ChatCapability) -> String {
  serde_json::to_value(verb)
    .ok()
    .and_then(|word| word.as_str().map(str::to_owned))
    .unwrap_or_default()
}
