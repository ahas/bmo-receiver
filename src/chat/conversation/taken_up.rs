//! The rounds a stopped process left working, stood up again under their own names as the service starts and
//! followed on the runs they name (docs/bmo-window.md, 「Quiet instruction」).

use super::kept::Kept;
use super::quiet::Stood;
use super::*;

// The words a record names, as their rooms keep them, and whether any of them no longer reads.
#[derive(Default)]
struct KeptWords {
  words: Vec<Inbound>,
  lost: bool,
}

// What the roads answer, where they do in time: asked before the routes open, which no silent service may hold.
async fn in_time<T>(within: Duration, asked: impl Future<Output = Result<T, String>>) -> Result<T, String> {
  tokio::time::timeout(within, asked)
    .await
    .unwrap_or_else(|_| Err("no answer in time".to_owned()))
}

impl Conversations {
  /// The round `kept` records stood up in its room again, its send's run `going` on; whether it was taken up.
  /// Everything its sends are judged by stands on return, and the rest of the round runs on a task of its own.
  pub async fn take_up(&self, kept: Kept, going: GoingRun) -> bool {
    let Some(lock) = self.0.round.try_take("a round taken up") else { return false };
    let chat_id = kept.chat_id;
    let round = kept.round.clone();
    let own: Vec<(i64, i64)> = kept.own_messages.iter().map(|message_id| (chat_id, *message_id)).collect();
    let road = Some(kept.via.as_str()).filter(|road| !road.is_empty());
    let own = self.kept_words(&own, road).await;
    let pushed = self.kept_words(&kept.pushed_messages, None).await;
    let answering = self.answering_again(&kept, &own, &pushed).await;

    self.stand_kept(&kept, &going, &own.words, &pushed.words).await;
    self.stand_elsewhere(chat_id, &pushed.words).await;
    self.consume(chat_id, &own.words).await;

    println!(
      "chat {chat_id}: round {round} of {} is taken up, following run {} of session {}",
      self.lane(),
      going.run,
      going.session
    );

    let consumed = self.state().active.get(&chat_id).and_then(|conv| conv.held.last_consumed_id);
    let held = Held {
      session: Some(going.session.clone()),
      last_consumed_id: consumed,
      ..self.held_session(chat_id).await
    };
    let asking = Asking {
      chat_id,
      session: going.session.clone(),
      prompt: String::new(),
      via: Some(kept.via.clone()).filter(|road| !road.is_empty()),
      answers: kept.own_messages.clone(),
      began: kept.asked,
      context: vec![],
      standing: false,
      once: false,
      handoff: false,
      going: Some(going),
    };
    let this = self.clone();
    let seeing = async move {
      // The room is shown as the round's speaker; a round already going goes on without one.
      if let Err(why) = this.speaker_in(chat_id).await {
        eprintln!("chat {chat_id}: {why}; the round taken up goes on with no speaker");
      }

      if kept.carry_quietly {
        let _lock = lock;
        let _answering = answering;
        let stood = Stood {
          opened: true,
          in_flight: false,
          said: false,
          working: None,
          carried: None,
        };
        let mark = QuietMark::new(this.clone(), chat_id, round.clone(), stood);

        // The reply of a quiet round is dropped, and its failure settles what it took.
        if let Err(why) = this.see_quiet_through(&asking, &held, round, mark).await {
          eprintln!("chat {chat_id}: the quiet round taken up failed: {}", why.said());
        }

        return;
      }

      let shown = Shown {
        read: kept.own_messages.clone(),
        messages: own.words.len(),
        instructions: kept.own_rows.len(),
      };
      let record = Record {
        settling: kept.own_rows,
        took: own.words.clone(),
        read_before: kept.read_before,
      };
      let carriage = Carriage {
        batch: own.words,
        // None yet, so every road the round holds is read again for its answer's.
        roads: vec![],
        held,
        began: kept.began,
        asking,
        follower: Follower::new(&this, chat_id),
        answering,
        told: None,
        briefed: None,
        asked_news: false,
      };

      this.see_through(chat_id, round, shown, record, Some(carriage), lock).await;
    };
    let mut state = self.state();
    let pumping = tokio::spawn(Box::pin(seeing));

    state.pumps.entry(chat_id).or_default().push(pumping.abort_handle());

    true
  }

  // `answered_on` is the road the round answers the named words on; without one each room's holding road stands.
  async fn kept_words(&self, named: &[(i64, i64)], answered_on: Option<&str>) -> KeptWords {
    let receiver = &self.0.receiver;
    let mut kept = KeptWords::default();

    for &(room, message_id) in named {
      let road = match answered_on {
        Some(road) => road.to_owned(),
        None => {
          let holding = receiver.roads().room_road(room);

          in_time(receiver.answer_within(), holding)
            .await
            .unwrap_or_else(|why| {
              eprintln!("chat {room}: the road of a kept word was not read: {why}");
              kept.lost = true;
              None
            })
            .unwrap_or_default()
        }
      };

      match rows::message(receiver.db(), room, message_id, &road).await {
        Ok(Some(message)) => kept.words.push(Inbound {
          via_reader: Some(false),
          agents_own: None,
          ..message
        }),
        Ok(None) => kept.lost = true,
        Err(why) => {
          eprintln!("chat {room}: message {message_id} of a kept round was not read: {}", why.detail);
          kept.lost = true;
        }
      }
    }

    kept
  }

  // Whose words the round holds, written again from the record its messages and rows stand in; a message that no
  // longer reads makes it nobody's own. A quiet round nothing was pushed into had none written.
  async fn answering_again(&self, kept: &Kept, own: &KeptWords, pushed: &KeptWords) -> AnsweringRound {
    if kept.carry_quietly && kept.pushed_messages.is_empty() && kept.pushed_rows.is_empty() {
      return AnsweringRound(self.clone());
    }

    let words: Vec<Inbound> = own.words.iter().chain(&pushed.words).cloned().collect();
    let rows: Vec<i64> = kept.own_rows.iter().chain(&kept.pushed_rows).copied().collect();
    let lines = self.lines_of_any(&words).await;
    let brought = crate::chat::instructions::brought(self.0.receiver.db(), kept.chat_id, &rows).await;
    let mut answering = Answering::of(kept.chat_id)
      .holding(lines.peoples.iter().copied())
      .holding(brought.peoples);

    if lines.brought_in || brought.brought_in {
      answering = answering.brought_in();
    }

    if lines.unattributed || brought.unattributed || own.lost || pushed.lost {
      answering = answering.unattributed();
    }

    self.begin_answering(answering, lines.messages)
  }

  // The round's own conversation as it stood: the round in it, what it was handed and pushed, and what it said.
  async fn stand_kept(&self, kept: &Kept, going: &GoingRun, own: &[Inbound], pushed: &[Inbound]) {
    let chat_id = kept.chat_id;
    let db = self.0.receiver.db();
    let lines = rows::lines_of_round(db, &kept.round).await.unwrap_or_else(|why| {
      eprintln!("chat {chat_id}: what round {} said was not read: {}", kept.round, why.detail);

      vec![]
    });
    let said = !lines.is_empty();
    let here: Vec<_> = lines.into_iter().filter(|line| line.chat_id == chat_id).collect();
    let asked_at = match here.is_empty() && !own.is_empty() {
      true => crate::chat::live::asked_at(db, own).await,
      false => None,
    };
    let unbriefed: Vec<Sent> = here
      .into_iter()
      .filter(|line| kept.briefed.is_none_or(|covered| line.message_id > covered))
      .filter(|line| !kept.read.contains(&line.message_id))
      .map(|line| Sent {
        message_id: Some(line.message_id),
        text: line.text,
        held: false,
        unattached: None,
      })
      .collect();
    let mut carried = Carried::open(true, kept.roads.clone())
      .holding(kept.own_rows.clone())
      .marks(kept.own_messages.clone())
      .quiet(kept.quiet);

    carried.settling = kept.pushed_rows.clone();
    carried.unread.entered(pushed);
    carried.shown = pushed.to_vec();
    carried.session = Some(going.session.clone());
    carried.kept = Some(Kept {
      session: Some(going.session.clone()),
      run: Some(going.run.clone()),
      mark: going.mark,
      ..kept.clone()
    });

    let standing = self.held_session(chat_id).await;
    // A quiet round's record carries no mark of its own, so the room's stands.
    let held = Held {
      last_consumed_id: kept.read_before.or(standing.last_consumed_id),
      ..standing
    };
    let window = self.window_ms().await;
    let mut state = self.state();
    let conv = state
      .active
      .entry(chat_id)
      .or_insert_with(|| Conv::new(chat_id, kept.room, held.clone()));

    conv.room = kept.room;
    conv.held = held;
    conv.first_call = false;
    conv.given_back = kept.given_back;
    conv.asked_at = asked_at;
    conv.in_flight = !kept.carry_quietly;
    conv.quiet = kept.carry_quietly.then(|| kept.round.clone());
    conv.working = Some(Working {
      round: kept.round.clone(),
      began: kept.began,
      via: kept.via.clone(),
      notice: kept.notice,
    });
    conv.seen.extend(kept.own_messages.iter().copied());
    conv
      .seen
      .extend(pushed.iter().filter(|word| word.chat_id == chat_id).map(|word| word.message_id));
    conv.said = said;
    conv.unbriefed = unbriefed;
    conv.took = Took {
      words: own.to_vec(),
      rows: kept.own_rows.clone(),
    };
    conv.carried = Some(carried);
    self.set_deadline(conv, chat_id, window);
  }

  // A conversation for every other room whose words were pushed into the round, so their read marks move as it ends
  // and words it gives back have somewhere to wait.
  async fn stand_elsewhere(&self, working: i64, pushed: &[Inbound]) {
    let rooms: HashSet<i64> =
      pushed.iter().map(|word| word.chat_id).filter(|room| *room != working).collect();

    for room in rooms {
      let receiver = &self.0.receiver;
      let asked = receiver.roads().room_facts(room);
      // What a word of a room that cannot be read is held with: the room taken as sealed.
      let facts = in_time(receiver.answer_within(), asked).await.unwrap_or_else(|why| {
        eprintln!("chat {room}: the room's facts were not read: {why}");

        Room {
          sealed: true,
          ..Room::default()
        }
      });
      let held = self.held_session(room).await;
      let window = self.window_ms().await;
      let mut state = self.state();
      let conv = state.active.entry(room).or_insert_with(|| Conv::new(room, facts, held));

      conv
        .seen
        .extend(pushed.iter().filter(|word| word.chat_id == room).map(|word| word.message_id));
      self.set_deadline(conv, room, window);
    }
  }
}
