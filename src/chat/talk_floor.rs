//! Who has the floor in a talk (docs/messages.md, 「The live talk」): whether words are still being heard, which lines
//! said aloud have not begun to sound, and which of those are held until the agent has weighed newer words.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::scripts::{SCRIPTS, holds_any};
use tokio::sync::watch;
use tokio::time::Instant;

use super::reply::OutgoingReply;

// The lines whose calls are remembered.
const CALLS: usize = 32;

fn wait() -> Duration {
  Duration::from_millis(CHAT_ROUND.live_lane.hearing_wait_ms)
}

// A line said aloud and not heard sounding.
struct Line {
  briefing: i64,
  // None while it is voiced or waits as a draft.
  message: Option<i64>,
  words: String,
  hold: Option<Hold>,
  draft: Option<Box<Draft>>,
}

#[derive(Clone, Copy)]
struct Hold {
  // The latest part it is held for.
  by: i64,
  // The part that first held it, and when.
  first: i64,
  first_at: i64,
  // Whether a call's answer named it to the agent.
  shown: bool,
}

// The latest part that holds lines.
struct Latest {
  message: i64,
  words: String,
  more: bool,
  rested: bool,
  read: bool,
  came_at: i64,
}

/// A voiced line kept out of the room until the agent decides on it.
#[derive(Clone, Debug)]
pub struct Draft {
  pub reply: OutgoingReply,
  /// The latest part it is held for.
  pub by: i64,
}

#[derive(Default)]
struct Said {
  // Whether the talk's listener tells when a line sounds: only then is a line known not to have.
  told: bool,
  // Whether the talk is over, after which no line is held.
  ended: bool,
  // The latest lines said aloud, each with when its call was received.
  calls: VecDeque<(i64, i64)>,
  unsounded: Vec<Line>,
  // How many parts that hold lines have come, and the latest of them.
  parts: u64,
  latest: Option<Latest>,
  // The words a call's answer printed, each with when.
  printed: VecDeque<(i64, i64)>,
  // The latest part of any kind, and those of bare agreement.
  last_part: Option<i64>,
  bare: VecDeque<i64>,
  // Whether a line sounded since the last part came, and whether one had as that part came.
  sounded_since: bool,
  answered: bool,
  asked: Option<Asked>,
  // Whether a line was held since the last one sounded.
  held_since: bool,
  // The messages given up, which are carried nowhere.
  given_up: VecDeque<i64>,
  // The lines let go after a hold, each with the part it was held for and when.
  kept: VecDeque<(i64, Kept)>,
  // When the latest words of either side are taken to have ended.
  still: Option<Instant>,
  // News handed to the session answering and not yet asked for; news asked for and not known to be all told;
  // whether he has spoken since that ask; and whether the next piece of a telling is due.
  fresh: bool,
  left: bool,
  spoke: bool,
  piece: bool,
  // How many times words have gone out aloud.
  voiced: u64,
  watched: bool,
  // The code of the language last surely heard.
  language: Option<String>,
}

/// What a quiet talk's session is to be asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due {
  News,
  Piece,
}

/// How a held line came to be let go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
  /// The latest part it was held for.
  pub by: i64,
  pub at: i64,
  /// The round that let it go, where one did.
  pub round: Option<String>,
}

fn remember<T>(into: &mut VecDeque<T>, one: T) {
  into.push_back(one);

  if into.len() > CALLS {
    into.pop_front();
  }
}

/// How long words said aloud are taken to sound: a full-width character the longer, every other the shorter.
pub fn sounding(words: &str) -> Duration {
  let pace = &CHAT_ROUND.live_lane;
  let ms = words.chars().map(|one| {
    if holds_any(&SCRIPTS.wide_letters, one) {
      pace.spoken_wide_char_ms
    } else {
      pace.spoken_char_ms
    }
  });

  Duration::from_millis(ms.sum())
}

impl Said {
  fn ends(&mut self, after: Duration) {
    let now = Instant::now();

    self.still = Some(self.still.map_or(now, |still| still.max(now)) + after);
  }

  fn voices(&mut self, words: &str) {
    self.voiced += 1;
    self.ends(sounding(words));
  }

  fn newer_than(&self, parts: u64, called: Option<i64>) -> Option<&Latest> {
    self
      .latest
      .as_ref()
      .filter(|latest| self.parts > parts || called.is_some_and(|called| latest.came_at > called))
  }

  fn held(&self) -> impl Iterator<Item = Held> {
    self.unsounded.iter().filter_map(Line::as_held)
  }

  fn release(&mut self, at: i64, round: Option<String>) -> Released {
    let mut released = Released {
      round: round.clone(),
      ..Released::default()
    };

    for mut line in std::mem::take(&mut self.unsounded) {
      let Some(as_held) = line.as_held() else {
        self.unsounded.push(line);
        continue;
      };
      let by = line.hold.take().map(|hold| hold.by);

      if let Some(mut draft) = line.draft.take() {
        draft.by = by.unwrap_or(draft.by);
        released.drafts.push(*draft);
        continue;
      }

      if let Some((message, by)) = line.message.zip(by) {
        remember(
          &mut self.kept,
          (
            message,
            Kept {
              by,
              at,
              round: round.clone(),
            },
          ),
        );
      }

      self.voices(&line.words);
      released.lines.push(as_held);
      self.unsounded.push(line);
    }

    released
  }
}

impl Line {
  fn as_held(&self) -> Option<Held> {
    self.hold.map(|hold| Held {
      message: self.message,
      briefing: self.briefing,
      words: self.words.clone(),
      first: hold.first,
      first_at: hold.first_at,
      shown: hold.shown,
    })
  }
}

/// A line held unsounded: its message where it is in the room, the briefing that voices it and its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
  pub message: Option<i64>,
  pub briefing: i64,
  pub words: String,
  /// The part that first held it, and when.
  pub first: i64,
  pub first_at: i64,
  /// Whether a call's answer named it to the agent.
  pub shown: bool,
}

/// The lines let go: those that may now sound, and the drafts to be sent.
#[derive(Debug, Default)]
pub struct Released {
  pub lines: Vec<Held>,
  pub drafts: Vec<Draft>,
  /// The round that let them go, where one did.
  pub round: Option<String>,
}

/// A held line given up.
#[derive(Debug)]
pub struct Given {
  pub briefing: i64,
  pub message: Option<i64>,
  pub draft: Option<Draft>,
}

/// What becomes of a line whose voice is made before it is sent.
#[derive(Debug, PartialEq, Eq)]
pub enum Parked {
  /// Nothing holds it.
  Send,
  /// Held, so it waits as a draft.
  Draft,
  /// Given up while it was voiced.
  GivenUp,
  /// The talk ended meanwhile, so it goes out written.
  Ended,
}

/// A part of the talk as it bears on the lines said aloud.
#[derive(Clone, Copy, Debug)]
pub struct Came<'a> {
  pub message: i64,
  pub words: &'a str,
  /// Whether its speaker did not sound finished.
  pub more: bool,
  /// Whether it holds lines; bare agreement does not.
  pub holds: bool,
  /// The line it was said over, which was therefore heard.
  pub cut: Option<i64>,
  /// When it came, in epoch milliseconds.
  pub at: i64,
}

/// A line said aloud, as its send hands it over.
#[derive(Clone, Copy, Debug)]
pub struct Spoke<'a> {
  pub briefing: i64,
  /// None for a line voiced before it is sent.
  pub message: Option<i64>,
  pub words: &'a str,
  /// When the call that said it was received, in epoch milliseconds.
  pub called: Option<i64>,
  /// How many parts the talk had been told as the line was taken to be said.
  pub parts: u64,
  /// The words the call met unread, oldest first, which hold the line.
  pub unread: &'a [i64],
}

/// What a part said to its end finds of the agent's lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
  Held(Vec<Held>),
  /// Lines it has heard or is about to hear.
  Answered,
  Clear,
}

// The latest words handed on to be answered: whether their speaker is done with them, whether a round has answered
// them, and whether they are still on their way to the lane that answers.
struct Asked {
  message: i64,
  finished: bool,
  done: bool,
  handing: bool,
}

// Words being heard: since when, epoch ms, until when they are waited for and until when they count as spoken.
#[derive(Clone, Copy)]
struct Hearing {
  since: i64,
  until: Instant,
  spoken_until: Instant,
}

/// A talk's floor, shared by its clones so a talk opened again goes on with it.
#[derive(Clone)]
pub struct Floor {
  hearing: Arc<watch::Sender<Option<Hearing>>>,
  // Watched, so a line's carrying on can wait for it.
  said: Arc<watch::Sender<Said>>,
}

impl Floor {
  pub fn new(tells_sounded: bool) -> Self {
    Self {
      hearing: Arc::new(watch::Sender::new(None)),
      said: Arc::new(watch::Sender::new(Said {
        told: tells_sounded,
        ..Said::default()
      })),
    }
  }

  fn change<T>(&self, with: impl FnOnce(&mut Said) -> T) -> T {
    let mut with = Some(with);
    let mut answer = None;

    self.said.send_modify(|said| answer = with.take().map(|with| with(said)));
    answer.expect("send_modify runs what it is handed")
  }

  /// Words being heard or turned into text, begun at `since` and waited for no longer than the policy gives them.
  pub fn hearing(&self, since: i64) {
    let now = Instant::now();
    let spoken_until = now + Duration::from_millis(CHAT_ROUND.group_lane.speaking_most_ms);

    self.hearing.send_replace(Some(Hearing {
      since,
      until: now + wait(),
      spoken_until,
    }));
  }

  /// Since when words not yet handed on are being spoken, epoch ms: for as long as they go on, up to the most the
  /// policy gives a talk of several, past the wait a send of the agent's gives them.
  pub fn speaks_since(&self) -> Option<i64> {
    let hearing = *self.hearing.borrow();

    hearing
      .filter(|hearing| hearing.spoken_until > Instant::now())
      .map(|hearing| hearing.since)
  }

  /// Whether words are being heard that have not yet been handed on.
  pub fn hears(&self) -> bool {
    self.hearing.borrow().is_some_and(|hearing| hearing.until > Instant::now())
  }

  /// Nothing comes of what was heard.
  pub fn unheard(&self) {
    self.hearing.send_replace(None);
  }

  /// What was heard up to `ended`, epoch ms, has been handed on; words begun after it are still heard.
  pub fn heard(&self, ended: i64) {
    self
      .hearing
      .send_if_modified(|hearing| hearing.take_if(|hearing| hearing.since <= ended).is_some());
  }

  /// Returns once no words are being heard, and after the policy's wait at the latest.
  pub async fn heard_out(&self) {
    let deadline = Instant::now() + wait();
    let mut hearing = self.hearing.subscribe();

    loop {
      let Some(now) = *hearing.borrow_and_update() else {
        return;
      };
      let until = now.until.min(deadline);

      if !matches!(tokio::time::timeout_at(until, hearing.changed()).await, Ok(Ok(()))) {
        return;
      }
    }
  }

  /// A part surely heard in the language `code`.
  pub fn heard_in(&self, code: &str) {
    self.change(|said| said.language = Some(code.to_owned()));
  }

  /// The language last surely heard in the talk, where one was.
  pub fn language(&self) -> Option<String> {
    self.said.borrow().language.clone()
  }

  /// Whether the listener tells when a line sounds, so that one can be held.
  pub fn told(&self) -> bool {
    let said = self.said.borrow();

    said.told && !said.ended
  }

  /// A line said aloud, answered where it is held: a part that holds lines came since it was taken to be said, or
  /// its call met words unread.
  pub fn said(&self, line: Spoke<'_>) -> Option<Held> {
    self.change(|said| {
      if let Some((message, called)) = line.message.zip(line.called) {
        remember(&mut said.calls, (message, called));
      }

      if !said.told || said.ended {
        return None;
      }

      let newer = said.newer_than(line.parts, line.called).map(|latest| (latest.message, latest.came_at));
      let by = line.unread.last().map(|&word| (word, line.called.unwrap_or_default())).or(newer);
      let kept = Line {
        briefing: line.briefing,
        message: line.message,
        words: line.words.to_owned(),
        hold: by.map(|(by, at)| Hold {
          by,
          first: by,
          first_at: at,
          shown: false,
        }),
        draft: None,
      };
      let held = kept.as_held();

      said.held_since |= held.is_some();
      said.unsounded.push(kept);
      held
    })
  }

  /// The line voiced under `briefing` kept as a draft where it is held, else taken off to be sent.
  pub fn park(&self, briefing: i64, draft: &OutgoingReply) -> Parked {
    self.change(|said| {
      if said.ended {
        return Parked::Ended;
      }

      let Some(at) = said.unsounded.iter().position(|line| line.briefing == briefing) else {
        // A listener that tells no sounding had no line registered.
        return if said.told { Parked::GivenUp } else { Parked::Send };
      };

      match said.unsounded[at].hold {
        Some(hold) => {
          said.unsounded[at].draft = Some(Box::new(Draft {
            reply: draft.clone(),
            by: hold.by,
          }));
          Parked::Draft
        }
        None => {
          said.unsounded.remove(at);
          Parked::Send
        }
      }
    })
  }

  /// A line whose voice was not made, which will never sound; answered whether it had been given up already, which
  /// is meant of a line voiced before it is sent.
  pub fn unsaid(&self, briefing: i64) -> bool {
    self.change(|said| {
      let before = said.unsounded.len();

      said.unsounded.retain(|line| line.briefing != briefing);
      said.told && !said.ended && said.unsounded.len() == before
    })
  }

  /// When the call that said the line was received, remembered of a line sent after its call ended.
  pub fn sent(&self, message: i64, called: Option<i64>, kept: Kept) {
    self.change(|said| {
      if let Some(called) = called {
        remember(&mut said.calls, (message, called));
      }

      remember(&mut said.kept, (message, kept));
    });
  }

  /// When the call that said the line was received.
  pub fn called(&self, message: i64) -> Option<i64> {
    self.said.borrow().calls.iter().find(|(line, _)| *line == message).map(|(_, at)| *at)
  }

  /// How the line was let go, where it was held.
  pub fn kept(&self, message: i64) -> Option<Kept> {
    self
      .said
      .borrow()
      .kept
      .iter()
      .rev()
      .find(|(line, _)| *line == message)
      .map(|(_, kept)| kept.clone())
  }

  /// The line `message` was spoken over by a part that woke nobody: it is waited for no more.
  pub fn cut_off(&self, message: i64) {
    self.change(|said| said.unsounded.retain(|line| line.message != Some(message)));
  }

  /// A line the listener heard begin; whether any line was held since the one before it sounded.
  pub fn sounded(&self, message: i64) -> bool {
    self.change(|said| {
      said.told = true;
      said.sounded_since = true;
      said.unsounded.retain(|line| line.message != Some(message));
      std::mem::take(&mut said.held_since)
    })
  }

  /// The words `message` about to be handed on, `finished` where their speaker is done; on their way until `handed`.
  pub fn asked(&self, message: i64, finished: bool) {
    self.change(|said| {
      said.asked = Some(Asked {
        message,
        finished,
        done: false,
        handing: true,
      });
    });
  }

  /// Nobody spoke after `message`: its speaker is done, and where it `woke` the talk it is to be answered again,
  /// on its way until `handed`.
  pub fn after_quiet(&self, message: i64, woke: bool) {
    self.change(|said| {
      if let Some(asked) = said.asked.as_mut().filter(|asked| asked.message == message) {
        asked.finished = true;
        asked.done &= !woke;
        asked.handing |= woke;
      }
    });
  }

  /// What was on its way has reached the lane that answers.
  pub fn handed(&self) {
    self.change(|said| {
      if let Some(asked) = said.asked.as_mut() {
        asked.handing = false;
      }
    });
  }

  /// A round left nothing of the latest words to answer; words still on their way were not the round's.
  pub fn answered(&self) {
    self.change(|said| {
      if let Some(asked) = said.asked.as_mut() {
        asked.done |= !asked.handing;
      }
    });
  }

  /// Whether finished words wait for their answer.
  pub fn thinks(&self) -> bool {
    self.said.borrow().asked.as_ref().is_some_and(|asked| asked.finished && !asked.done)
  }

  /// Once the line has sounded, is given up or the talk is over: whether it may still be carried on.
  pub fn settled(&self, message: i64) -> impl Future<Output = bool> + Send + use<> {
    let mut said = self.said.subscribe();

    async move {
      let settled = said
        .wait_for(|said| said.unsounded.iter().all(|line| line.message != Some(message)))
        .await;

      settled.map_or(true, |said| !said.given_up.contains(&message))
    }
  }

  /// Words going out aloud, taken to sound after what already sounds.
  pub fn speaks(&self, words: &str) {
    self.change(|said| said.voices(words));
  }

  /// How many times words have gone out aloud so far.
  pub fn voiced(&self) -> u64 {
    self.said.borrow().voiced
  }

  /// The session answering may hold news from now.
  pub fn hold_news(&self) {
    self.change(|said| {
      said.still.get_or_insert_with(Instant::now);
      said.fresh = true;
    });
  }

  /// The session was asked for the news it holds, which stays untold until a round says otherwise.
  pub fn news_asked(&self) {
    self.change(|said| {
      said.fresh = false;
      said.left = true;
      said.spoke = false;
    });
  }

  /// The session has news left, to be asked for where he has spoken since the last ask.
  pub fn news_left(&self) {
    self.change(|said| said.left = true);
  }

  /// Nothing asked for is left untold.
  pub fn news_told(&self) {
    self.change(|said| said.left = false);
  }

  /// The news was handed on as the talk ended.
  pub fn news_handed_on(&self) {
    self.change(|said| {
      said.fresh = false;
      said.left = false;
    });
  }

  /// Whether the session may hold news he has not heard.
  pub fn news_unheard(&self) -> bool {
    let said = self.said.borrow();

    said.fresh || said.left
  }

  /// The next piece of a telling is due from now, until it is asked or he speaks.
  pub fn piece_due(&self) {
    self.change(|said| said.piece = true);
  }

  /// The session was asked for its next piece.
  pub fn piece_asked(&self) {
    self.change(|said| said.piece = false);
  }

  /// Whether words are on their way to the lane that answers.
  pub fn handing(&self) -> bool {
    self.said.borrow().asked.as_ref().is_some_and(|asked| asked.handing)
  }

  /// Whether the caller is to watch for the talk's pauses, as nothing does yet.
  pub fn watch(&self) -> bool {
    self.change(|said| !std::mem::replace(&mut said.watched, true))
  }

  /// What is to be asked, the talk quiet for the span it takes.
  pub fn due(&self, pause: Duration, piece: Duration) -> Option<Due> {
    let (due, after) = {
      let said = self.said.borrow();

      if said.piece {
        (Due::Piece, piece)
      } else if said.fresh || (said.left && said.spoke) {
        (Due::News, pause)
      } else {
        return None;
      }
    };

    self.quiet_for(after).then_some(due)
  }

  /// Whether no words are being heard, no line is held undecided and the latest words ended at least `pause` ago.
  pub fn quiet_for(&self, pause: Duration) -> bool {
    let heard = self.hearing.borrow().is_some_and(|hearing| hearing.until > Instant::now());
    let said = self.said.borrow();

    !heard && said.held().next().is_none() && said.still.is_none_or(|still| still.elapsed() >= pause)
  }

  /// Whether this is the floor `other` is.
  pub fn same(&self, other: &Floor) -> bool {
    Arc::ptr_eq(&self.said, &other.said)
  }

  /// How many parts that hold lines the talk has been told so far.
  pub fn parts(&self) -> u64 {
    self.said.borrow().parts
  }

  /// A part of the talk, answered with the lines it newly holds.
  pub fn came(&self, part: Came<'_>) -> Vec<Held> {
    self.change(|said| {
      said.ends(Duration::ZERO);
      said.last_part = Some(part.message);
      said.answered = std::mem::take(&mut said.sounded_since) || part.cut.is_some();
      said.unsounded.retain(|line| part.cut.is_none() || line.message != part.cut);
      said.spoke = true;

      if !part.holds {
        remember(&mut said.bare, part.message);

        // Its speaker finished, though with no words to weigh.
        if let Some(latest) = said.latest.as_mut() {
          latest.more &= part.more;
        }

        return Vec::new();
      }

      said.parts += 1;
      said.piece = false;
      said.latest = Some(Latest {
        message: part.message,
        words: part.words.to_owned(),
        more: part.more,
        rested: false,
        read: false,
        came_at: part.at,
      });

      let mut newly = Vec::new();

      for line in &mut said.unsounded {
        match line.hold.as_mut() {
          Some(hold) => hold.by = part.message,
          None => {
            line.hold = Some(Hold {
              by: part.message,
              first: part.message,
              first_at: part.at,
              shown: false,
            });
            newly.extend(line.as_held());
          }
        }
      }

      said.held_since |= !newly.is_empty();
      newly
    })
  }

  /// Whether the message is a part of bare agreement.
  pub fn bare(&self, message: i64) -> bool {
    self.said.borrow().bare.contains(&message)
  }

  /// The latest part that holds lines, where one came since `parts` were counted or after `called`.
  pub fn newer_than(&self, parts: u64, called: Option<i64>) -> Option<(i64, String)> {
    let said = self.said.borrow();

    said.newer_than(parts, called).map(|latest| (latest.message, latest.words.clone()))
  }

  /// The latest part that holds lines, and its words.
  pub fn latest(&self) -> Option<(i64, String)> {
    self.said.borrow().latest.as_ref().map(|latest| (latest.message, latest.words.clone()))
  }

  /// Words a call's answer printed to the agent at `at`.
  pub fn printed(&self, words: &[i64], at: i64) {
    self.change(|said| words.iter().for_each(|&word| remember(&mut said.printed, (word, at))));
  }

  /// Whether the word was printed to the agent, by the moment `by` where one is named.
  pub fn was_printed(&self, word: i64, by: Option<i64>) -> bool {
    let said = self.said.borrow();

    said
      .printed
      .iter()
      .any(|&(printed, at)| printed == word && by.is_none_or(|by| at <= by))
  }

  /// The lines held now.
  pub fn held(&self) -> Vec<Held> {
    self.said.borrow().held().collect()
  }

  /// The held lines named to the agent by a call's answer.
  pub fn show(&self, lines: &[Held]) {
    self.change(|said| {
      for line in &mut said.unsounded {
        if let Some(hold) = line.hold.as_mut()
          && lines.iter().any(|shown| shown.briefing == line.briefing)
        {
          hold.shown = true;
        }
      }
    });
  }

  pub fn standing(&self) -> Standing {
    let said = self.said.borrow();
    let held: Vec<Held> = said.held().collect();

    if !held.is_empty() {
      Standing::Held(held)
    } else if said.told && (said.answered || !said.unsounded.is_empty()) {
      Standing::Answered
    } else {
      Standing::Clear
    }
  }

  /// The messages a round that ended had read.
  pub fn read(&self, messages: &[i64]) {
    self.change(|said| {
      if let Some(latest) = said.latest.as_mut() {
        latest.read |= messages.contains(&latest.message);
      }
    });
  }

  /// Nobody has spoken since the part `message`; whether it is the talk's last.
  pub fn rested(&self, message: i64) -> bool {
    self.change(|said| {
      let last = said.last_part == Some(message);

      if last && let Some(latest) = said.latest.as_mut() {
        latest.rested = true;
      }

      last
    })
  }

  /// The held lines let go where the latest words have been read and are all that will be said.
  pub fn release(&self, at: i64, round: Option<String>) -> Released {
    self.change(|said| {
      let decided =
        said.latest.as_ref().is_none_or(|latest| latest.read && (!latest.more || latest.rested));

      match decided {
        true => said.release(at, round),
        false => Released::default(),
      }
    })
  }

  /// Every held line let go, where no decision on them will come.
  pub fn release_all(&self, at: i64, round: Option<String>) -> Released {
    self.change(|said| said.release(at, round))
  }

  /// Those of `lines` still held, given up.
  pub fn give_up(&self, lines: &[Held]) -> Vec<Given> {
    self.change(|said| {
      let mut given = Vec::new();

      for mut line in std::mem::take(&mut said.unsounded) {
        if line.hold.is_none() || lines.iter().all(|one| one.briefing != line.briefing) {
          said.unsounded.push(line);
          continue;
        }

        if let Some(message) = line.message {
          remember(&mut said.given_up, message);
        }

        given.push(Given {
          briefing: line.briefing,
          message: line.message,
          draft: line.draft.take().map(|draft| *draft),
        });
      }

      given
    })
  }

  /// The talk over: no line waits to sound any more, and the drafts are answered to be sent written.
  pub fn end(&self) -> Vec<Draft> {
    self.change(|said| {
      said.ended = true;
      said.unsounded.drain(..).filter_map(|line| line.draft.map(|draft| *draft)).collect()
    })
  }
}
