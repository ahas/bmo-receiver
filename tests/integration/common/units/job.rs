//! The stand-in for the job unit.

use super::*;

/// bmo-job: the questions of its jobs that wait in a room and every answer it was asked to settle.
pub struct StandInJob {
  pub open: Mutex<BTreeMap<i64, Vec<OpenQuestion>>>,
  pub settled: Mutex<Vec<Chosen>>,
  pub talked: Mutex<Vec<Talked>>,
  pub talk_refusal: Mutex<Option<String>>,
  pub moved: Mutex<Vec<Moved>>,
  pub items: Mutex<Vec<Item>>,
  // Whether its items go unread, as a job service that is down.
  pub items_down: Mutex<bool>,
}

impl StandInJob {
  pub fn new() -> Self {
    StandInJob {
      open: Mutex::default(),
      settled: Mutex::default(),
      talked: Mutex::default(),
      talk_refusal: Mutex::default(),
      moved: Mutex::default(),
      items: Mutex::default(),
      items_down: Mutex::default(),
    }
  }

  pub fn asking(&self, chat_id: i64, question: OpenQuestion) {
    self.open.lock().unwrap().insert(chat_id, [question].to_vec());
  }

  pub fn settled(&self) -> Vec<Chosen> {
    self.settled.lock().unwrap().clone()
  }

  /// Every later talk refused with the code given, as bmo-job refuses one; none written.
  pub fn refusing_talk(&self, code: &str) {
    *self.talk_refusal.lock().unwrap() = Some(code.to_owned());
  }

  pub fn talked(&self) -> Vec<Talked> {
    self.talked.lock().unwrap().clone()
  }

  pub fn moved(&self) -> Vec<Moved> {
    self.moved.lock().unwrap().clone()
  }
}

impl Job for StandInJob {
  fn open_questions(&self, chat_id: i64) -> BoxFuture<'_, Answer<Vec<OpenQuestion>>> {
    let open = self.open.lock().unwrap().get(&chat_id).cloned().unwrap_or_default();

    Box::pin(async move { Ok(open) })
  }

  fn settle<'a>(&'a self, chosen: &'a Chosen) -> BoxFuture<'a, Answer<()>> {
    self.settled.lock().unwrap().push(chosen.clone());

    Box::pin(async move { Ok(()) })
  }

  fn talk<'a>(&'a self, talked: &'a Talked) -> BoxFuture<'a, Answer<()>> {
    if let Some(code) = self.talk_refusal.lock().unwrap().clone() {
      return Box::pin(async move {
        Err(PortFailure::Answered {
          url: "http://job.test/question-talk".into(),
          status: 409,
          answer: Some(WireError {
            code,
            error: "The question refused the talk.".into(),
          }),
        })
      });
    }

    self.talked.lock().unwrap().push(talked.clone());

    Box::pin(async move { Ok(()) })
  }

  fn items<'a>(&'a self, ask: &'a ItemsAsk) -> BoxFuture<'a, Answer<Vec<Item>>> {
    if *self.items_down.lock().unwrap() {
      return Box::pin(async move {
        Err(PortFailure::Answered {
          url: "http://job.test/items".into(),
          status: 500,
          answer: None,
        })
      });
    }

    let (key, value) = ask.label.split_once('=').unwrap_or((&ask.label, ""));
    let mut items = self.items.lock().unwrap().clone();

    items.retain(|item| {
      item.labels.get(key).is_some_and(|held| held == value)
        && (ask.states.is_empty() || ask.states.contains(&item.state.as_str()))
        && (ask.ids.is_empty() || ask.ids.contains(&item.id))
    });

    Box::pin(async move { Ok(items) })
  }

  fn item(&self, id: i64) -> BoxFuture<'_, Answer<Option<Item>>> {
    if *self.items_down.lock().unwrap() {
      return Box::pin(async move {
        Err(PortFailure::Answered {
          url: "http://job.test/items".into(),
          status: 500,
          answer: None,
        })
      });
    }

    let item = self.items.lock().unwrap().iter().find(|item| item.id == id).cloned();

    Box::pin(async move { Ok(item) })
  }

  fn queue_moved<'a>(&'a self, moved: Option<&'a str>) -> BoxFuture<'a, Answer<()>> {
    self.moved.lock().unwrap().push(Moved {
      detail: moved.map(str::to_owned),
    });

    Box::pin(async move { Ok(()) })
  }
}
