//! A stand-in for the agency's sessions (docs/boundary-api.md, 「The agency」): a session started for every asking,
//! its state, the turn.created and turn.ended events of every turn it carries on its event stream, with whatever
//! else a test publishes there, and an empty run log. A turn it is told to hold stands working after it started
//! until the test lets it go, so words can come into the room while it works, and one it is told to name late
//! stands unnamed until the test names it; a turn ends answered, or as the test set it to end.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use futures_util::future::BoxFuture;
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_ports::agency::{Delivery, Event, Events, RunLine, Scope, Session, SessionState, Turn};
use receiver_ports::http::{Answer, WireError};
use serde_json::json;
use tokio::sync::{Notify, broadcast};

/// What a turn does beside answering.
type Act = Box<dyn Fn(&Turn) + Send + Sync>;

/// The session every turn goes on: every start and turn it was asked, the answer each turn ends with, and the
/// turns it holds working.
pub struct StandInSession {
  pub id: String,
  pub answer: String,
  pub starts: Mutex<Vec<Scope>>,
  /// The agent each start named, in order.
  pub started_for: Mutex<Vec<String>>,
  pub turns: Mutex<Vec<Turn>>,
  events: broadcast::Sender<Event>,
  // How many turns, from the first, stand working until let go; and the letting go.
  holding: Mutex<usize>,
  let_go: Notify,
  working: Mutex<bool>,
  // Whether the next turn it carries is named, its turn.created told, only once the test names it; and the naming.
  naming_late: Mutex<bool>,
  name: Notify,
  // What every turn's turn-ended says beside its session, where a test sets it: its answer otherwise.
  ending: Mutex<Option<serde_json::Value>>,
  // The answers the turns give in their order, ahead of `answer`, where a test scripts them.
  script: Mutex<VecDeque<String>>,
  // The turns, counted from 1, that stand working until let go, where a test names some.
  holding_turn: Mutex<Vec<usize>>,
  // How long each turn works before it ends.
  working_for: Mutex<Duration>,
  // Why the session's prefix changed, as its state names it, where a test sets it.
  prefix_change: Mutex<Option<String>>,
  // Whether its state says the agency opened it without the handoff it was owed.
  handoff_lost: Mutex<bool>,
  // The generation its state names: none until a test sets one.
  generation: Mutex<serde_json::Value>,
  // The provider its state names.
  provider: Mutex<String>,
  // The tokens its state says it carries, of a window of 200,000, and whether its program carries its own fold.
  carried: Mutex<i64>,
  folds_itself: Mutex<bool>,
  // What a turn does beside answering, where a test sets it: a handoff written, as a session with a file tool
  // writes it.
  acting: Mutex<Option<Act>>,
  // The lines its runs' log holds, where a test writes some.
  pub logged: Mutex<Vec<RunLine>>,
  // Whether the situation update's turn is answered and kept out of the test's list of prompts.
  hide_situation: Mutex<bool>,
  // The words a turn's prompt holds for the session to refuse it, as an agency that cannot carry it answers.
  refusing: Mutex<Option<String>>,
  // The words a turn's prompt holds that end it as a run whose program died.
  failing: Mutex<Option<String>>,
  // Whether a turn asked while another works is refused as the agency refuses a session in a turn, and how many
  // were refused so.
  busy: Mutex<bool>,
  refused: Mutex<usize>,
  // Where a turn that answers a room's words says its answer, as an agent's own round says it with its `say` tool: the
  // receiver, the agent and the road its sends are asked on. Where none is set, no answer is said.
  says: Mutex<Option<(bmo_receiver::receiver::Receiver, String, String)>>,
  // The turns, counted from 1, that say their answer though no chat line stands in their prompt, as a turn of a
  // quiet instruction that is no whisper does.
  says_turns: Mutex<Vec<usize>>,
  // Each turn it carried, by its number: whether it stands working yet and its end once it came, as the agency's
  // store is what its turn read answers from.
  turn_store: Mutex<std::collections::BTreeMap<i64, (bool, Option<serde_json::Value>)>>,
}

impl StandInSession {
  pub fn new(id: &str, answer: &str) -> Self {
    StandInSession {
      id: id.to_owned(),
      answer: answer.to_owned(),
      starts: Mutex::default(),
      started_for: Mutex::default(),
      turns: Mutex::default(),
      events: broadcast::channel(64).0,
      holding: Mutex::new(0),
      let_go: Notify::new(),
      working: Mutex::new(false),
      naming_late: Mutex::new(false),
      name: Notify::new(),
      ending: Mutex::default(),
      script: Mutex::default(),
      holding_turn: Mutex::default(),
      working_for: Mutex::new(Duration::ZERO),
      prefix_change: Mutex::default(),
      handoff_lost: Mutex::default(),
      generation: Mutex::new(json!(null)),
      logged: Mutex::default(),
      provider: Mutex::new("provider-a".to_owned()),
      carried: Mutex::new(1000),
      folds_itself: Mutex::new(false),
      acting: Mutex::default(),
      hide_situation: Mutex::new(true),
      refusing: Mutex::default(),
      failing: Mutex::default(),
      busy: Mutex::default(),
      refused: Mutex::default(),
      says: Mutex::default(),
      says_turns: Mutex::default(),
      turn_store: Mutex::default(),
    }
  }

  /// What the agency's turn read answers for the turn numbered `turn`: `running` while it works, `ended` once it
  /// ended, nothing where no such turn was ever carried.
  pub fn read(&self, turn: i64) -> Option<receiver_ports::agency::TurnRead> {
    use receiver_ports::agency::TurnRead;

    let (working, end) = self.turn_store.lock().unwrap().get(&turn).cloned()?;

    if working {
      return Some(TurnRead {
        state: "running".to_owned(),
        ..TurnRead::default()
      });
    }

    let end = end.unwrap_or_else(|| json!({}));

    Some(TurnRead {
      state: "ended".to_owned(),
      outcome: end.get("outcome").and_then(|one| one.as_str()).map(str::to_owned),
      answer: end.get("answer").and_then(|one| one.as_str()).map(str::to_owned),
      reason: end.get("reason").and_then(|one| one.as_str()).map(str::to_owned),
      delivery: end.get("delivery").cloned().and_then(|one| serde_json::from_value(one).ok()),
      waiting: None,
    })
  }

  /// A turn asked while another works is refused 409 `session-busy`, as the agency refuses a session in a turn.
  pub fn busy(self) -> Self {
    *self.busy.lock().unwrap() = true;
    self
  }

  /// How many turns were refused because another worked.
  pub fn refused(&self) -> usize {
    *self.refused.lock().unwrap()
  }

  /// A turn whose prompt holds `words` is refused, kept out of `prompts`.
  pub fn refusing(self, words: &str) -> Self {
    *self.refusing.lock().unwrap() = Some(words.to_owned());
    self
  }

  /// A turn whose prompt holds `words` ends failed, as a run whose program died; every other answers as it would.
  pub fn failing(self, words: &str) -> Self {
    *self.failing.lock().unwrap() = Some(words.to_owned());
    self
  }

  /// From now on every turn's turn-ended says this beside its session, and its answer where none is named.
  pub fn end_as(&self, ending: Option<serde_json::Value>) {
    *self.ending.lock().unwrap() = ending;
  }

  /// The situation update's turn answers its default and stays out of `prompts`, so a test about a round reads
  /// the same turns it did.
  pub fn hiding_situations(self) -> Self {
    *self.hide_situation.lock().unwrap() = true;
    self
  }

  /// The situation update's turn is shown and answered from the script, for a test about that turn.
  pub fn showing_situations(self) -> Self {
    *self.hide_situation.lock().unwrap() = false;
    self
  }

  /// Kept for the tests that once showed an instruction stage's turn: no stage runs any more.
  pub fn showing_stages(self) -> Self {
    self
  }

  /// Its state names this reason for a changed prefix from now on.
  pub fn prefix_changed(&self, why: &str) {
    *self.prefix_change.lock().unwrap() = Some(why.to_owned());
  }

  /// Its state says, from now on, whether the agency opened it without the handoff it was owed.
  pub fn handoff_lost(&self, lost: bool) {
    *self.handoff_lost.lock().unwrap() = lost;
  }

  /// Its state says it is past every fold share from now on, and whether its program carries its own fold.
  pub fn full(self, folds_itself: bool) -> Self {
    *self.carried.lock().unwrap() = 190_000;
    *self.folds_itself.lock().unwrap() = folds_itself;
    self
  }

  /// Its state names this provider from now on.
  pub fn on_provider(self, provider: &str) -> Self {
    *self.provider.lock().unwrap() = provider.to_owned();
    self
  }

  /// Its state names this generation from now on, or none, on a session already standing.
  pub fn now_at(&self, generation: Option<i64>) {
    *self.generation.lock().unwrap() = generation.map_or(json!(null), |generation| json!(generation));
  }

  /// Its state names this generation from now on.
  pub fn at_generation(self, generation: i64) -> Self {
    *self.generation.lock().unwrap() = json!(generation);
    self
  }

  /// Every turn does this as it works, before it ends.
  pub fn acting(self, act: impl Fn(&Turn) + Send + Sync + 'static) -> Self {
    *self.acting.lock().unwrap() = Some(Box::new(act));
    self
  }

  /// The turns answer these in their order, then `answer`.
  pub fn answering(self, answers: &[&str]) -> Self {
    *self.script.lock().unwrap() = answers.iter().map(|answer| (*answer).to_owned()).collect();
    self
  }

  /// The turn numbered `turn`, counted from 1, stands working once it started, until `let_go`.
  pub fn holding_turn(self, turn: usize) -> Self {
    self.holding_turns(&[turn])
  }

  /// Each turn numbered in `turns`, counted from 1, stands working once it started, until `let_go`.
  pub fn holding_turns(self, turns: &[usize]) -> Self {
    *self.holding_turn.lock().unwrap() = turns.to_vec();
    self
  }

  /// The next turn it carries stands working unnamed, no turn.created told of it, until `name_it`, so whatever
  /// comes for its room meanwhile is waiting at once when the turn is first named.
  pub fn naming_late(self) -> Self {
    *self.naming_late.lock().unwrap() = true;
    self
  }

  /// The turn standing unnamed is named.
  pub fn name_it(&self) {
    self.name.notify_one();
  }

  /// Every turn works this long before it ends.
  pub fn working_for(self, long: Duration) -> Self {
    *self.working_for.lock().unwrap() = long;
    self
  }

  /// The first turn stands working once it started, until `let_go`.
  pub fn holding_the_first(self) -> Self {
    *self.holding.lock().unwrap() = 1;
    self
  }

  /// Every turn ends saying `ending` beside its session, in place of its answer.
  pub fn ending_with(self, ending: serde_json::Value) -> Self {
    *self.ending.lock().unwrap() = Some(ending);
    self
  }

  /// How many streams read its events now.
  pub fn listeners(&self) -> usize {
    self.events.receiver_count()
  }

  /// A turn that answers a room's words (its prompt holds a chat line) says its answer into that room, as the
  /// agent `agent`'s own round does with its `say` tool on road `via`; a turn of quiet instructions says nothing.
  pub fn says_through(&self, receiver: bmo_receiver::receiver::Receiver, agent: &str, via: &str) {
    *self.says.lock().unwrap() = Some((receiver, agent.to_owned(), via.to_owned()));
  }

  /// Each turn numbered in `turns`, counted from 1, says its answer too, whatever its prompt holds.
  pub fn saying_in(self, turns: &[usize]) -> Self {
    *self.says_turns.lock().unwrap() = turns.to_vec();
    self
  }

  /// The turn standing working ends.
  pub fn let_go(&self) {
    self.let_go.notify_one();
  }

  /// Whether a turn has started and not yet ended.
  pub fn working(&self) -> bool {
    *self.working.lock().unwrap()
  }

  /// Every turn's prompt, in the order they were carried.
  pub fn prompts(&self) -> Vec<String> {
    self.turns.lock().unwrap().iter().map(|turn| turn.prompt.clone()).collect()
  }

  /// The messages each turn it was sent answers, in order.
  pub fn answered(&self) -> Vec<Vec<i64>> {
    self.turns.lock().unwrap().iter().map(|turn| turn.answers.clone()).collect()
  }

  /// The room each turn it was sent answers, in order; None for a turn naming no room.
  pub fn rooms(&self) -> Vec<Option<i64>> {
    self
      .turns
      .lock()
      .unwrap()
      .iter()
      .map(|turn| turn.room.as_ref().map(|room| room.chat_id))
      .collect()
  }

  /// An event published on its stream.
  pub fn told(&self, kind: &str, data: serde_json::Value) {
    let _ = self.events.send(Event {
      kind: kind.to_owned(),
      data,
      ..Event::default()
    });
  }

  pub fn start(&self, agent: &str, scope: Scope) -> BoxFuture<'_, Answer<Session>> {
    self.starts.lock().unwrap().push(scope);
    self.started_for.lock().unwrap().push(agent.to_owned());

    let session = Session {
      id: self.id.clone(),
      agent: agent.to_owned(),
      scope,
    };

    Box::pin(async move { Ok(session) })
  }

  pub fn state(&self) -> BoxFuture<'_, Answer<SessionState>> {
    let state = SessionState {
      session: self.id.clone(),
      provider: Some(self.provider.lock().unwrap().clone()),
      model: Some("model-a".to_owned()),
      place: json!(null),
      generation: self.generation.lock().unwrap().clone(),
      context: json!({ "carried": *self.carried.lock().unwrap(), "window": 200000 }),
      fold_ratio: None,
      folds_itself: *self.folds_itself.lock().unwrap(),
      supervisor: None,
      role: None,
      prefix_change_reason: self.prefix_change.lock().unwrap().clone(),
      handoff_lost: *self.handoff_lost.lock().unwrap(),
    };

    Box::pin(async move { Ok(state) })
  }

  pub fn events(&self) -> BoxFuture<'_, Answer<Events>> {
    let heard = self.events.subscribe();
    let stream = futures_util::stream::unfold(heard, |mut heard| async move {
      loop {
        match heard.recv().await {
          Ok(event) => return Some((Ok(event), heard)),
          Err(broadcast::error::RecvError::Lagged(_)) => continue,
          Err(broadcast::error::RecvError::Closed) => return None,
        }
      }
    });

    Box::pin(async move { Ok(Box::pin(stream) as Events) })
  }

  pub fn turn<'a>(&'a self, turn: &'a Turn) -> BoxFuture<'a, Answer<Delivery>> {
    Box::pin(async move {
      if *self.busy.lock().unwrap() && *self.working.lock().unwrap() {
        *self.refused.lock().unwrap() += 1;

        return Err(receiver_ports::PortFailure::Answered {
          url: format!("http://agency.invalid/sessions/{}/turns", self.id),
          status: 409,
          answer: Some(WireError {
            code: "session-busy".to_owned(),
            error: format!("{} is in a turn", self.id),
          }),
        });
      }

      if self
        .refusing
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|words| turn.prompt.contains(words.as_str()))
      {
        return Err(receiver_ports::PortFailure::Answered {
          url: format!("http://agency.invalid/sessions/{}/turns", self.id),
          status: 503,
          answer: None,
        });
      }

      let hidden =
        *self.hide_situation.lock().unwrap() && turn.prompt.contains(&CHAT_ROUND.situation.previous);
      let number = {
        let mut turns = self.turns.lock().unwrap();

        if hidden {
          turns.len()
        } else {
          turns.push(turn.clone());
          turns.len()
        }
      };
      let holds = if hidden {
        false
      } else {
        let mut holding = self.holding.lock().unwrap();
        let holds = *holding > 0 || self.holding_turn.lock().unwrap().contains(&number);

        *holding = holding.saturating_sub(1);
        holds
      };
      let working_for = *self.working_for.lock().unwrap();
      let answer = if hidden {
        String::new()
      } else {
        self.script.lock().unwrap().pop_front().unwrap_or_else(|| self.answer.clone())
      };

      let names_late = !hidden && std::mem::take(&mut *self.naming_late.lock().unwrap());

      *self.working.lock().unwrap() = true;

      if !hidden {
        self.turn_store.lock().unwrap().insert(number as i64, (true, None));
      }

      if names_late {
        self.name.notified().await;
      }

      self.told(
        "turn.created",
        json!({ "session": self.id, "run": format!("run-{number}"), "turnId": number, "at": 0 }),
      );

      if holds {
        self.let_go.notified().await;
      }

      if !working_for.is_zero() {
        tokio::time::sleep(working_for).await;
      }

      if let Some(act) = self.acting.lock().unwrap().as_ref() {
        act(turn);
      }

      let says = self.says.lock().unwrap().clone();

      if let (Some((receiver, agent, via)), Some(room)) = (says, turn.room.as_ref())
        && !hidden
        && !answer.is_empty()
        && (turn.prompt.lines().any(|line| line.starts_with("[chat:"))
          || self.says_turns.lock().unwrap().contains(&number))
      {
        let said = agent_says(&receiver, &agent, room.chat_id, &via, &answer).await;

        assert!(said.get("refusal").is_none(), "the turn's say was refused: {said}");
      }

      let fails = self
        .failing
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|words| turn.prompt.contains(words.as_str()));
      let mut ended = if fails {
        json!({ "outcome": "failed", "reason": "the program died" })
      } else {
        self
          .ending
          .lock()
          .unwrap()
          .clone()
          .unwrap_or_else(|| json!({ "outcome": "answered", "answer": answer }))
      };

      ended["session"] = json!(self.id);
      *self.working.lock().unwrap() = false;

      // The hidden turns answer under the next carried turn's number, so they stand in the read store under
      // none of them; what the probe can come to read is a carried turn's own standing only.
      if !hidden && let Some(standing) = self.turn_store.lock().unwrap().get_mut(&(number as i64)) {
        *standing = (false, Some(ended.clone()));
      }

      self.told("turn.ended", ended);

      Ok(Delivery::Delivered)
    })
  }

  pub fn run_log(&self) -> BoxFuture<'_, Answer<Vec<RunLine>>> {
    let logged = self.logged.lock().unwrap().clone();

    Box::pin(async move { Ok(logged) })
  }
}

/// Kept for the tests that once set a chain of instruction stages: no stage runs any more.
pub async fn set_chain(_db: &sea_orm::DatabaseConnection, _chain: &[&str]) {}

/// No stage follows a turn: its own answer is the message.
pub async fn no_stages(_db: &sea_orm::DatabaseConnection) {}

/// What a session with a file tool does with the handoff instruction: `note` written to the file it names.
pub fn writing_handoff(note: &'static str) -> impl Fn(&Turn) + Send + Sync + 'static {
  move |turn: &Turn| {
    if let Some(path) = handoff_path(&turn.prompt) {
      std::fs::write(path, note).unwrap();
    }
  }
}

/// The file a handoff instruction names, where the prompt is one.
pub fn handoff_path(prompt: &str) -> Option<String> {
  prompt
    .lines()
    .filter(|line| line.contains("/handoffs/") && line.trim_end().ends_with(".md"))
    .find_map(|line| line.find('/').map(|at| line[at..].trim_end().to_owned()))
}

/// The words of the system's own whispered session line a prompt opens on, where it opens on one.
pub fn session_words(prompt: &str) -> Option<&str> {
  let first = prompt.lines().next()?;

  first
    .strip_prefix("[session][whisper][time:")?
    .split_once("]: ")
    .map(|(_, words)| words)
}

/// What a session does in a turn that answers a room: it says `text` into `room` with its `say` tool, as the
/// agent's own round asks it on road `via`, and what the receiver answered. The turn is working while it is said;
/// an answer that is not said goes nowhere.
pub async fn agent_says(
  receiver: &bmo_receiver::receiver::Receiver,
  agent: &str,
  room: i64,
  via: &str,
  text: &str,
) -> serde_json::Value {
  use axum::body::{Body, to_bytes};
  use axum::extract::Request;
  use room_calls::sends::{Act, Asked, Asker, SayInput};
  use tower::ServiceExt;

  const TOKEN: &str = "the-token";

  let asker = Asker {
    room: Some(room),
    via: Some(via.to_owned()),
    agent_name: Some(agent.to_owned()),
    by: Some(format!("chat:{room}")),
    ..Asker::default()
  };
  let act = Act::Say(SayInput {
    chat: None,
    via: None,
    text: text.to_owned(),
    reply: false,
    reply_to: None,
  });
  let request = Request::post("/sends")
    .header("authorization", format!("Bearer {TOKEN}"))
    .body(Body::from(serde_json::to_string(&Asked { asker, act }).unwrap()))
    .unwrap();
  let answer = bmo_receiver::routes::routes(receiver.clone(), TOKEN).oneshot(request).await.unwrap();

  assert_eq!(answer.status(), axum::http::StatusCode::OK);
  serde_json::from_slice(&to_bytes(answer.into_body(), usize::MAX).await.unwrap()).unwrap()
}
