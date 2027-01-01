//! The stand-in for the voice engine.

use std::collections::HashMap;
use std::sync::atomic::AtomicU64;

use receiver_ports::speech::{Closing, Coming, HeardPhase, PieceWait};

use super::*;

/// One learning the stand-in voice engine was asked: the key, the talk, the utterances and the consent.
pub type Learned = (String, String, Vec<u64>, Option<String>);

/// The voice engine, keeping every briefing it was handed and answering a line's briefings from them, each in the
/// state the test gives it, else in the state the test sets for all; a stop ends every briefing of its kind not yet
/// ended, once the stops the test makes fail have failed. A briefing is taken only once the test lets go of `taking`.
pub struct StandInVoice {
  /// What the next recording is heard to say; none where the engine is away.
  pub words: Mutex<Option<String>>,
  /// Every recording asked to be heard, by the service named and the account.
  pub hearings: Mutex<Vec<(Option<i64>, i64)>>,
  /// Every learning asked, in order.
  pub learnings: Mutex<Vec<Learned>>,
  /// The prints it keeps, each by its key as the seconds it holds and when its person consented.
  pub prints: Mutex<BTreeMap<String, (f64, i64)>>,
  /// Set by a test, a learning of more than one utterance is refused as one the talk let go.
  pub letting_go: AtomicBool,
  pub briefed: Mutex<Vec<NewBriefing>>,
  /// Every line put to the engine's check, in order.
  pub converted: Mutex<Vec<NewConversion>>,
  /// The code and sentence the engine's check refuses with, where the test has it refuse.
  pub refusing: Mutex<Option<(String, String)>>,
  /// Words the check reports left wherever a line it converts holds them.
  pub unread: Mutex<Vec<String>>,
  /// Words the conversion leaves that a voice can say as written.
  pub left_readable: Mutex<Vec<String>>,
  /// Both readings of a word it leaves, where it has two.
  pub readings: Mutex<HashMap<String, Vec<String>>>,
  /// How the sentences of a text it converts close, by the text put to it.
  pub closings: Mutex<HashMap<String, Vec<Closing>>>,
  /// Whether `refusing` refuses only a line that holds a figure.
  pub refusing_figures: AtomicBool,
  /// Set by a test, the check refuses only a line that carries no spoken words.
  pub refusing_unspoken: AtomicBool,
  /// A language no engine of the voice sounds.
  pub unsounded: Mutex<Option<String>>,
  /// Set by a test, a briefing with notification sounds is refused, as by an engine that does not know them.
  pub knowing_no_alerts: AtomicBool,
  /// The code every briefing is refused with, where the test has the engine refuse them.
  pub declining: Mutex<Option<String>>,
  pub state: Mutex<String>,
  /// The sentence a briefing is read with as why it failed.
  pub failure: Mutex<Option<String>>,
  /// How many reads of a briefing find more of its sound than the one before.
  pub grows: AtomicU64,
  grown: AtomicU64,
  /// The state of each briefing the test or a stop gave one of its own, by its id.
  pub states: Mutex<BTreeMap<i64, String>>,
  /// Held by a test, every briefing handed over waits for it to be let go before it is taken.
  pub taking: tokio::sync::RwLock<()>,
  /// How many briefings were handed over, taken or still waiting on `taking`.
  pub handed: AtomicUsize,
  /// How many stops still fail before one is taken.
  pub failing_stops: Mutex<usize>,
  /// Every stop asked, in order, each with whether it was taken.
  pub stops: Mutex<Vec<bool>>,
  /// Set by a test, every word of where a line is heard goes to it, as the briefing, the phase and the place.
  pub hearing: Mutex<Option<tokio::sync::mpsc::UnboundedSender<(i64, HeardPhase, i64)>>>,
  /// How long each piece of a sound was waited for, where the test has the engine know it.
  pub waits: Mutex<Option<PieceWait>>,
  /// Every piece asked about, as the briefing and the byte.
  pub asked_waits: Mutex<Vec<(i64, u64)>>,
  /// Every line named, as the briefing and the message it went out as.
  pub lines: Mutex<Vec<(i64, i64)>>,
  /// Every briefing stopped by its number, in order.
  pub stopped: Mutex<Vec<i64>>,
  /// How many samples of 24 kHz sound each speech is handed over as, piece by piece.
  pub samples: AtomicUsize,
  /// Set by a test, the next sound opened is handed over as the test sends it, its header first.
  pub coming: Mutex<Option<Chunks>>,
  /// The words of every sound put to the engine to be timed, in order.
  pub aligned: Mutex<Vec<String>>,
  /// How the next alignments go.
  pub alignment: Mutex<Aligning>,
  /// Held by a test, every alignment asked waits for it to be let go before it is answered.
  pub aligning: tokio::sync::RwLock<()>,
}

/// The pieces of one sound on their way.
pub type Chunks = tokio::sync::mpsc::UnboundedReceiver<Result<Vec<u8>, String>>;

/// What the stand-in engine does with a sound to time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Aligning {
  /// Each word a second long, one after another.
  #[default]
  Timed,
  /// The sound can give no times.
  Unreadable,
  /// The engine does not answer.
  Away,
}

/// The marks the stand-in engine answers for `text`.
pub fn stand_in_marks(text: &str) -> Vec<WordMark> {
  text
    .split_whitespace()
    .zip(0..)
    .map(|(word, place)| WordMark {
      text: word.to_owned(),
      start_ms: place * 1_000,
      end_ms: (place + 1) * 1_000,
    })
    .collect()
}

/// The sound the stand-in engine answers for a done briefing: the start of an Ogg stream and the briefing's id.
pub fn stand_in_sound(briefing_id: i64) -> Vec<u8> {
  format!("OggS briefing {briefing_id}").into_bytes()
}

/// A WAV as the engine hands one over while it is made: its two lengths the largest there are.
pub fn endless_wav(samples: usize) -> Vec<u8> {
  let mut wav = b"RIFF\xff\xff\xff\xffWAVEfmt ".to_vec();

  for part in [16_u32, 0x0001_0001, 24_000, 48_000, 0x0010_0002] {
    wav.extend_from_slice(&part.to_le_bytes());
  }

  wav.extend_from_slice(b"data\xff\xff\xff\xff");
  wav.resize(wav.len() + samples * 2, 1);
  wav
}

impl StandInVoice {
  pub fn new() -> Self {
    Self {
      words: Mutex::default(),
      hearings: Mutex::default(),
      learnings: Mutex::default(),
      letting_go: AtomicBool::default(),
      prints: Mutex::default(),
      briefed: Mutex::default(),
      converted: Mutex::default(),
      refusing: Mutex::default(),
      unread: Mutex::default(),
      left_readable: Mutex::default(),
      readings: Mutex::default(),
      closings: Mutex::default(),
      refusing_figures: AtomicBool::new(false),
      refusing_unspoken: AtomicBool::default(),
      unsounded: Mutex::default(),
      knowing_no_alerts: AtomicBool::default(),
      failure: Mutex::default(),
      grows: AtomicU64::default(),
      grown: AtomicU64::default(),
      declining: Mutex::default(),
      state: Mutex::new("waiting".to_owned()),
      states: Mutex::default(),
      taking: tokio::sync::RwLock::default(),
      handed: AtomicUsize::default(),
      failing_stops: Mutex::default(),
      stops: Mutex::default(),
      hearing: Mutex::default(),
      lines: Mutex::default(),
      stopped: Mutex::default(),
      samples: AtomicUsize::new(2400),
      coming: Mutex::default(),
      waits: Mutex::default(),
      asked_waits: Mutex::default(),
      aligned: Mutex::default(),
      alignment: Mutex::default(),
      aligning: tokio::sync::RwLock::default(),
    }
  }

  /// The words put to the engine to be timed, in order.
  pub fn aligned(&self) -> Vec<String> {
    self.aligned.lock().unwrap().clone()
  }

  /// How often a briefing was read with more of its sound than before.
  pub fn grown(&self) -> u64 {
    self.grown.load(Ordering::SeqCst)
  }

  // The bytes a read finds of a sound that grows, none where the test has none grow.
  fn more_sound(&self) -> Option<u64> {
    let most = self.grows.load(Ordering::SeqCst);
    let before = self
      .grown
      .try_update(Ordering::SeqCst, Ordering::SeqCst, |grown| (grown < most).then(|| grown + 1));

    (most > 0).then(|| before.map_or(most, |grown| grown + 1))
  }

  /// Every briefing stopped by its number, in order.
  pub fn stopped(&self) -> Vec<i64> {
    self.stopped.lock().unwrap().clone()
  }

  /// Every line named, as the briefing and the message it went out as.
  pub fn lines(&self) -> Vec<(i64, i64)> {
    self.lines.lock().unwrap().clone()
  }

  /// Every line put to the engine's check, in order.
  pub fn converted(&self) -> Vec<NewConversion> {
    self.converted.lock().unwrap().clone()
  }

  /// Every briefing taken, in order.
  pub fn briefed(&self) -> Vec<NewBriefing> {
    self.briefed.lock().unwrap().clone()
  }

  /// Where the briefing `id` stands: its own state where it has one, else the state set for all.
  pub fn state_of(&self, id: i64) -> String {
    let own = self.states.lock().unwrap().get(&id).cloned();

    own.unwrap_or_else(|| self.state.lock().unwrap().clone())
  }

  /// Every stop asked, in order, each with whether it was taken.
  pub fn stops(&self) -> Vec<bool> {
    self.stops.lock().unwrap().clone()
  }
}

impl SpeechEngine for StandInVoice {
  fn hear<'a>(
    &'a self,
    _sound: Vec<u8>,
    service: Option<i64>,
    account: i64,
  ) -> BoxFuture<'a, Answer<Words>> {
    Box::pin(async move {
      self.hearings.lock().unwrap().push((service, account));
      // Another press comes while this one is being heard.
      tokio::task::yield_now().await;

      match self.words.lock().unwrap().clone() {
        Some(text) => Ok(Words { text, seconds: 1.0 }),
        None => Err(PortFailure::Transport {
          url: "http://voice/hearings".to_owned(),
          why: "the stand-in engine is away".to_owned(),
        }),
      }
    })
  }

  fn align<'a>(&'a self, _sound: &'a [u8], text: &'a str) -> BoxFuture<'a, Answer<Option<Vec<WordMark>>>> {
    Box::pin(async move {
      self.aligned.lock().unwrap().push(text.to_owned());

      let _aligning = self.aligning.read().await;

      match *self.alignment.lock().unwrap() {
        Aligning::Timed => Ok(Some(stand_in_marks(text))),
        Aligning::Unreadable => Ok(None),
        Aligning::Away => Err(PortFailure::Transport {
          url: "http://voice/alignments".to_owned(),
          why: "the stand-in engine is away".to_owned(),
        }),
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
    self.learnings.lock().unwrap().push((
      key.to_owned(),
      talk.to_owned(),
      utterances.to_vec(),
      consent.map(str::to_owned),
    ));

    let gone = utterances.len() > 1 && self.letting_go.load(Ordering::SeqCst);

    Box::pin(async move {
      if !gone {
        return Ok(());
      }

      Err(PortFailure::Answered {
        url: "http://voice/voiceprints".to_owned(),
        status: 404,
        answer: Some(WireError {
          code: "not-found".to_owned(),
          error: "the talk keeps no such utterance".to_owned(),
        }),
      })
    })
  }

  fn print<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Answer<Option<Print>>> {
    let print = self.prints.lock().unwrap().get(key).map(|&(seconds, consented_at)| Print {
      seconds,
      consented_at,
    });

    Box::pin(async move { Ok(print) })
  }

  fn delete_print<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Answer<()>> {
    self.prints.lock().unwrap().remove(key);

    Box::pin(async { Ok(()) })
  }

  fn convert<'a>(&'a self, conversion: &'a NewConversion) -> BoxFuture<'a, Answer<Conversion>> {
    Box::pin(async move {
      self.converted.lock().unwrap().push(conversion.clone());

      let spared = conversion.spoken.is_some() && self.refusing_unspoken.load(Ordering::SeqCst);

      let spared = spared
        || (self.refusing_figures.load(Ordering::SeqCst)
          && !conversion.text.contains(|one: char| one.is_ascii_digit()));

      let unsounded = (self.unsounded.lock().unwrap().clone())
        .filter(|unsounded| conversion.language.as_deref() == Some(unsounded))
        .map(|_| ("unspoken-language".to_owned(), "the voice cannot sound it".to_owned()));

      match unsounded.or_else(|| self.refusing.lock().unwrap().clone().filter(|_| !spared)) {
        Some((code, error)) => Err(PortFailure::Answered {
          url: "http://voice/spoken-conversions".to_owned(),
          status: 422,
          answer: Some(WireError { code, error }),
        }),
        None => Ok(Conversion {
          spoken: conversion.spoken.clone().unwrap_or_else(|| conversion.text.clone()),
          language: conversion.language.clone().unwrap_or_else(|| "en".to_owned()),
          left: (self.unread.lock().unwrap().iter().map(|word| (word, true)))
            .chain(self.left_readable.lock().unwrap().iter().map(|word| (word, false)))
            // As the engine does, a word is listed without the marks of strong emphasis around or inside it.
            .filter(|(word, _)| {
              conversion.spoken.is_none() && conversion.text.replace("**", "").contains(word.as_str())
            })
            .map(|(word, unread)| LeftWord {
              written: word.clone(),
              unread,
              readings: self.readings.lock().unwrap().get(word).cloned().unwrap_or_default(),
            })
            .collect(),
          found: None,
          closings: self.closings.lock().unwrap().get(&conversion.text).cloned().unwrap_or_default(),
        }),
      }
    })
  }

  fn brief<'a>(&'a self, briefing: &'a NewBriefing) -> BoxFuture<'a, Answer<Briefing>> {
    Box::pin(async move {
      self.handed.fetch_add(1, Ordering::SeqCst);

      let _taking = self.taking.read().await;

      if self.knowing_no_alerts.load(Ordering::SeqCst) && !briefing.alerts.is_empty() {
        return Err(PortFailure::Answered {
          url: "http://voice/briefings".to_owned(),
          status: 400,
          answer: Some(WireError {
            code: "bad-request".to_owned(),
            error: "unknown field `alerts`".to_owned(),
          }),
        });
      }

      if let Some(code) = self.declining.lock().unwrap().clone() {
        return Err(PortFailure::Answered {
          url: "http://voice/briefings".to_owned(),
          status: 400,
          answer: Some(WireError {
            code,
            error: "the stand-in engine declines the briefing".to_owned(),
          }),
        });
      }

      let mut briefed = self.briefed.lock().unwrap();

      // A key it has taken before answers with that briefing, as the engine does.
      let taken = briefing
        .key
        .as_ref()
        .and_then(|key| briefed.iter().position(|one| one.key.as_ref() == Some(key)));
      let at = taken.unwrap_or_else(|| {
        briefed.push(briefing.clone());
        briefed.len() - 1
      });
      let id = at as i64 + 1;

      Ok(Briefing {
        id,
        chat_id: briefed[at].chat_id,
        kind: briefed[at].kind.clone(),
        state: "waiting".to_owned(),
        synthesis_id: Some(id),
        text: Some(briefed[at].text.clone()),
        spoken: briefed[at].spoken.clone(),
        language: briefed[at].language.clone(),
        failure: None,
        sound_bytes: None,
        message_id: None,
      })
    })
  }

  fn of_line<'a>(
    &'a self,
    chat_id: i64,
    message_id: i64,
    kind: &'a str,
  ) -> BoxFuture<'a, Answer<Vec<Briefing>>> {
    Box::pin(async move {
      let briefed = self.briefed().into_iter();

      Ok(
        briefed
          .enumerate()
          .rev()
          .filter(|(at, one)| {
            // A speech is told its line after it is taken.
            let named = self.lines().contains(&(*at as i64 + 1, message_id));

            one.chat_id == chat_id && (one.message_id == Some(message_id) || named) && one.kind == kind
          })
          .map(|(at, one)| Briefing {
            id: at as i64 + 1,
            chat_id: one.chat_id,
            kind: one.kind,
            state: self.state_of(at as i64 + 1),
            synthesis_id: Some(at as i64 + 1),
            text: Some(one.text),
            spoken: one.spoken,
            language: one.language,
            failure: None,
            sound_bytes: None,
            message_id: None,
          })
          .collect(),
      )
    })
  }

  fn stop_kind<'a>(&'a self, kind: &'a str) -> BoxFuture<'a, Answer<Vec<Briefing>>> {
    Box::pin(async move {
      let mut failing = self.failing_stops.lock().unwrap();

      if *failing > 0 {
        *failing -= 1;
        self.stops.lock().unwrap().push(false);

        return Err(PortFailure::Transport {
          url: "http://voice/briefings/stop".to_owned(),
          why: "the stand-in engine fails this stop".to_owned(),
        });
      }

      drop(failing);
      self.stops.lock().unwrap().push(true);

      let stopped: Vec<Briefing> = self
        .briefed()
        .into_iter()
        .enumerate()
        .map(|(at, one)| Briefing {
          id: at as i64 + 1,
          chat_id: one.chat_id,
          kind: one.kind,
          state: self.state_of(at as i64 + 1),
          synthesis_id: Some(at as i64 + 1),
          text: Some(one.text),
          spoken: None,
          language: None,
          failure: None,
          sound_bytes: None,
          message_id: None,
        })
        .filter(|one| one.kind == kind && ["waiting", "speaking"].contains(&one.state.as_str()))
        .map(|one| Briefing {
          state: "stopped".to_owned(),
          ..one
        })
        .collect();
      let mut states = self.states.lock().unwrap();

      for one in &stopped {
        states.insert(one.id, one.state.clone());
      }

      Ok(stopped)
    })
  }

  fn stop_in<'a>(&'a self, chat_id: i64, kind: &'a str) -> BoxFuture<'a, Answer<Vec<Briefing>>> {
    Box::pin(async move {
      self.stops.lock().unwrap().push(true);

      let stopped: Vec<Briefing> = self
        .briefed()
        .into_iter()
        .enumerate()
        .filter(|(at, one)| {
          one.chat_id == chat_id
            && one.kind == kind
            && ["waiting", "speaking"].contains(&self.state_of(*at as i64 + 1).as_str())
        })
        .map(|(at, one)| Briefing {
          id: at as i64 + 1,
          chat_id: one.chat_id,
          kind: one.kind,
          state: "stopped".to_owned(),
          synthesis_id: Some(at as i64 + 1),
          text: Some(one.text),
          spoken: None,
          language: None,
          failure: None,
          sound_bytes: None,
          message_id: None,
        })
        .collect();
      let mut states = self.states.lock().unwrap();

      for one in &stopped {
        states.insert(one.id, one.state.clone());
      }

      Ok(stopped)
    })
  }

  fn stop(&self, briefing_id: i64) -> BoxFuture<'_, Answer<Briefing>> {
    self.states.lock().unwrap().insert(briefing_id, "stopped".to_owned());
    self.stopped.lock().unwrap().push(briefing_id);
    self.briefing(briefing_id)
  }

  fn briefing(&self, briefing_id: i64) -> BoxFuture<'_, Answer<Briefing>> {
    Box::pin(async move {
      let kind = self
        .briefed()
        .get(briefing_id as usize - 1)
        .map(|one| one.kind.clone())
        .unwrap_or_default();

      Ok(Briefing {
        id: briefing_id,
        chat_id: self.briefed().get(briefing_id as usize - 1).map(|one| one.chat_id).unwrap_or_default(),
        kind,
        state: self.state_of(briefing_id),
        synthesis_id: Some(briefing_id),
        text: self.briefed().get(briefing_id as usize - 1).map(|one| one.text.clone()),
        spoken: None,
        language: self.briefed().get(briefing_id as usize - 1).and_then(|one| one.language.clone()),
        failure: self.failure.lock().unwrap().clone(),
        sound_bytes: self.more_sound(),
        message_id: self.briefed().get(briefing_id as usize - 1).and_then(|one| one.message_id),
      })
    })
  }

  fn sound(&self, briefing_id: i64) -> BoxFuture<'_, Answer<Vec<u8>>> {
    Box::pin(async move { Ok(stand_in_sound(briefing_id)) })
  }

  fn sound_coming(&self, _briefing_id: i64) -> BoxFuture<'_, Answer<Coming>> {
    Box::pin(async move {
      let chunks = self.coming.lock().unwrap().take().unwrap_or_else(|| {
        let (pieces, chunks) = tokio::sync::mpsc::unbounded_channel();

        let _ = pieces.send(Ok(endless_wav(self.samples.load(Ordering::Relaxed))));

        chunks
      });

      Ok(Coming {
        kind: "audio/wav".to_owned(),
        chunks,
      })
    })
  }

  fn piece_wait(&self, briefing_id: i64, from: u64) -> BoxFuture<'_, Answer<PieceWait>> {
    Box::pin(async move {
      self.asked_waits.lock().unwrap().push((briefing_id, from));

      self.waits.lock().unwrap().ok_or_else(|| PortFailure::Answered {
        url: "pieces".to_owned(),
        status: 404,
        answer: None,
      })
    })
  }

  fn name_line(&self, briefing_id: i64, message_id: i64) -> BoxFuture<'_, Answer<Briefing>> {
    Box::pin(async move {
      self.lines.lock().unwrap().push((briefing_id, message_id));

      self.briefing(briefing_id).await
    })
  }

  fn heard(
    &self,
    briefing_id: i64,
    phase: HeardPhase,
    place_ms: i64,
    _ago_ms: u64,
  ) -> BoxFuture<'_, Answer<()>> {
    if let Some(told) = self.hearing.lock().unwrap().as_ref() {
      let _ = told.send((briefing_id, phase, place_ms));
    }

    Box::pin(async { Ok(()) })
  }
}
