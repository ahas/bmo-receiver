//! The voice engine's port: a briefing taken in and read, its sound fetched and its line named, the briefings a line
//! holds looked up, and one briefing stopped, or those of one kind, in every room or in one, a voice print learned, read and
//! deleted (`docs/boundary-api.md`, 「The speech slot」; the voice's
//! `docs/boundary-api.md`, 「Briefings」). Bodies are camelCase, behind the bearer token the configuration holds for
//! it.

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures_util::future::BoxFuture;
use reqwest::Method;
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::http::{Answer, Caller, Patience, Peer};

/// The most characters of words the engine takes one briefing with.
pub const MOST_CHARACTERS: usize = 10_000;

/// A notification sound joined into a line's own sound: the name the voice gives it, and how many characters (Unicode
/// scalar values) of the words said stand before the ones it is heard before, counted in `spoken` where it is given
/// and in `text` otherwise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BriefingAlert {
  pub sound: String,
  pub at: usize,
}

/// A line to speak for a room, as the engine takes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewBriefing {
  pub voice_name: String,
  pub text: String,
  /// The words the voice says, as the caller wrote them after the conversion; the engine's mechanical conversion of
  /// `text` where absent.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub spoken: Option<String>,
  /// The words of the line that write laughter, which the engine leaves out of what is said; absent, the engine finds
  /// them by their shape, and empty, it leaves none out.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub laughs: Option<Vec<String>>,
  /// The words of the line that write crying, as `laughs` for laughter.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub cries: Option<Vec<String>>,
  /// The language the line is said in; the one the engine reads off the words where absent.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub language: Option<String>,
  pub chat_id: i64,
  pub message_id: Option<i64>,
  /// `summary`, `full` or `speech`.
  pub kind: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub title: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub emotion: Option<String>,
  pub plays: bool,
  /// The caller's own name for the line, so a second ask of the same line answers the first briefing.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub key: Option<String>,
  /// The agent whose line it speaks, kept with the line as given.
  pub asked_by: String,
  /// The registered speech service that says the line, and the account it says it for.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub service: Option<i64>,
  #[serde(skip)]
  pub service_account: Option<i64>,
  /// The account whose live talk the line is said in; none where it is said in no talk.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub talk_account: Option<i64>,
  /// The live talk the line is made in, by which the engine orders its making; none for a line of none.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub talk: Option<String>,
  /// The briefings of that talk this one is played before.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub ahead_of: Vec<i64>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub alerts: Vec<BriefingAlert>,
}

/// Who spoke in a recording, as the engine judged it. It names a key and never a person.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Speaker {
  /// The key a registered person's voice print was kept under; none for a voice not recognised or not judged.
  #[serde(default)]
  pub key: Option<String>,
  /// The number, from 1, of an unrecognised voice within the talk.
  #[serde(default)]
  pub unknown: Option<i64>,
  /// How many different voices the talk has heard so far.
  #[serde(default)]
  pub voices: i64,
  /// The number the recording is learned by (`learn`); none where it was not judged.
  #[serde(default)]
  pub utterance: Option<u64>,
  /// The best score against the registered people; none where nobody is registered or it was not judged.
  #[serde(default)]
  pub score: Option<f32>,
  /// The number of this voice within a live talk, which stays once it is named.
  #[serde(default)]
  pub number: Option<i64>,
  /// Whether no more is to be told of who the voice is.
  #[serde(default)]
  pub settled: bool,
  /// Whether the recording is sure enough to be added to its person's print.
  #[serde(default)]
  pub sure: bool,
}

/// A line, with the spoken words a caller would have for it where it gave any, put to the engine's check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewConversion {
  pub text: String,
  /// The words the caller would have the voice say; the check is of `text` alone where absent.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub spoken: Option<String>,
  /// The words of the line that write laughter, which the engine leaves out of what is said; absent, the engine finds
  /// them by their shape, and empty, it leaves none out.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub laughs: Option<Vec<String>>,
  /// The words of the line that write crying, as `laughs` for laughter.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub cries: Option<Vec<String>>,
  /// The language the line is said in; the one the engine reads off the words where absent.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub language: Option<String>,
  /// The voice that would say the line, where the engine's own voice says it.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub voice_name: Option<String>,
}

/// What the engine's conversion answers for a line that stands to its check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Conversion {
  /// The words the voice would be handed.
  pub spoken: String,
  /// The language the line was converted in; empty where the engine names none.
  #[serde(default)]
  pub language: String,
  /// The words the conversion left as written.
  #[serde(default)]
  pub left: Vec<LeftWord>,
  /// The first thing the check finds in the converted words.
  #[serde(default)]
  pub found: Option<String>,
  /// How each sentence of the written text closes, in order; empty for a language with no speech levels told.
  #[serde(default)]
  pub closings: Vec<Closing>,
}

/// One sentence's close: the word it ends on and whether that speaks politely.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Closing {
  pub word: String,
  pub polite: bool,
}

/// One word the conversion left, whole as the line wrote it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftWord {
  pub written: String,
  /// Whether no voice can say the word as written.
  #[serde(default)]
  pub unread: bool,
  /// Both readings of a figure only the sentence tells apart; empty for every other word.
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub readings: Vec<String>,
}

/// A briefing as the receiver reads it: its id, its kind and where it stands, and the synthesis that speaks it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Briefing {
  pub id: i64,
  /// The room it was spoken for.
  pub chat_id: i64,
  pub kind: String,
  /// `waiting`, `speaking`, `done`, `failed` or `stopped`.
  pub state: String,
  #[serde(default)]
  pub synthesis_id: Option<i64>,
  /// What it speaks; none on a briefing the engine did not speak.
  #[serde(default)]
  pub text: Option<String>,
  /// The words the voice says of it; none until they stand.
  #[serde(default)]
  pub spoken: Option<String>,
  /// The code of the language it is said in; `und` where nothing names one.
  #[serde(default)]
  pub language: Option<String>,
  /// Why the engine says it failed, in one sentence; none on a briefing that did not fail.
  #[serde(default)]
  pub failure: Option<String>,
  /// How many bytes of its sound stand so far, while the engine makes it.
  #[serde(default)]
  pub sound_bytes: Option<u64>,
  /// The message it speaks, none while it awaits one.
  #[serde(default)]
  pub message_id: Option<i64>,
}

/// How long the piece of a speech's sound after a byte was waited for, as the engine got it and as its node wrote it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PieceWait {
  pub engine_wait_ms: u64,
  #[serde(default)]
  pub node_wait_ms: Option<u64>,
}

/// What the engine says of a voice print it keeps.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Print {
  /// How much speech the print holds.
  pub seconds: f64,
  /// When its person consented, in epoch milliseconds.
  pub consented_at: i64,
}

/// One word of a text and when it is said in a sound, in milliseconds from the sound's start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WordMark {
  pub text: String,
  pub start_ms: u64,
  pub end_ms: u64,
}

/// What the engine hears in a recording: its words and how long it runs.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Words {
  pub text: String,
  pub seconds: f64,
}

#[derive(Serialize)]
struct Aligning<'a> {
  audio: String,
  text: &'a str,
}

#[derive(Deserialize)]
struct Alignment {
  marks: Vec<WordMark>,
}

#[derive(Serialize)]
struct Learning<'a> {
  talk: &'a str,
  utterances: &'a [u64],
  #[serde(skip_serializing_if = "Option::is_none")]
  consent: Option<&'a str>,
}

/// A briefing's line, named or let go.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Line {
  message_id: Option<i64>,
}

#[derive(Deserialize)]
struct Page {
  items: Vec<Briefing>,
}

// Which briefings a stop ends: those of one kind, in one room or in every room where it names none.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Stop<'a> {
  #[serde(skip_serializing_if = "Option::is_none")]
  chat_id: Option<i64>,
  kind: &'a str,
}

/// How a line of a live talk stands where its sound goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum HeardPhase {
  Playing,
  Paused,
  Ended,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Heard {
  phase: HeardPhase,
  place_ms: i64,
  ago_ms: u64,
}

/// Every call the receiver makes on the voice engine.
pub trait SpeechEngine: Send + Sync {
  /// What is heard in `sound`, a WAV: by the registered speech service named, which `account` uses, else by the
  /// engine's own server. Its caller has a person waiting, so a refused connection is not waited for.
  fn hear<'a>(&'a self, sound: Vec<u8>, service: Option<i64>, account: i64)
  -> BoxFuture<'a, Answer<Words>>;

  /// When each word of `text` is said in `sound`, a WAV or an OGG/Opus; none where this sound can give no times,
  /// which asking again does not change. A failure is the engine not answering now, so a refused connection is
  /// not waited for.
  fn align<'a>(&'a self, sound: &'a [u8], text: &'a str) -> BoxFuture<'a, Answer<Option<Vec<WordMark>>>>;

  /// Utterances a talk heard taken into the print of `key`; a key with no print yet needs the version of the
  /// consent the person gave.
  fn learn<'a>(
    &'a self,
    key: &'a str,
    talk: &'a str,
    utterances: &'a [u64],
    consent: Option<&'a str>,
  ) -> BoxFuture<'a, Answer<()>>;

  /// The print kept under `key`; none where the engine keeps none it can use.
  fn print<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Answer<Option<Print>>>;

  /// The print under `key` deleted; a key with none is left as it is.
  fn delete_print<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Answer<()>>;

  /// A line put to the engine's check, answered 422 `unconverted-run` or `unspoken-language` where
  /// it cannot be said as given. The engine asks no model and keeps nothing.
  fn convert<'a>(&'a self, conversion: &'a NewConversion) -> BoxFuture<'a, Answer<Conversion>>;

  /// A briefing taken in, answered at once.
  fn brief<'a>(&'a self, briefing: &'a NewBriefing) -> BoxFuture<'a, Answer<Briefing>>;

  /// The briefings of one kind a line holds, newest first.
  fn of_line<'a>(
    &'a self,
    chat_id: i64,
    message_id: i64,
    kind: &'a str,
  ) -> BoxFuture<'a, Answer<Vec<Briefing>>>;

  /// Every room's briefings of one kind that have not ended stopped at once, answered with the briefings it
  /// stopped.
  fn stop_kind<'a>(&'a self, kind: &'a str) -> BoxFuture<'a, Answer<Vec<Briefing>>>;

  /// One room's briefings of one kind that have not ended stopped at once, answered with the briefings it stopped.
  fn stop_in<'a>(&'a self, chat_id: i64, kind: &'a str) -> BoxFuture<'a, Answer<Vec<Briefing>>>;

  /// One briefing stopped where it has not ended, answered as it then stands.
  fn stop(&self, briefing_id: i64) -> BoxFuture<'_, Answer<Briefing>>;

  /// One briefing as it stands.
  fn briefing(&self, briefing_id: i64) -> BoxFuture<'_, Answer<Briefing>>;

  /// A done briefing's sound, OGG/Opus.
  fn sound(&self, briefing_id: i64) -> BoxFuture<'_, Answer<Vec<u8>>>;

  /// A briefing's sound as it stands and as it is still made, OGG/Opus or WAV.
  fn sound_coming(&self, briefing_id: i64) -> BoxFuture<'_, Answer<Coming>>;

  /// How long the piece of a briefing's sound after its byte `from` was waited for; 404 where none is kept.
  fn piece_wait(&self, briefing_id: i64, from: u64) -> BoxFuture<'_, Answer<PieceWait>>;

  /// A briefing's line named, the message it went out as.
  fn name_line(&self, briefing_id: i64, message_id: i64) -> BoxFuture<'_, Answer<Briefing>>;

  /// Where a line whose sound the caller sends itself is heard: `ago_ms` before now its `place_ms` went out. Offered
  /// once, as a position asked again is stale.
  fn heard(
    &self,
    briefing_id: i64,
    phase: HeardPhase,
    place_ms: i64,
    ago_ms: u64,
  ) -> BoxFuture<'_, Answer<()>>;
}

/// A sound handed over piece by piece: its media type, and the pieces until it ends or breaks off.
#[derive(Debug)]
pub struct Coming {
  pub kind: String,
  pub chunks: mpsc::UnboundedReceiver<Result<Vec<u8>, String>>,
}

/// The voice engine over HTTP.
#[derive(Debug, Clone)]
pub struct HttpSpeech {
  caller: Caller,
}

impl HttpSpeech {
  pub fn new(peer: &Peer) -> Self {
    Self::with_caller(Caller::new(peer))
  }

  pub fn with_caller(caller: Caller) -> Self {
    Self { caller }
  }
}

impl SpeechEngine for HttpSpeech {
  fn hear<'a>(
    &'a self,
    sound: Vec<u8>,
    service: Option<i64>,
    account: i64,
  ) -> BoxFuture<'a, Answer<Words>> {
    Box::pin(async move {
      let once = Patience {
        every: Duration::ZERO,
        ..Patience::default()
      };
      let query: Vec<_> = service.map(|service| ("service", service.to_string())).into_iter().collect();
      let headers: Vec<_> = service.map(|_| ("owner-key", account.to_string())).into_iter().collect();

      self
        .caller
        .clone()
        .with_patience(once)
        .post_bytes(&["hearings"], &query, "audio/wav", sound, &headers)
        .await
    })
  }

  fn align<'a>(&'a self, sound: &'a [u8], text: &'a str) -> BoxFuture<'a, Answer<Option<Vec<WordMark>>>> {
    Box::pin(async move {
      let once = Patience {
        every: Duration::ZERO,
        ..Patience::default()
      };
      let asked = Aligning {
        audio: BASE64.encode(sound),
        text,
      };
      let answered: Answer<Alignment> =
        self.caller.clone().with_patience(once).post(&["alignments"], &asked).await;

      match answered {
        Ok(alignment) => Ok(Some(alignment.marks)),
        Err(failure) if failure.code() == Some("unreadable-sound") => Ok(None),
        Err(failure) => Err(failure),
      }
    })
  }

  fn learn<'a>(
    &'a self,
    key: &'a str,
    talk: &'a str,
    utterances: &'a [u64],
    consent: Option<&'a str>,
  ) -> BoxFuture<'a, Answer<()>> {
    Box::pin(async move {
      let learning = Learning {
        talk,
        utterances,
        consent,
      };
      let _: IgnoredAny = self.caller.post(&["voiceprints", key, "learnings"], &learning).await?;

      Ok(())
    })
  }

  fn print<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Answer<Option<Print>>> {
    Box::pin(async move { self.caller.found(&["voiceprints", key], &[]).await })
  }

  fn delete_print<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Answer<()>> {
    Box::pin(async move {
      match self.caller.emptied(&["voiceprints", key], &[]).await {
        Err(failure) if failure.status() == Some(404) => Ok(()),
        deleted => deleted,
      }
    })
  }

  fn convert<'a>(&'a self, conversion: &'a NewConversion) -> BoxFuture<'a, Answer<Conversion>> {
    Box::pin(async move { self.caller.post(&["spoken-conversions"], conversion).await })
  }

  fn brief<'a>(&'a self, briefing: &'a NewBriefing) -> BoxFuture<'a, Answer<Briefing>> {
    Box::pin(async move {
      let headers: Vec<_> = briefing
        .service_account
        .map(|account| ("owner-key", account.to_string()))
        .into_iter()
        .collect();

      self.caller.post_headed(&["briefings"], briefing, &headers).await
    })
  }

  fn of_line<'a>(
    &'a self,
    chat_id: i64,
    message_id: i64,
    kind: &'a str,
  ) -> BoxFuture<'a, Answer<Vec<Briefing>>> {
    Box::pin(async move {
      let query = [
        ("chatId", chat_id.to_string()),
        ("messageId", message_id.to_string()),
        ("kind", kind.to_owned()),
        ("limit", "10".to_owned()),
      ];
      let page: Page = self.caller.get(&["briefings"], &query).await?;

      Ok(page.items)
    })
  }

  fn stop_kind<'a>(&'a self, kind: &'a str) -> BoxFuture<'a, Answer<Vec<Briefing>>> {
    Box::pin(async move {
      let page: Page = self
        .caller
        .post(
          &["briefings", "stop"],
          &Stop {
            chat_id: None,
            kind,
          },
        )
        .await?;

      Ok(page.items)
    })
  }

  fn stop_in<'a>(&'a self, chat_id: i64, kind: &'a str) -> BoxFuture<'a, Answer<Vec<Briefing>>> {
    Box::pin(async move {
      let stop = Stop {
        chat_id: Some(chat_id),
        kind,
      };
      let page: Page = self.caller.post(&["briefings", "stop"], &stop).await?;

      Ok(page.items)
    })
  }

  fn stop(&self, briefing_id: i64) -> BoxFuture<'_, Answer<Briefing>> {
    Box::pin(async move { self.caller.post(&["briefings", &briefing_id.to_string(), "stop"], &()).await })
  }

  fn briefing(&self, briefing_id: i64) -> BoxFuture<'_, Answer<Briefing>> {
    Box::pin(async move { self.caller.get(&["briefings", &briefing_id.to_string()], &[]).await })
  }

  fn sound(&self, briefing_id: i64) -> BoxFuture<'_, Answer<Vec<u8>>> {
    Box::pin(async move {
      let id = briefing_id.to_string();
      let url = self.caller.url(&["briefings", &id, "sound"])?.to_string();
      let answer = self.caller.open(&["briefings", &id, "sound"], &[]).await?;
      let bytes = answer.bytes().await.map_err(|why| crate::http::PortFailure::Transport {
        url,
        why: why.to_string(),
      })?;

      Ok(bytes.to_vec())
    })
  }

  fn sound_coming(&self, briefing_id: i64) -> BoxFuture<'_, Answer<Coming>> {
    Box::pin(async move {
      let id = briefing_id.to_string();
      let mut answer = self.caller.open(&["briefings", &id, "sound"], &[]).await?;
      let kind = answer
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok())
        .unwrap_or_default()
        .to_owned();
      let (pieces, chunks) = mpsc::unbounded_channel();

      // Read as fast as it comes, so the engine never waits on how fast it is played.
      tokio::spawn(async move {
        loop {
          let piece = match answer.chunk().await {
            Ok(Some(bytes)) => Ok(bytes.to_vec()),
            Ok(None) => break,
            Err(why) => Err(why.to_string()),
          };
          let broken = piece.is_err();

          if pieces.send(piece).is_err() || broken {
            break;
          }
        }
      });

      Ok(Coming { kind, chunks })
    })
  }

  fn piece_wait(&self, briefing_id: i64, from: u64) -> BoxFuture<'_, Answer<PieceWait>> {
    Box::pin(async move {
      let once = Patience {
        every: Duration::ZERO,
        ..Patience::default()
      };

      self
        .caller
        .clone()
        .with_patience(once)
        .get(&["briefings", &briefing_id.to_string(), "pieces"], &[("from", from.to_string())])
        .await
    })
  }

  fn name_line(&self, briefing_id: i64, message_id: i64) -> BoxFuture<'_, Answer<Briefing>> {
    Box::pin(async move {
      let line = Line {
        message_id: Some(message_id),
      };

      self.caller.post(&["briefings", &briefing_id.to_string(), "line"], &line).await
    })
  }

  fn heard(
    &self,
    briefing_id: i64,
    phase: HeardPhase,
    place_ms: i64,
    ago_ms: u64,
  ) -> BoxFuture<'_, Answer<()>> {
    Box::pin(async move {
      let once = Patience {
        every: Duration::ZERO,
        ..Patience::default()
      };
      let said = Heard {
        phase,
        place_ms,
        ago_ms,
      };

      self
        .caller
        .clone()
        .with_patience(once)
        .done(Method::PUT, &["briefings", &briefing_id.to_string(), "heard"], &said)
        .await
    })
  }
}
