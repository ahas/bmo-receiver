//! The stand-in for the agency.

use super::*;
use receiver_policy::voice_briefing::VOICE_BRIEFING;

/// The default answerer as the stand-in agency registers it where a test registers it not: holding each stand-in
/// chat service's own account.
pub fn default_registration() -> Agent {
  let mut agent = registration(AGENT, SENDER, vec![ADDRESS], None);

  agent.row.insert("accounts".to_owned(), service_accounts());
  agent
}

/// The default answerer's accounts as the stand-in agency registers them: each stand-in service's own.
pub fn service_accounts() -> Value {
  Value::Array(
    STAND_IN_ROADS
      .iter()
      .map(|road| serde_json::json!({ "service": road, "number": SERVICE_ACCOUNT.to_string(), "secret": "a-bot" }))
      .collect(),
  )
}

/// An agent as the agency registers it, owned by the account given: the person whose messenger account its words go
/// out in where no account of its own stands in the room.
pub fn owned_by(mut agent: Agent, account: i64) -> Agent {
  agent.row.insert("ownerAccount".to_owned(), serde_json::json!(account));
  agent
}

/// An agent as the agency registers it: the deployment's default answerer, `AGENT`, owned by the owner's account
/// as a deployment registers it, so what its sessions and rounds are told reaches his private room; any other
/// agent owned by no account unless a test says so.
pub fn registration(name: &str, label: &str, words: Vec<&str>, window: Option<i64>) -> Agent {
  let mut row = serde_json::Map::<String, Value>::new();

  row.insert("aliases".to_owned(), serde_json::json!(words.join(",")));

  if name == AGENT {
    row.insert("ownerAccount".to_owned(), serde_json::json!(OWNERS_ACCOUNT));
  }

  if let Some(window) = window {
    row.insert("windowSeconds".to_owned(), serde_json::json!(window));
  }

  Agent {
    name: name.to_owned(),
    label: Some(label.to_owned()),
    awake: true,
    brain_folder: None,
    row,
  }
}

/// One ask of the narrator.
#[derive(Debug, Clone)]
pub struct Narration {
  pub language: String,
  pub text: String,
  pub note: String,
  pub owner: Option<i64>,
}

/// Where the stand-in's sessions open a file of the receiver's.
#[derive(Clone, Default)]
pub enum Node {
  /// On this machine: a file stands where it is.
  #[default]
  Here,
  /// On a node whose files stand under the folder, each placed and read back there.
  At(PathBuf),
  /// On such a node, nothing written there coming back.
  Unfetched(PathBuf),
  /// On a node that gives no file a place.
  Refusing,
  /// The agency answers the asking with an error.
  Failing,
  /// The agency is not there.
  Down,
  /// A file is given its place to be written, and the agency is not there once a copy is to be laid.
  ReadDown(PathBuf),
}

impl Node {
  // Where a file of this machine stands on the node.
  fn holds(folder: &Path, path: &str) -> PathBuf {
    folder.join("handoffs").join(Path::new(path).file_name().unwrap_or_default())
  }

  fn placed(&self, path: &str, usage: FileUse) -> Answer<Result<String, String>> {
    let failed = |status| {
      Err(PortFailure::Answered {
        url: "agency/session/files".to_owned(),
        status,
        answer: None,
      })
    };

    match self {
      Node::Here => Ok(Ok(path.to_owned())),
      Node::At(folder) | Node::Unfetched(folder) => {
        let there = Node::holds(folder, path);

        std::fs::create_dir_all(there.parent().unwrap()).unwrap();

        if usage == FileUse::Read {
          std::fs::copy(path, &there).unwrap();
        }

        Ok(Ok(there.display().to_string()))
      }
      Node::Refusing => Ok(Err("the node gives no place".to_owned())),
      Node::Failing => failed(500),
      Node::Down => failed(503),
      Node::ReadDown(folder) => match usage {
        FileUse::Write => Node::At(folder.clone()).placed(path, usage),
        FileUse::Read => failed(503),
      },
    }
  }
}

/// The agency: the agents it registers, the supervisors whose road answers through the rest,
/// the deployment's rest, every other agent removal it was asked, the field it refuses another agent's call on
/// where a test sets one, every push it was asked with what it says of it (a push failing where it says
/// nothing), and the session its rounds go on where a test stands one.
pub struct StandInAgency {
  pub session: Mutex<Option<Arc<StandInSession>>>,
  /// Every owner whose slots it was asked to give back, in order.
  pub double_releases: Mutex<Vec<String>>,
  /// Every session asked to stop its run, in order; the send the stand-in session holds ends stopped.
  pub interrupts: Mutex<Vec<String>>,
  /// Set, a stop leaves the send standing and every ask after the first is refused as for an ended run.
  pub interrupt_lingers: std::sync::atomic::AtomicBool,
  pub removals: Mutex<Vec<(String, Removal)>>,
  pub refusing: Mutex<Option<FieldRefusal>>,
  /// The code a removal is refused with, as the agency's 409, where a test sets one.
  pub removal_refused: Mutex<Option<String>>,
  /// Every reset it was asked, the supervisor and the body, in order.
  pub resets: Mutex<Vec<(String, Value)>>,
  pub pushes: Mutex<Vec<(String, String)>>,
  /// Every ask for first words, with its session, in order.
  pub first_asks: Mutex<Vec<(String, FirstWordsAsk)>>,
  /// What the asks that wait on words are answered, in order; none left, no program stands.
  pub first_answers: Mutex<VecDeque<Answer<FirstWords>>>,
  /// Where a test holds asks for first words: each one, once recorded, answers only after the test lets one go.
  pub held_first_words: Mutex<Option<Arc<tokio::sync::Notify>>>,
  /// The files each push named, in the order of `pushes`.
  pub pushed_files: Mutex<Vec<Vec<String>>>,
  pub pushed_answers: Mutex<Vec<Vec<i64>>>,
  pub saying: Mutex<Option<Said>>,
  /// The numbers it names unread of the pushed words; none set, the read fails.
  pub unread_words: Mutex<Option<Vec<i64>>>,
  /// The sessions asked for their unread words, one an ask.
  pub unread_asks: Mutex<Vec<String>>,
  /// Whether an ask for the unread words is never answered.
  pub unread_hangs: std::sync::atomic::AtomicBool,
  /// The events it keeps from the moment its output is next read, as the agency's end is published after it.
  pub kept_after_output: Mutex<Option<Vec<Event>>>,
  /// Whether every push is answered that no such run is going.
  pub run_gone: Mutex<bool>,
  /// Every session whose output it was asked to read, in order.
  pub output_reads: Mutex<Vec<String>>,
  /// Whether its output read reaches nothing at all, as an agency that is not there does. Where the read reaches
  /// the session it stands, it answers that send's standing as the session knows it.
  pub output_unreachable: std::sync::atomic::AtomicBool,
  /// Whether each push asked to be read at once, in the order of `pushes`.
  pub pushed_now: Mutex<Vec<bool>>,
  /// Where a test holds pushes: each one, once recorded, answers only after the test lets one go here.
  pub held_pushes: Mutex<Option<Arc<tokio::sync::Notify>>>,
  /// Where a test holds output reads: each one, once recorded, answers only after the test lets one go here.
  pub held_outputs: Mutex<Option<Arc<tokio::sync::Notify>>>,
  /// Where a test holds the forgetting of loads: each ask, once recorded, answers only after the test lets one go.
  pub held_forgets: Mutex<Option<Arc<tokio::sync::Notify>>>,
  /// Whether a scripted stream stays open past its events rather than end.
  pub streams_stay_open: std::sync::atomic::AtomicBool,
  pub agents: Mutex<Vec<Agent>>,
  /// Each account whose ground a test named, as the folders it answers for it.
  pub grounds: Mutex<BTreeMap<i64, Vec<String>>>,
  /// Each worker a test runs a job on, as the ground it answers for that job's run.
  pub run_grounds: Mutex<BTreeMap<String, RunGround>>,
  /// How often it was asked for its agents.
  pub agents_asked: AtomicUsize,
  /// Every supervisor it was asked for by its name, in order.
  pub supervisors_read: Mutex<Vec<String>>,
  // Whether one supervisor's fresh read fails while the list still answers.
  pub unread: Mutex<bool>,
  /// Every supervisor whose reset point alone it was asked for, in order.
  pub reset_points_read: Mutex<Vec<String>>,
  /// Every supervisor an add handed it, in order.
  pub added_rows: Mutex<Vec<NewSupervisor>>,
  pub roads_answering: Mutex<BTreeSet<String>>,
  /// The roads closed while the deployment does not rest, each with why; while it rests, `roads_answering`
  /// alone answer.
  pub closed_roads: Mutex<BTreeMap<String, Closing>>,
  pub rest: Mutex<Rest>,
  // Whether its rest is answered in a shape the call does not read, as an agency of another version answers.
  pub rest_unreadable: Mutex<bool>,
  pub passed: Mutex<Option<RestKind>>,
  // The rooms it was asked to forget, each with whether the asking was a preview.
  pub forgotten: Mutex<Vec<(i64, bool)>>,
  /// The roles it lists.
  pub roles: Mutex<Vec<Role>>,
  /// The repositories it lists.
  pub repositories: Mutex<Vec<Repository>>,
  // Every round whose runs it was asked for, and every message attached to a run, as the run and the message.
  pub rounds_asked: Mutex<Vec<String>>,
  /// The sessions a fold was asked of.
  pub folds: Mutex<Vec<String>>,
  /// The runs still open, as the list of runs answers them.
  pub open: Mutex<Vec<OpenRun>>,
  /// The jobs starting or running, as the list of jobs answers them.
  pub running: Mutex<Vec<ListedJob>>,
  /// The jobs ended lately, beside those running.
  pub recent: Mutex<Vec<ListedJob>>,
  // Whether the list of running jobs is asked and never answered.
  pub jobs_unanswered: Mutex<bool>,
  pub attached: Mutex<Vec<(i64, i64)>>,
  // The sessions it lists, each with its state, where a test sets them.
  pub listed: Mutex<Option<Vec<(Session, SessionState)>>>,
  // Whether it answers nothing of its agents and sessions, as an agency that is down.
  pub down: Mutex<bool>,
  /// Whether its list of agents goes unanswered while a read of one still answers.
  pub unlisted: Mutex<bool>,
  /// Set, the default answerer has no supervisor until one is added or registered.
  pub no_default: Mutex<bool>,
  // Each session's loaded documents, as the last keep left them.
  pub loads: Mutex<BTreeMap<String, Vec<Load>>>,
  // Every session whose loads it was asked to forget, in order.
  pub loads_forgotten: Mutex<Vec<String>>,
  /// Every text it was asked to word for the ear, in order.
  pub narrated: Mutex<Vec<Narration>>,
  /// What the narrator answers, in the order asked; with none left it answers as an agency that is down.
  pub narrations: Mutex<std::collections::VecDeque<String>>,
  /// While it holds true, every ask of the narrator waits to be answered.
  pub narrator_held: tokio::sync::watch::Sender<bool>,
  /// A text holding it is never answered, where a test sets one.
  pub narrator_stuck_on: Mutex<Option<String>>,
  /// Every asking for the readings of a text's two-way words, in order.
  pub picked: Mutex<Vec<Narration>>,
  /// What those askings are answered, in the order asked; with none left as an agency that is down.
  pub picks: Mutex<std::collections::VecDeque<String>>,
  /// While it holds true, every asking for readings waits to be answered.
  pub picker_held: tokio::sync::watch::Sender<bool>,
  // Every session it was asked to end, in order.
  pub ends: Mutex<Vec<String>>,
  /// Every session it was asked to put to rest, in order.
  pub rests: Mutex<Vec<String>>,
  /// The events it keeps, as its page of kept events answers them.
  pub kept: Mutex<Vec<Event>>,
  /// The streams it opens in their order where a test scripts them: each carries its events and then ends, as a
  /// stream an agency's restart cuts; one opened past the script is refused as an agency that is down.
  pub streams: Mutex<Option<std::collections::VecDeque<Vec<Event>>>>,
  /// What its output read answers for each session, where a test sets it; `unknown-session` for any other.
  pub outputs: Mutex<BTreeMap<String, Output>>,
  /// The agency on a real port that carries its sends, their events and their reads, where a test stands one.
  pub carrier: Mutex<Option<Arc<dyn Agency>>>,
  /// Whether no session stands to start, its program gone: a start answers 404.
  pub none_standing: Mutex<bool>,
  /// The typed line every supervisor's program is on, where a test sets one.
  pub typed: Mutex<Option<TypedLine>>,
  /// The block every session's answer is writing, where a test sets one.
  pub block: Mutex<Option<OpenBlock>>,
  /// Where its sessions open the receiver's files, and how often it was asked for a place.
  pub node: Mutex<Node>,
  pub places_asked: AtomicUsize,
}

impl StandInAgency {
  pub fn new() -> Self {
    StandInAgency {
      session: Mutex::default(),
      double_releases: Mutex::default(),
      interrupts: Mutex::default(),
      interrupt_lingers: Default::default(),
      removals: Mutex::default(),
      refusing: Mutex::default(),
      removal_refused: Mutex::default(),
      none_standing: Mutex::default(),
      resets: Mutex::default(),
      pushes: Mutex::default(),
      first_asks: Mutex::default(),
      first_answers: Mutex::default(),
      held_first_words: Mutex::default(),
      pushed_files: Mutex::default(),
      pushed_answers: Mutex::default(),
      saying: Mutex::default(),
      unread_words: Mutex::default(),
      unread_asks: Mutex::default(),
      unread_hangs: std::sync::atomic::AtomicBool::new(false),
      kept_after_output: Mutex::default(),
      run_gone: Mutex::default(),
      output_reads: Mutex::default(),
      output_unreachable: std::sync::atomic::AtomicBool::new(false),
      pushed_now: Mutex::default(),
      held_pushes: Mutex::default(),
      held_outputs: Mutex::default(),
      held_forgets: Mutex::default(),
      streams_stay_open: std::sync::atomic::AtomicBool::new(false),
      agents: Mutex::default(),
      agents_asked: AtomicUsize::new(0),
      supervisors_read: Mutex::default(),
      unread: Mutex::default(),
      reset_points_read: Mutex::default(),
      added_rows: Mutex::default(),
      grounds: Mutex::default(),
      run_grounds: Mutex::default(),
      roads_answering: Mutex::default(),
      closed_roads: Mutex::default(),
      rest: Mutex::new(Rest {
        resting: false,
        until: None,
        kind: None,
      }),
      rest_unreadable: Mutex::default(),
      passed: Mutex::default(),
      forgotten: Mutex::default(),
      roles: Mutex::default(),
      repositories: Mutex::default(),
      rounds_asked: Mutex::default(),
      folds: Mutex::default(),
      open: Mutex::default(),
      running: Mutex::default(),
      recent: Mutex::default(),
      jobs_unanswered: Mutex::default(),
      attached: Mutex::default(),
      listed: Mutex::default(),
      down: Mutex::default(),
      unlisted: Mutex::default(),
      no_default: Mutex::default(),
      loads: Mutex::default(),
      loads_forgotten: Mutex::default(),
      narrated: Mutex::default(),
      narrations: Mutex::default(),
      narrator_held: Default::default(),
      narrator_stuck_on: Mutex::default(),
      picked: Mutex::default(),
      picks: Mutex::default(),
      picker_held: Default::default(),
      ends: Mutex::default(),
      rests: Mutex::default(),
      kept: Mutex::default(),
      streams: Mutex::default(),
      outputs: Mutex::default(),
      carrier: Mutex::default(),
      typed: Mutex::default(),
      block: Mutex::default(),
      node: Mutex::default(),
      places_asked: AtomicUsize::new(0),
    }
  }

  /// The typed line every supervisor's program is on from now on: none where `typed` is none.
  pub fn typing(&self, typed: Option<TypedLine>) {
    *self.typed.lock().unwrap() = typed;
  }

  /// The block every session's answer is writing from now on.
  pub fn writing_block(&self, kind: &str, index: u64, bytes: u64) {
    *self.block.lock().unwrap() = Some(OpenBlock {
      index,
      kind: kind.to_owned(),
      bytes,
    });
  }

  /// Its sends, their events and their reads carried from now on by `carrier`.
  pub fn carried_through(&self, carrier: Arc<dyn Agency>) {
    *self.carrier.lock().unwrap() = Some(carrier);
  }

  fn carrier(&self) -> Option<Arc<dyn Agency>> {
    self.carrier.lock().unwrap().clone()
  }

  /// The streams it opens from now on, each its events and then its end.
  pub fn streaming(&self, streams: Vec<Vec<Event>>) {
    *self.streams.lock().unwrap() = Some(streams.into());
  }

  /// What its output read answers for the session from now on.
  pub fn reading(&self, session: &str, read: Output) {
    self.outputs.lock().unwrap().insert(session.to_owned(), read);
  }

  /// The events it keeps from now on, oldest first.
  pub fn keeping(&self, events: Vec<Event>) {
    *self.kept.lock().unwrap() = events;
  }

  /// The events it keeps once its output is next read, replacing those it keeps now.
  pub fn keeping_after_output(&self, events: Vec<Event>) {
    *self.kept_after_output.lock().unwrap() = Some(events);
  }

  /// Every session it was asked to put to rest, in order.
  pub fn rested(&self) -> Vec<String> {
    self.rests.lock().unwrap().clone()
  }

  /// Every session it was asked to end, in order.
  pub fn ended(&self) -> Vec<String> {
    self.ends.lock().unwrap().clone()
  }

  /// Every session whose loads it was asked to forget, in order.
  pub fn loads_forgotten(&self) -> Vec<String> {
    self.loads_forgotten.lock().unwrap().clone()
  }

  /// The sessions it lists, each with the state it answers for it.
  pub fn listing(&self, sessions: Vec<(Session, SessionState)>) {
    *self.listed.lock().unwrap() = Some(sessions);
  }

  /// Answering nothing of its agents and sessions from now on.
  pub fn going_down(&self) {
    *self.down.lock().unwrap() = true;
  }

  fn is_down(&self) -> bool {
    *self.down.lock().unwrap()
  }

  pub fn registering(&self, agents: Vec<Agent>) {
    *self.agents.lock().unwrap() = agents.clone();
  }

  /// The agents it registers now.
  pub fn agents(&self) -> Vec<Agent> {
    self.agents.lock().unwrap().clone()
  }

  pub fn answering_on_their_roads(&self, agents: Vec<String>) {
    *self.roads_answering.lock().unwrap() =
      agents.iter().map(|agent| agent.to_owned()).collect::<BTreeSet<String>>();
  }

  pub fn closing_road(&self, agent: &str, why: &str, until: Option<i64>) {
    let closing = Closing {
      why: why.to_owned(),
      until,
    };

    self.closed_roads.lock().unwrap().insert(agent.to_owned(), closing);
  }

  pub fn opening_road(&self, agent: &str) {
    self.closed_roads.lock().unwrap().remove(agent);
  }

  pub fn at_rest(&self, rest: Rest) {
    *self.rest.lock().unwrap() = rest.clone();
  }

  /// The folders it answers as the ground of `account`, for a test whose files stand in one of them.
  pub fn grounding(&self, account: i64, folders: &[&std::path::Path]) {
    *self.grounds.lock().unwrap() =
      [(account, folders.iter().map(|folder| folder.to_string_lossy().into_owned()).collect())]
        .into_iter()
        .collect();
  }

  /// A job running on `worker` for an item ordered by `account`, whose run stands on these folders.
  pub fn running(&self, worker: &str, account: i64, folders: &[&str]) {
    self.run_grounds.lock().unwrap().insert(
      worker.to_owned(),
      RunGround {
        worker: worker.to_owned(),
        job: 1,
        item: Some(1),
        account,
        folders: folders.iter().map(|folder| (*folder).to_owned()).collect(),
      },
    );
  }

  /// Its rest answered from now on in a shape the call does not read.
  pub fn rest_unreadable(&self) {
    *self.rest_unreadable.lock().unwrap() = true;
  }

  /// No session standing to start from now on, as where the agent's program went down: a start answers 404.
  pub fn none_standing(&self) {
    *self.none_standing.lock().unwrap() = true;
  }

  /// The session its rounds go on.
  pub fn carrying_on(&self, session: Arc<StandInSession>) {
    *self.session.lock().unwrap() = Some(session);
  }

  fn standing_session(&self) -> Option<Arc<StandInSession>> {
    self.session.lock().unwrap().clone()
  }
}

fn not_asked_agency<T>(what: &str) -> BoxFuture<'_, Answer<T>> {
  panic!("a stand-in agency was asked {what}, which no test sets")
}

// What an agency that is down answers.
fn agency_down<T: Send + 'static>(path: &str) -> BoxFuture<'static, Answer<T>> {
  let url = format!("http://agency.invalid/{path}");

  Box::pin(async move {
    Err(PortFailure::Answered {
      url,
      status: 503,
      answer: None,
    })
  })
}

impl Agency for StandInAgency {
  fn aloud<'a>(
    &'a self,
    language: &'a str,
    text: &'a str,
    note: &'a str,
    owner: Option<i64>,
  ) -> BoxFuture<'a, Answer<String>> {
    let asked = Narration {
      language: language.to_owned(),
      text: text.to_owned(),
      note: note.to_owned(),
      owner,
    };

    if VOICE_BRIEFING.pick_note.lines().next().is_some_and(|opening| note.starts_with(opening)) {
      self.picked.lock().unwrap().push(asked);
      let mut held = self.picker_held.subscribe();

      return Box::pin(async move {
        // Its sender is this stand-in's own, which outlives the ask.
        let _ = held.wait_for(|held| !held).await;
        let answer = self.picks.lock().unwrap().pop_front();

        match answer {
          Some(answer) => Ok(answer),
          None => agency_down("translation-runs").await,
        }
      });
    }

    self.narrated.lock().unwrap().push(asked);

    let mut held = self.narrator_held.subscribe();
    let stuck = self.narrator_stuck_on.lock().unwrap().as_ref().is_some_and(|on| text.contains(on));

    Box::pin(async move {
      if stuck {
        std::future::pending::<()>().await;
      }

      // Its sender is this stand-in's own, which outlives the ask.
      let _ = held.wait_for(|held| !held).await;
      let answer = self.narrations.lock().unwrap().pop_front();

      match answer {
        Some(answer) => Ok(answer),
        None => agency_down("translation-runs").await,
      }
    })
  }

  fn supervisors(&self) -> BoxFuture<'_, Answer<Agents>> {
    self.agents_asked.fetch_add(1, Ordering::SeqCst);

    if self.is_down() || *self.unlisted.lock().unwrap() {
      return agency_down("supervisors");
    }

    // The default answerer stands registered as holding each stand-in service's own account, as the deployment
    // registers it: where a test registers it naming no accounts, it holds those all the same.
    let mut agents = self.agents.lock().unwrap().clone();

    match agents.iter_mut().find(|agent| agent.name == AGENT) {
      Some(agent) if !agent.row.contains_key("accounts") => {
        agent.row.insert("accounts".to_owned(), service_accounts());
      }
      Some(_) => {}
      None if *self.no_default.lock().unwrap() => {}
      None => agents.push(default_registration()),
    }

    Box::pin(async move {
      Ok(Agents {
        agents,
        more: false,
      })
    })
  }

  fn supervisor<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Answer<Option<Agent>>> {
    self.supervisors_read.lock().unwrap().push(name.to_owned());

    if self.is_down() || *self.unread.lock().unwrap() {
      return agency_down("supervisors");
    }

    let found = self.agents.lock().unwrap().iter().find(|agent| agent.name == name).cloned();

    Box::pin(async move { Ok(found) })
  }

  fn reset_point<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Answer<Option<ResetPoint>>> {
    self.reset_points_read.lock().unwrap().push(name.to_owned());

    if self.is_down() {
      return agency_down("supervisors");
    }

    let found =
      self
        .agents
        .lock()
        .unwrap()
        .iter()
        .find(|agent| agent.name == name)
        .map(|agent| ResetPoint {
          supervisor: agent.name.clone(),
          reset_point: agent.row.get("resetPoint").and_then(Value::as_i64),
        });

    Box::pin(async move { Ok(found) })
  }

  fn live_review<'a>(&'a self, name: &'a str) -> BoxFuture<'a, Answer<Option<LiveReview>>> {
    if self.is_down() || *self.unread.lock().unwrap() {
      return agency_down("supervisors");
    }

    let found =
      self
        .agents
        .lock()
        .unwrap()
        .iter()
        .find(|agent| agent.name == name)
        .map(|agent| LiveReview {
          supervisor: agent.name.clone(),
          live_review: agent.row.get("liveReview").and_then(Value::as_bool) == Some(true),
        });

    Box::pin(async move { Ok(found) })
  }

  fn roles(&self) -> BoxFuture<'_, Answer<Vec<Role>>> {
    let roles = self.roles.lock().unwrap().clone();

    Box::pin(async move { Ok(roles) })
  }

  fn repositories(&self) -> BoxFuture<'_, Answer<Vec<Repository>>> {
    let repositories = self.repositories.lock().unwrap().clone();

    Box::pin(async move { Ok(repositories) })
  }

  fn road<'a>(&'a self, supervisor: &'a str) -> BoxFuture<'a, Answer<Road>> {
    let closed = self.closed_roads.lock().unwrap().get(supervisor).cloned();
    let answers = match self.rest.lock().unwrap().resting {
      true => self.roads_answering.lock().unwrap().contains(supervisor),
      false => closed.is_none(),
    };

    Box::pin(async move { Ok(Road { answers, closed }) })
  }

  fn typed_line<'a>(&'a self, _supervisor: &'a str) -> BoxFuture<'a, Answer<Option<TypedLine>>> {
    let typed = self.typed.lock().unwrap().clone();

    Box::pin(async move { Ok(typed) })
  }

  fn person_ground<'a>(&'a self, account: i64) -> BoxFuture<'a, Answer<PersonGround>> {
    if let Some(named) = self.grounds.lock().unwrap().get(&account).cloned() {
      return Box::pin(async move {
        Ok(PersonGround {
          account,
          folders: named,
        })
      });
    }
    let workspaces: Vec<String> = self
      .agents
      .lock()
      .unwrap()
      .iter()
      .filter(|agent| agent.row.get("ownerAccount").and_then(Value::as_i64) == Some(account))
      .map(|agent| format!("/workspaces/{}/scratch", agent.name))
      .collect();
    // The stand-in names the home its own way: what the agency really answers is its isolation policy's, and a
    // test of the receiver reads the join, not the naming.
    let mut folders = vec![format!("/isolation/{account}/home")];

    folders.extend(workspaces);

    Box::pin(async move { Ok(PersonGround { account, folders }) })
  }

  fn run_ground<'a>(&'a self, worker: &'a str) -> BoxFuture<'a, Answer<Option<RunGround>>> {
    let run = self.run_grounds.lock().unwrap().get(worker).cloned();

    Box::pin(async move { Ok(run) })
  }

  fn unit_ground(&self, unit: i64) -> BoxFuture<'_, Answer<UnitGround>> {
    let folders: Vec<String> = self
      .agents
      .lock()
      .unwrap()
      .iter()
      .filter(|agent| agent.row.get("ownerUnit").and_then(Value::as_i64) == Some(unit))
      .map(|agent| format!("/workspaces/{}/scratch", agent.name))
      .collect();

    Box::pin(async move { Ok(UnitGround { unit, folders }) })
  }

  fn rest(&self) -> BoxFuture<'_, Answer<Rest>> {
    if *self.rest_unreadable.lock().unwrap() {
      return Box::pin(async move {
        Err(PortFailure::Undecodable {
          url: "http://agency.invalid/rest".to_owned(),
          why: "missing field `resting`".to_owned(),
        })
      });
    }

    let rest = self.rest.lock().unwrap().clone();

    Box::pin(async move { Ok(rest) })
  }

  fn passed_rest(&self) -> BoxFuture<'_, Answer<Passed>> {
    let kind = *self.passed.lock().unwrap();

    Box::pin(async move { Ok(Passed { kind }) })
  }

  fn start<'a>(
    &'a self,
    agent: &'a str,
    scope: Scope,
    settings_room: Option<i64>,
  ) -> BoxFuture<'a, Answer<Session>> {
    if *self.none_standing.lock().unwrap() {
      return Box::pin(async {
        Err(PortFailure::Answered {
          url: "http://agency.invalid/sessions".to_owned(),
          status: 404,
          answer: None,
        })
      });
    }

    let Some(session) = self.standing_session() else {
      return not_asked_agency("a session");
    };

    session.settings_rooms.lock().unwrap().push((scope, settings_room));

    Box::pin(async move { session.start(agent, scope).await })
  }

  fn send<'a>(&'a self, send: &'a SendAsk) -> BoxFuture<'a, Answer<Sent>> {
    if let Some(carrier) = self.carrier() {
      return Box::pin(async move { carrier.send(send).await });
    }

    let Some(session) = self.standing_session() else { return not_asked_agency("a send") };

    Box::pin(async move { session.send(send).await })
  }

  fn state<'a>(&'a self, session: &'a str) -> BoxFuture<'a, Answer<SessionState>> {
    if self.is_down() {
      return agency_down("session/state");
    }

    let listed = self.listed.lock().unwrap().clone().unwrap_or_default();

    if let Some((_, state)) = listed.into_iter().find(|(listed, _)| listed.id == session) {
      return Box::pin(async move { Ok(state) });
    }

    let Some(session) = self.standing_session() else {
      return not_asked_agency("a session's state");
    };

    Box::pin(async move { session.state().await })
  }

  fn double_release<'a>(&'a self, owner: &'a str) -> BoxFuture<'a, Answer<()>> {
    self.double_releases.lock().unwrap().push(owner.to_owned());

    Box::pin(async { Ok(()) })
  }

  fn fold<'a>(&'a self, session: &'a str) -> BoxFuture<'a, Answer<()>> {
    self.folds.lock().unwrap().push(session.to_owned());
    Box::pin(async { Ok(()) })
  }

  fn interrupt<'a>(&'a self, session: &'a str) -> BoxFuture<'a, Answer<()>> {
    let asked = {
      let mut interrupts = self.interrupts.lock().unwrap();

      interrupts.push(session.to_owned());
      interrupts.len()
    };

    if self.interrupt_lingers.load(std::sync::atomic::Ordering::SeqCst) {
      let refused = PortFailure::Answered {
        url: "sessions/interrupt".into(),
        status: 410,
        answer: None,
      };

      return Box::pin(async move { if asked == 1 { Ok(()) } else { Err(refused) } });
    }

    if let Some(standing) = self.session.lock().unwrap().clone() {
      // As the agency ends a run it was asked to interrupt: failed, not stopped.
      standing
        .end_as(Some(serde_json::json!({ "outcome": "failed", "reason": "the run was interrupted" })));
      standing.let_go();
    }

    Box::pin(async { Ok(()) })
  }

  fn first_words<'a>(
    &'a self,
    session: &'a str,
    ask: &'a FirstWordsAsk,
  ) -> BoxFuture<'a, Answer<FirstWords>> {
    self.first_asks.lock().unwrap().push((session.to_owned(), ask.clone()));

    let stands = ask.within_ms == 0;
    let held = self.held_first_words.lock().unwrap().clone();

    Box::pin(async move {
      let none = |why: &str| FirstWords {
        text: None,
        why: Some(why.to_owned()),
      };

      if stands {
        return Ok(none("late"));
      }

      if let Some(held) = held {
        held.notified().await;
      }

      self
        .first_answers
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or_else(|| Ok(none("not-standing")))
    })
  }

  fn rest_session<'a>(&'a self, session: &'a str) -> BoxFuture<'a, Answer<()>> {
    self.rests.lock().unwrap().push(session.to_owned());
    Box::pin(async { Ok(()) })
  }

  fn interrupt_keyed<'a>(&'a self, session: &'a str, key: &'a str) -> BoxFuture<'a, Answer<()>> {
    if let Some(carrier) = self.carrier() {
      return Box::pin(async move { carrier.interrupt_keyed(session, key).await });
    }

    self.interrupt(session)
  }

  // A session is ended only where a test stands one, as a replaced session is.
  fn end<'a>(&'a self, session: &'a str) -> BoxFuture<'a, Answer<()>> {
    if self.standing_session().is_none() {
      return not_asked_agency("an end");
    }

    self.ends.lock().unwrap().push(session.to_owned());

    Box::pin(async { Ok(()) })
  }

  fn sessions(&self) -> BoxFuture<'_, Answer<Vec<Session>>> {
    if self.is_down() {
      return agency_down("session/list");
    }

    let listed = self.listed.lock().unwrap().clone().unwrap_or_default();

    Box::pin(async move { Ok(listed.into_iter().map(|(session, _)| session).collect()) })
  }

  fn forget_room(&self, chat_id: i64, dry_run: bool) -> BoxFuture<'_, Answer<Forgotten>> {
    self.forgotten.lock().unwrap().push((chat_id, dry_run));

    Box::pin(async {
      Ok(Forgotten {
        gone: json!({ "sessions": 1 }).as_object().unwrap().clone(),
        stayed: vec![],
      })
    })
  }

  fn register_hook<'a>(
    &'a self,
    _point: &'a str,
    _url: &'a str,
    _token: &'a str,
  ) -> BoxFuture<'a, Answer<()>> {
    Box::pin(async { Ok(()) })
  }

  fn run_log<'a>(&'a self, run: &'a str, after: Option<i64>) -> BoxFuture<'a, Answer<Vec<RunLine>>> {
    if let Some(carrier) = self.carrier() {
      return Box::pin(async move { carrier.run_log(run, after).await });
    }

    let Some(session) = self.standing_session() else {
      return not_asked_agency("a run's log");
    };

    Box::pin(async move { session.run_log().await })
  }

  fn open_block<'a>(&'a self, _session: &'a str) -> BoxFuture<'a, Answer<Option<OpenBlock>>> {
    let block = self.block.lock().unwrap().clone();

    Box::pin(async move { Ok(block) })
  }

  fn round_runs<'a>(&'a self, round: &'a str) -> BoxFuture<'a, Answer<Vec<i64>>> {
    self.rounds_asked.lock().unwrap().push(round.to_owned());

    // Newest first, as the agency answers.
    Box::pin(async move { Ok(vec![ROUND_RUN, ROUND_RUN - 1]) })
  }

  fn open_runs(&self) -> BoxFuture<'_, Answer<Vec<OpenRun>>> {
    if self.is_down() {
      return agency_down("runs");
    }

    let open = self.open.lock().unwrap().clone();

    Box::pin(async move { Ok(open) })
  }

  fn running_jobs(&self) -> BoxFuture<'_, Answer<Vec<ListedJob>>> {
    if self.is_down() {
      return agency_down("jobs");
    }

    if *self.jobs_unanswered.lock().unwrap() {
      return Box::pin(std::future::pending());
    }

    let running = self.running.lock().unwrap().clone();

    Box::pin(async move { Ok(running) })
  }

  fn recent_jobs(&self) -> BoxFuture<'_, Answer<Vec<ListedJob>>> {
    if self.is_down() {
      return agency_down("jobs");
    }

    let recent = self.recent.lock().unwrap().clone();
    let running = self.running.lock().unwrap().clone();

    Box::pin(async move { Ok(running.into_iter().chain(recent).collect()) })
  }

  fn jobs_of(&self, item: i64) -> BoxFuture<'_, Answer<Vec<ListedJob>>> {
    if self.is_down() {
      return agency_down("jobs");
    }

    let mut jobs = self.recent.lock().unwrap().clone();

    jobs.extend(self.running.lock().unwrap().clone());
    jobs.retain(|job| job.item_id == Some(item));

    Box::pin(async move { Ok(jobs) })
  }

  fn attach_message(&self, run: i64, message: i64) -> BoxFuture<'_, Answer<()>> {
    self.attached.lock().unwrap().push((run, message));

    Box::pin(async move { Ok(()) })
  }

  fn loads<'a>(&'a self, session: &'a str) -> BoxFuture<'a, Answer<Vec<Load>>> {
    let kept = self.loads.lock().unwrap().get(session).cloned().unwrap_or_default();

    Box::pin(async move { Ok(kept) })
  }

  fn forget_loads<'a>(&'a self, session: &'a str) -> BoxFuture<'a, Answer<()>> {
    self.loads_forgotten.lock().unwrap().push(session.to_owned());
    self.loads.lock().unwrap().remove(session);

    let held = self.held_forgets.lock().unwrap().clone();

    Box::pin(async move {
      if let Some(held) = held {
        held.notified().await;
      }

      Ok(())
    })
  }

  fn output<'a>(&'a self, session: &'a str) -> BoxFuture<'a, Answer<Output>> {
    self.output_reads.lock().unwrap().push(session.to_owned());

    if let Some(events) = self.kept_after_output.lock().unwrap().take() {
      *self.kept.lock().unwrap() = events;
    }

    let held = self.held_outputs.lock().unwrap().clone();

    if let Some(carrier) = self.carrier() {
      return Box::pin(async move { carrier.output(session).await });
    }

    if self.output_unreachable.load(Ordering::SeqCst) {
      return Box::pin(async move {
        Err(PortFailure::Transport {
          url: format!("agency/sessions/{session}/output"),
          why: "the agency is not there".to_owned(),
        })
      });
    }

    let read = self
      .outputs
      .lock()
      .unwrap()
      .get(session)
      .cloned()
      .or_else(|| self.standing_session().and_then(|standing| standing.output()));

    Box::pin(async move {
      if let Some(held) = held {
        held.notified().await;
      }

      read.ok_or_else(|| PortFailure::Answered {
        url: format!("http://agency.invalid/sessions/{session}/output"),
        status: 404,
        answer: Some(receiver_ports::WireError {
          code: "unknown-session".to_owned(),
          error: "The session holds no run to read.".to_owned(),
        }),
      })
    })
  }

  fn kept_events(&self, after: Option<i64>) -> BoxFuture<'_, Answer<KeptEvents>> {
    if let Some(carrier) = self.carrier() {
      return Box::pin(async move { carrier.kept_events(after).await });
    }

    let ends = self.standing_session().map(|session| session.kept_ends()).unwrap_or_default();
    let items = self
      .kept
      .lock()
      .unwrap()
      .iter()
      .chain(&ends)
      .filter(|event| after.is_none_or(|after| event.id.is_some_and(|id| id > after)))
      .cloned()
      .collect();

    Box::pin(async move { Ok(KeptEvents { items, more: false }) })
  }

  fn events<'a>(&'a self, kinds: &'a [&'a str]) -> BoxFuture<'a, Answer<Events>> {
    if let Some(carrier) = self.carrier() {
      return Box::pin(async move { carrier.events(kinds).await });
    }

    if let Some(streams) = self.streams.lock().unwrap().as_mut() {
      let Some(events) = streams.pop_front() else {
        return agency_down("events");
      };

      let stays_open = self.streams_stay_open.load(Ordering::SeqCst);

      return Box::pin(async move {
        let scripted = futures_util::stream::iter(events.into_iter().map(Ok));
        let stream: Events = if stays_open {
          scripted.chain(futures_util::stream::pending()).boxed()
        } else {
          scripted.boxed()
        };

        Ok(stream)
      });
    }

    let Some(session) = self.standing_session() else {
      return not_asked_agency("the events");
    };

    Box::pin(async move { session.events().await })
  }

  fn push<'a>(
    &'a self,
    session: &'a str,
    words: &'a str,
    files: &'a [String],
    answers: &'a [i64],
    now: bool,
  ) -> BoxFuture<'a, Answer<Said>> {
    self.pushes.lock().unwrap().push((session.to_owned(), words.to_owned()));
    self.pushed_files.lock().unwrap().push(files.to_vec());
    self.pushed_answers.lock().unwrap().push(answers.to_vec());
    self.pushed_now.lock().unwrap().push(now);

    let said = *self.saying.lock().unwrap();
    let held = self.held_pushes.lock().unwrap().clone();
    let gone = *self.run_gone.lock().unwrap();

    Box::pin(async move {
      if let Some(held) = held {
        held.notified().await;
      }

      if gone {
        return Err(PortFailure::Answered {
          url: "agency/session/push".to_owned(),
          status: 404,
          answer: None,
        });
      }

      said.ok_or(PortFailure::Transport {
        url: "agency/session/push".to_owned(),
        why: "the stand-in says nothing".to_owned(),
      })
    })
  }

  fn place_file<'a>(
    &'a self,
    _session: &'a str,
    path: &'a str,
    usage: FileUse,
  ) -> BoxFuture<'a, Answer<Result<String, String>>> {
    self.places_asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);

    let placed = self.node.lock().unwrap().placed(path, usage);

    Box::pin(async move { placed })
  }

  fn fetch_file<'a>(
    &'a self,
    _session: &'a str,
    path: &'a str,
  ) -> BoxFuture<'a, Answer<Result<String, String>>> {
    let read = match &*self.node.lock().unwrap() {
      Node::At(folder) | Node::ReadDown(folder) => {
        std::fs::read_to_string(Node::holds(folder, path)).map_err(|why| why.to_string())
      }
      _ => Err("nothing comes back".to_owned()),
    };

    Box::pin(async move { Ok(read) })
  }

  fn unread<'a>(&'a self, session: &'a str) -> BoxFuture<'a, Answer<Vec<i64>>> {
    self.unread_asks.lock().unwrap().push(session.to_owned());

    let unread = self.unread_words.lock().unwrap().clone();
    let hangs = self.unread_hangs.load(std::sync::atomic::Ordering::SeqCst);

    Box::pin(async move {
      if hangs {
        std::future::pending::<()>().await;
      }

      unread.ok_or(PortFailure::Transport {
        url: "agency/session/unread".to_owned(),
        why: "the stand-in says nothing".to_owned(),
      })
    })
  }

  fn add_supervisor<'a>(
    &'a self,
    added: &'a NewSupervisor,
  ) -> BoxFuture<'a, Answer<Result<Value, FieldRefusal>>> {
    self.added_rows.lock().unwrap().push(added.clone());

    if let Some(refusal) = self.refusing.lock().unwrap().clone() {
      return Box::pin(async move { Ok(Err(refusal)) });
    }

    let mut row = serde_json::Map::<String, Value>::new();

    row.insert("promptShape".to_owned(), serde_json::json!("pieces"));
    row.insert("seeded".to_owned(), serde_json::json!(false));
    row.insert("windowSeconds".to_owned(), serde_json::json!(180));

    if let Some(account) = added.owner_account {
      row.insert("ownerAccount".to_owned(), serde_json::json!(account));
    }

    self.agents.lock().unwrap().push(Agent {
      name: added.name.clone(),
      label: Some(added.label.clone()),
      awake: true,
      brain_folder: None,
      row,
    });

    let answer = serde_json::json!({ "supervisor": { "name": added.name }, "brain": "made" });

    Box::pin(async move { Ok(Ok(answer)) })
  }

  fn remove_supervisor<'a>(&'a self, name: &'a str, removal: &'a Removal) -> BoxFuture<'a, Answer<()>> {
    if let Some(code) = self.removal_refused.lock().unwrap().clone() {
      return Box::pin(async move {
        Err(PortFailure::Answered {
          url: "agency/supervisors".to_owned(),
          status: 409,
          answer: Some(WireError {
            code,
            error: "refused".to_owned(),
          }),
        })
      });
    }

    self.removals.lock().unwrap().push((name.to_owned(), removal.clone()));

    let mut held = self.agents.lock().unwrap();

    if let Some(at) = held.iter().position(|one| one.name == name) {
      held.remove(at);
    }

    Box::pin(async { Ok(()) })
  }

  fn reset_supervisor<'a>(&'a self, name: &'a str, reset: &'a Value) -> BoxFuture<'a, Answer<Value>> {
    self.resets.lock().unwrap().push((name.to_owned(), reset.clone()));

    let answer = serde_json::json!({ "agent": name, "rows": [] });

    Box::pin(async move { Ok(answer) })
  }
}
