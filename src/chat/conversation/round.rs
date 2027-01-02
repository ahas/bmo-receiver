//! One round of a room: carried, settled, and failed where it fails.

use super::*;
use crate::chat::{output_language, room_brief, talk_lane, talk_pause};
use crate::receiver::rows;
use receiver_codes::FixedLine;

// A line a room is owed over a round that made no answer, and the words the round took.
pub(super) struct Unmade {
  line: FixedLine,
  words: Vec<Inbound>,
}

// What a round carries from its send on: what it took, the session it goes on and what its send was asked with.
pub(super) struct Carriage {
  pub batch: Vec<Inbound>,
  pub roads: Vec<String>,
  pub held: Held,
  pub began: i64,
  pub asking: Asking,
  pub follower: Follower,
  // Whose words the round holds, written down until it ends.
  pub answering: AnsweringRound,
  pub told: Option<output_language::Told>,
  pub briefed: Option<room_brief::Told>,
  // Whether the round's own instructions carried the pause's line.
  pub asked_news: bool,
}

impl Conversations {
  // The words of a round that failed for anything but a stop left unread (docs/messages.md, 「Read marker」): the
  // read mark back where it stood before the round, and the words it took, with those that came in while it
  // worked, kept for the room's next conversation. A failure the agency answered is counted on them, and words
  // whose count reaches the policy's `failure_limit` go with the round as read; one where the agency was
  // unreachable counts nothing.
  // What is answered is the line its room is owed and the words it is about: at the first counted failure that
  // the round said nothing before, and at the limit.
  pub(super) fn leave_unread(&self, chat_id: i64, record: &Record, counted: bool) -> Option<Unmade> {
    let mut state = self.state();
    let conv = state.active.get_mut(&chat_id)?;
    let times = conv.given_back + i64::from(counted);
    let given_up = times >= CHAT_ROUND.instructions.failure_limit;
    let line = match (counted && !conv.said, times) {
      (true, _) if given_up => Some(FixedLine::AnswerGivenUp),
      (true, 1) => Some(FixedLine::AnswerFailed),
      _ => None,
    };
    let unmade = line.map(|line| Unmade {
      line,
      words: record.took.clone(),
    });

    // What the round took is kept or let go here, and waits nowhere else.
    conv.took = Took::default();

    if given_up {
      let held: Vec<i64> = record.took.iter().map(|message| message.message_id).collect();

      unanswered(chat_id, &held, &format!("its round failed {times} times, so they go with it as read"));
      drop(state);
      // Its lock is taken again below: the floor is read with none held.
      self.keep_held(chat_id);

      let mut state = self.state();
      let Some(conv) = state.active.get_mut(&chat_id) else { return unmade };

      // Words that came in while the doomed round worked never stood in a round of their own: they wait for the
      // room's next one, at a count below the limit so the next failure does not let them go unread with it.
      let mut kept: HashSet<i64> = held.into_iter().collect();
      let waiting: Vec<Inbound> =
        conv.buffer.drain(..).filter(|message| kept.insert(message.message_id)).collect();

      if !waiting.is_empty() {
        let room = conv.room;
        let named: Vec<i64> = waiting.iter().map(|message| message.message_id).collect();

        state.given_back.insert(
          chat_id,
          GivenBack {
            words: waiting,
            room,
            times: CHAT_ROUND.instructions.failure_limit - 1,
          },
        );
        left_waiting(chat_id, &named, "the round that held them failed to its limit");
      }

      return unmade;
    }

    let mut kept = HashSet::new();
    let words: Vec<Inbound> = record
      .took
      .iter()
      .cloned()
      .chain(conv.buffer.drain(..))
      .filter(|message| kept.insert(message.message_id))
      .collect();

    if words.is_empty() {
      return unmade;
    }

    conv.held.last_consumed_id = record.read_before;

    let room = conv.room;
    let named: Vec<i64> = words.iter().map(|message| message.message_id).collect();

    state.given_back.insert(chat_id, GivenBack { words, room, times });
    left_waiting(chat_id, &named, "its round failed");

    unmade
  }

  // The fixed line telling a room no answer was made, where a person's words were among those the round took and
  // a service speaks there with an account of its own.
  pub(super) async fn say_unmade(&self, chat_id: i64, unmade: Unmade) {
    let receiver = &self.0.receiver;
    let agents = match rows::agent_message_ids(receiver.db(), chat_id, &unmade.words).await {
      Ok(agents) => agents,
      Err(why) => {
        eprintln!("chat {chat_id}: whose words a failed round took was not read: {}", why.detail);

        return;
      }
    };

    if unmade.words.iter().all(|word| agents.contains(&word.message_id)) {
      return;
    }

    match crate::roads::added::speechless(receiver.roads(), chat_id).await {
      Ok(false) => {
        if let Err(why) = receiver.speech().say_line(chat_id, &unmade.line).await {
          eprintln!("chat {chat_id}: the line saying no answer was made was not said: {why}");
        }
      }
      Ok(true) => {}
      Err(why) => eprintln!("chat {chat_id}: whether the room can be spoken in was not read: {why}"),
    }
  }

  // A round's failure read as a cut where the agency's going away or the rest explains it (docs/bmo-window.md,
  // 「Quiet instruction」): the agency answering nothing, holding no record or no end of the round, or cutting it
  // with no end it kept is a cut by the agency, and a failure the agency answered while the rest closes the agent's
  // road is a cut by the rest. Neither counts, and the round is continued rather than ordered.
  pub(super) async fn cut_or(
    &self,
    chat_id: i64,
    round: &str,
    ended: Result<(), Failure>,
  ) -> Result<(), Failure> {
    // Forgotten however the round ended, so no later round reads the mark.
    self.0.receiver.talk_pauses().take(round);

    // A round of a room left is stopped whatever it failed with, and is neither continued nor cut.
    if self.leaving(chat_id) {
      return self.ended_in(chat_id, ended);
    }

    match ended {
      Err(Failure::Transport(why)) => Err(Failure::Cut {
        by: CutBy::Agency,
        why,
      }),
      Err(failure) if failure.counted() && self.road_rests().await => Err(Failure::Cut {
        by: CutBy::Rest,
        why: failure.reason(),
      }),
      other => other,
    }
  }

  // A round that failed, wherever in it the failure came from: it ends the conversation the way a failed run
  // does, a stop with nothing of the failure road, a cut with its continuation, any other with its order.
  pub(super) async fn fail_round(&self, chat_id: i64, failure: Failure) {
    self.shown_typing(chat_id, false).await;

    let message = {
      let mut state = self.state();
      let conv = state.active.get_mut(&chat_id);

      match conv {
        Some(conv) => {
          conv.in_flight = false;
          conv.took = Took::default();
          conv.held.last_consumed_id
        }
        None => None,
      }
    };

    self.close(chat_id).await;

    let stopped = matches!(failure, Failure::Stopped);
    let said = failure.reason();
    let mut ended = json!({
      "type": if stopped { "run-stopped" } else { "run-failed" },
      "chatId": chat_id,
      "messageId": message,
      "detail": said,
    });

    // A cut round ends as cut, naming what cut it, never as broken or as finished. One a closed road cut
    // with no words waiting on it was asked by nobody, so the room is shown nothing.
    if let Failure::Cut { by, .. } = &failure {
      let unasked = matches!(by, CutBy::Rest | CutBy::Road)
        && self.state().given_back.get(&chat_id).is_none_or(|back| back.words.is_empty());

      if unasked {
        ended["type"] = json!("skipped");
      } else {
        ended["type"] = json!("run-cut");
        ended["cut"] = json!(by.word());
      }
    }

    self.publish(ended);

    self.0.health.failed(&self.0.receiver, self.agent(), chat_id, &failure).await;
  }

  // The road this round's answer goes back on, as the roads its words came in on and its instructions were asked
  // on choose it.
  async fn road_of(&self, chat_id: i64, batch: &[Inbound], roads: &[String]) -> Result<String, Failure> {
    let came: Vec<&str> = batch.iter().map(|message| message.via.as_str()).collect();
    let asked: Vec<&str> = roads.iter().map(String::as_str).collect();

    Ok(
      self
        .0
        .receiver
        .roads()
        .round_road(chat_id, &came, &asked)
        .await
        .map_err(Failure::Failed)?
        .map(|road| road.key().to_owned())
        .unwrap_or_default(),
    )
  }

  // The read position moves to the newest message the round carries.
  pub(super) async fn consume(&self, chat_id: i64, batch: &[Inbound]) {
    if batch.is_empty() {
      return;
    }

    let db = self.0.receiver.db();
    let mut consumed = self.state().active.get(&chat_id).and_then(|conv| conv.held.last_consumed_id);

    for message in batch {
      let earlier = match consumed {
        None => false,
        Some(consumed) => stands_at_or_before(db, chat_id, message.message_id, consumed).await,
      };

      if !earlier {
        consumed = Some(message.message_id);
      }
    }

    if let Some(conv) = self.state().active.get_mut(&chat_id) {
      conv.held.last_consumed_id = consumed;
    }
  }

  // Whether every instruction this round carries is an agent-only notice: a record the agent reads and no room
  // hears. A round of such rows alone sends no message (docs/bmo-window.md, 「Quiet instruction」).
  async fn agent_only_round(receiver: &Receiver, ids: &[i64]) -> bool {
    if ids.is_empty() {
      return false;
    }

    for id in ids {
      let row = match one(
        receiver.db(),
        r#"SELECT "agent_only" FROM "instructions" WHERE "id" = $1"#,
        vec![(*id).into()],
      )
      .await
      {
        Ok(Some(row)) => row,
        _ => return false,
      };

      if !row.try_get::<bool>("", "agent_only").unwrap_or(false) {
        return false;
      }
    }

    true
  }

  // One round, from what is waiting to whatever it ends in.
  pub(super) async fn round(&self, chat_id: i64, round: &str, record: &mut Record) -> Result<(), Failure> {
    let receiver = self.receiver();

    // The round begins here: every judgement the gate writes of it comes after.
    let began = now_ms();

    // The rows waiting to ride this room's next round go in now, before the round takes what it carries.
    let talking = self.live_room().is_some();

    // A row riding the room's next round is the working lane's, never a talk's.
    if !talking {
      self.0.hooks.riders(self.agent(), chat_id).await;
    }

    let taken = {
      let mut state = self.state();
      let Some(conv) = state.active.get_mut(&chat_id) else {
        return Ok(());
      };
      let batch = std::mem::take(&mut conv.buffer);

      let roads = std::mem::take(&mut conv.instruction_roads);

      let asks = !batch.is_empty() && conv.asked_at.is_none();
      let instructions = std::mem::take(&mut conv.instructions);
      let ids = std::mem::take(&mut conv.instruction_ids);

      conv.instruction_events.clear();
      conv.urgent = false;
      record.settling.extend(ids.iter().copied());
      record.took = batch.clone();
      conv.took = Took {
        words: batch.clone(),
        rows: ids.clone(),
      };
      record.read_before = conv.held.last_consumed_id;

      (batch, roads, instructions, ids, conv.first_call, conv.held.clone(), asks)
    };
    let (batch, roads, instructions, ids, first_call, mut held, asks) = taken;

    // How long the answer took is counted from the end of what was asked, which only the record says.
    if asks {
      let asked = crate::chat::live::asked_at(receiver.db(), &batch).await;

      if let Some(conv) = self.state().active.get_mut(&chat_id) {
        conv.asked_at = conv.asked_at.or(asked);
      }
    }
    let lines = self.lines_of(chat_id, &batch).await;

    // The round this supervisor carries now, written down for whoever asks whose account its verbs act as
    // (docs/api.md, 「Supervisors」). A word brought in from another room, a line kept under another agent's name
    // and a word the record gives no sender to are each said here once for the whole round, whether they came with
    // the round or into its working send.
    let mut answering = Answering::of(chat_id).holding(lines.peoples.iter().copied());

    let brought = crate::chat::instructions::brought(receiver.db(), chat_id, &ids).await;

    answering = answering.holding(brought.peoples);

    if lines.brought_in || brought.brought_in {
      answering = answering.brought_in();
    }

    if lines.unattributed || brought.unattributed {
      answering = answering.unattributed();
    }

    let answering = self.begin_answering(answering, lines.messages);
    let via = self.road_of(chat_id, &batch, &roads).await?;

    // The note of this room as it stands is kept on the messages the round judges, for the console's record. No
    // round writes a note or waits on one: notes are written by sends of their own (docs/instruction.md, 「The
    // situation note」).
    if !batch.is_empty() && !talking && receiver.situation_updates() {
      self.note_judged(chat_id, &batch).await;
    }

    let agents = rows::agent_message_ids(receiver.db(), chat_id, &batch).await.unwrap_or_default();
    let notice = !talking
      && !instructions.is_empty()
      && !crate::chat::briefing::somebody_spoke(&batch, &agents)
      && self.own_account_room().await == Some(chat_id);
    let whole = notice
      && crate::chat::briefing::speaks(&receiver, self.agent()).await
      && crate::chat::briefing::reads_whole(&receiver, self.agent())
        .await
        .map_err(|why| Failure::Failed(why.detail))?;
    let pending: HashSet<i64> = self.pending(chat_id).into_iter().collect();
    let composed = prompt::compose(
      &receiver,
      &Round {
        agent: self.agent(),
        lane: self.lane(),
        chat_id,
        batch: &batch,
        instructions: &instructions,
        instruction_ids: &ids,
        first_call,
        session: held.session.as_deref(),
        pending: &pending,
        whole,
      },
    )
    .await
    .map_err(|why| Failure::Failed(why.detail))?;
    let prompt = composed.prompt.clone();

    if let Some(conv) = self.state().active.get_mut(&chat_id) {
      conv.first_call = false;
    }

    self.consume(chat_id, &batch).await;
    held.last_consumed_id = self.state().active.get(&chat_id).and_then(|conv| conv.held.last_consumed_id);

    let follower = Follower::new(self, chat_id);

    // What comes while a talk's session is opened goes into its first send, under the one turn line it has.
    if talking
      && instructions.contains(&CHAT_ROUND.live_lane.opening)
      && receiver.talk_lanes().gathers(chat_id, self.agent())
    {
      follower.gathering(&prompt);
    }

    follower.heard(composed.elsewhere.clone());
    follower.worked(composed.work.clone());

    let quiet = batch.is_empty() && Self::agent_only_round(&receiver, &record.settling).await;

    // The round's own send hands the session its batch and the messages carried in as past conversation: each is
    // owed a read mark once the program is confirmed to have taken them (docs/messages.md, 「Read counts」).
    let mut marks: Vec<i64> = batch.iter().map(|message| message.message_id).collect();

    marks.extend(composed.archived.iter().copied());

    self.carry_round(
      chat_id,
      Carried::open(true, roads.clone()).holding(ids.clone()).marks(marks).quiet(quiet),
    );

    // The round stands for its own sends to read: its name, the moment it began, the road it answers on, and
    // whether it is a notice round.
    if let Some(conv) = self.state().active.get_mut(&chat_id) {
      conv.working = Some(Working {
        round: round.to_owned(),
        began,
        via: via.clone(),
        notice,
      });
    }

    let started = now_ms();
    let asking = Asking {
      chat_id,
      session: held.session.clone().unwrap_or_default(),
      prompt: prompt.clone(),
      via: match via.as_str() {
        "" => None,
        road => Some(road.to_owned()),
      },
      answers: batch.iter().map(|message| message.message_id).collect(),
      began: started,
      context: composed.context.clone(),
      standing: false,
      once: false,
      handoff: false,
      going: None,
    };

    self.record_round(chat_id, &asking, false, record.read_before).await;

    let asked_news = instructions.contains(&CHAT_ROUND.live_lane.pause);
    let carriage = Carriage {
      batch,
      roads,
      held,
      began,
      asking,
      follower,
      answering,
      told: composed.told,
      briefed: composed.briefed,
      asked_news,
    };

    self.see_answered(chat_id, round, record, carriage).await
  }

  // A round's send carried, unless the agent has left the room already, and the last ask to stop it waited for. A
  // send a talk asked to stop is cut by the talk whatever it failed with.
  async fn carried_unless_left(
    &self,
    chat_id: i64,
    round: &str,
    follower: &Follower,
    send: impl Future<Output = Result<Reply, Failure>>,
  ) -> (Result<Reply, Failure>, Option<Carried>) {
    let asked = match follower.leaving() {
      true => Err(Failure::Stopped),
      false => send.await,
    };
    let asked = self.ended_in(chat_id, asked);
    let carried = follower.finish();

    self.stop_answered(chat_id).await;

    // Read once the ask is answered: a refused one takes its mark back.
    let talked = !self.leaving(chat_id) && self.0.receiver.talk_pauses().asked(round);
    let asked = asked.map_err(|why| match talked {
      true => Failure::Cut {
        by: CutBy::Talk,
        why: "a live talk began".to_owned(),
      },
      false => why,
    });

    (asked, carried)
  }

  // A round of the room answered with `text`, holding the words of the room it `took` and had `pushed` into it: a
  // talk's session is told of the talk, the talk can answer again, and a language the text names is the talk's.
  async fn talk_answered(&self, chat_id: i64, took: &[Inbound], pushed: &[Inbound], text: &str) {
    let receiver = self.receiver();

    if self.live_room().is_some() {
      receiver.talk_lanes().told(chat_id, self.agent());
      crate::group_talk::told(&receiver, chat_id, self.agent()).await;
    }

    if self.answers_talk(chat_id) {
      receiver
        .talk_lanes()
        .answered(chat_id, self.agent(), !took.is_empty() || !pushed.is_empty());
      talk_lane::told_unable(&receiver, chat_id);

      if let Some(code) = talk_pause::language_named(text) {
        talk_lane::speaks(&receiver, chat_id, self.agent(), code).await;
      }
    }
  }

  // The round from its carry to whatever it ends in.
  pub(super) async fn see_answered(
    &self,
    chat_id: i64,
    round: &str,
    record: &mut Record,
    carriage: Carriage,
  ) -> Result<(), Failure> {
    let Carriage {
      mut batch,
      roads,
      mut held,
      began,
      asking,
      follower,
      answering,
      told,
      briefed,
      asked_news,
    } = carriage;
    let _answering = answering;
    let receiver = self.receiver();
    let talking = self.live_room().is_some();
    let started = asking.began;

    let mut log = crate::chat::round_log::Log::new(&receiver, round, chat_id, self.agent());

    let voiced = self.voiced_in_talk(chat_id);
    let send = self.0.carrying.carry(&asking, &held, &follower);
    let (asked, carried) = self.carried_unless_left(chat_id, round, &follower, send).await;

    if self.answers_talk(chat_id) {
      let pushed = carried
        .as_ref()
        .is_some_and(|carried| carried.shown.iter().any(|word| word.chat_id == chat_id));
      // A talk's stop gives the words back, where a person's leaves them with no answer to come.
      let left = asked.as_ref().is_err_and(|why| !matches!(why, Failure::Stopped));
      let given_back = left && (pushed || !record.took.is_empty());

      self.thought(chat_id, given_back);

      let text = asked.as_ref().ok().map(|reply| crate::form::strip_prompt_scaffolding(&reply.text));
      let pause = &CHAT_ROUND.live_lane.pause;
      let asked_news =
        asked_news || carried.as_ref().is_some_and(|carried| carried.pushed_instructions.contains(pause));

      let heard = pushed || !record.took.is_empty();

      self.told_in_talk(chat_id, text.as_deref(), asked_news, heard, voiced);
    }

    let mut pushed: Vec<Inbound> = vec![];
    let mut read_elsewhere = false;

    // The instructions the round took while it worked are the round's as much as those it froze, so the road the
    // answer goes back on reads the grown set. The room's messages it took are the round's own, shown to it as they
    // came.
    if let Some(carried) = carried {
      record.settling.extend(carried.settling.iter().copied());

      if carried.roads.len() > roads.len() {
        let via = self.road_of(chat_id, &batch, &carried.roads).await?;

        if let Some(conv) = self.state().active.get_mut(&chat_id)
          && let Some(working) = conv.working.as_mut()
        {
          working.via = via;
        }
      }

      pushed = carried.into_shown();
    }

    // A round whose run failed showed nothing: what was pushed into it goes back to wait, and the round log keeps
    // the round's row with why the run failed.
    if let Err(failure) = &asked {
      self.give_back_words(chat_id, std::mem::take(&mut pushed));

      // Until the failure is settled the round's words wait again, so a stall on the way there loses none.
      if !matches!(failure, Failure::Stopped)
        && let Some(conv) = self.state().active.get_mut(&chat_id)
      {
        conv.took = Took {
          words: record.took.clone(),
          rows: record.settling.clone(),
        };
      }

      let why = failure.said();

      log
        .round(
          crate::chat::round_log::Kind::Round,
          crate::chat::round_log::MESSAGE,
          None,
          crate::chat::round_log::Answered::Failed,
          Some(&why),
          now_ms() - started,
        )
        .await;
    }

    let reply = asked?;

    self.talk_answered(chat_id, &record.took, &pushed, &reply.text).await;

    // The session answered what the round took, whether or not it was ever seen to take it.
    if let Some(conv) = self.state().active.get_mut(&chat_id) {
      conv.took = Took::default();
    }

    let stripped = crate::form::strip_prompt_scaffolding(&reply.text);
    let ratio = reply.context_ratio();
    let fold_at = reply.fold_ratio;
    let folds_itself = reply.folds_itself;

    self.0.noting.note(&receiver, self.lane(), &held, &reply, now_ms() - started).await;
    held.context_tokens = reply.context_tokens.or(held.context_tokens);
    held.session = reply.session.clone().or(held.session);
    held.replaced = reply.replaced.clone();

    if let Some(told) = told {
      crate::chat::output_language::told(&receiver, told, held.session.as_deref()).await;
    }

    // A session compacted inside the send holds the brief as a summary alone, so the next round tells it again.
    if let Some(briefed) = briefed.filter(|_| !reply.compacted) {
      crate::chat::room_brief::told(&receiver, briefed, held.session.as_deref()).await;
    }

    if let Some(reason) = held.replaced.last() {
      self.state().woken.insert(chat_id, reason.to_string());
    }

    self.keep_session(chat_id, &held);

    // The words pushed into the working round were shown to it, so they are read now and wait no longer.
    if !pushed.is_empty() {
      read_elsewhere = self.settle_pushed(chat_id, pushed, &mut batch, &mut held).await;
    }

    // A round that ended has decided the lines held for the words it read, its silence keeping them.
    self.read_in_talk(chat_id, &batch);
    self.release_held(chat_id);

    // An agent-only notice alone in a round is a quiet round: the agent reads it, and nothing goes into the room.
    if batch.is_empty() && !read_elsewhere && Self::agent_only_round(&receiver, &record.settling).await {
      return self.silent_end(chat_id, &batch, &mut held, None).await;
    }

    // A round that says nothing sends nothing.
    if stripped.is_empty() {
      return self.silent_end(chat_id, &batch, &mut held, None).await;
    }

    let reply = Reply {
      text: stripped,
      ..reply.clone()
    };
    // The fold reads the context the process's last round left.
    let ratio = reply.context_ratio().or(ratio);
    let fold_at = reply.fold_ratio.or(fold_at);
    let folds_itself = reply.folds_itself || folds_itself;

    held.context_tokens = reply.context_tokens.or(held.context_tokens);

    let session = held.session.clone();
    let reading = {
      let (receiver, agent, session) = (receiver.clone(), self.agent().to_owned(), session.clone());
      let (before, runs) = (reply.before.clone(), reply.run.iter().cloned().collect::<Vec<_>>());

      async move {
        crate::chat::round_log::reads(&receiver, &agent, chat_id, session.as_deref(), &before, &runs).await
      }
    };
    // A talk's next words wait for this round to end, so what it read is accounted after its end.
    let (reads, later) = if talking { (None, Some(reading)) } else { (Some(reading.await), None) };

    log
      .round(
        crate::chat::round_log::Kind::Round,
        crate::chat::round_log::MESSAGE,
        Some(&reply.text),
        crate::chat::round_log::Answered::Answered,
        None,
        now_ms() - started,
      )
      .await;

    self.keep_session(chat_id, &held);

    // The room is about to be answered, so a replacement is behind it.
    self.state().woken.remove(&chat_id);

    // The round's text never goes out: the round's words reach the room only as its own `say` calls put them there
    // (docs/messages.md, 「What an agent can send back」). The round log keeps the text, and the round ends as a
    // silent one does — its read mark kept and its room answered — its skip written only where the round said
    // nothing at all.
    self.silent_end(chat_id, &batch, &mut held, None).await?;

    let took = now_ms() - began;

    if let Some(reading) = later {
      let agent = self.agent().to_owned();

      self.end_apart(chat_id, async move {
        let reads = reading.await;

        log.end(&agent, took, &reads, session.as_deref()).await;
      });
    } else if let Some(reads) = reads {
      log.end(self.agent(), took, &reads, session.as_deref()).await;
    }

    // A talk's session is never folded: its next start opens another once it is full, so a full one is started
    // again before its next send.
    match self.live_room() {
      Some(room) if crate::chat::fold::past_fold(held.session.as_deref(), ratio, fold_at) => {
        receiver.talk_lanes().forget_session(room, self.agent());
      }
      Some(_) => {}
      None => self.maybe_fold(chat_id, held.session.as_deref(), ratio, fold_at, folds_itself).await,
    }

    self.pump_pending(chat_id);

    Ok(())
  }

  // A round's end row written apart from the round, after the room's earlier ones; a stopping service waits for it.
  fn end_apart(&self, chat_id: i64, end: impl Future<Output = ()> + Send + 'static) {
    let going = self.0.receiver.sends().going();
    let mut state = self.state();
    let earlier = state.ending.remove(&chat_id);
    let ending = tokio::spawn(async move {
      let _going = going;

      if let Some(earlier) = earlier
        && let Err(why) = earlier.await
      {
        eprintln!("chat {chat_id}: the end of an earlier round was not written: {why}");
      }

      end.await;
    });

    state.ending.insert(chat_id, ending);
  }

  // The words a send took while it worked, read where they belong: the working room's own join `batch`, and each
  // other room's are marked read and answered in that room alone. Whether any other room's were among them.
  async fn settle_pushed(
    &self,
    chat_id: i64,
    pushed: Vec<Inbound>,
    batch: &mut Vec<Inbound>,
    held: &mut Held,
  ) -> bool {
    let mut own: Vec<Inbound> = vec![];
    let mut others: Vec<(i64, Vec<Inbound>)> = vec![];
    let mut read_elsewhere = false;

    for message in pushed {
      if message.chat_id == chat_id {
        own.push(message);
      } else if let Some((_, waiting)) = others.iter_mut().find(|(room, _)| *room == message.chat_id) {
        waiting.push(message);
      } else {
        others.push((message.chat_id, vec![message]));
      }
    }

    if !own.is_empty() {
      batch.extend(own);
      self.consume(chat_id, batch).await;
      held.last_consumed_id = self.state().active.get(&chat_id).and_then(|conv| conv.held.last_consumed_id);
    }

    for (room, words) in others {
      read_elsewhere = true;
      self.consume(room, &words).await;
      self.answered_elsewhere(room).await;
      self.read_in_talk(room, &words);
      self.release_held(room);
    }

    read_elsewhere
  }

  // A room whose words a send of another room's, or of the session's own work, has taken: its read mark written,
  // the room answered, and its queued mark cleared where nothing more waits.
  async fn answered_elsewhere(&self, room: i64) {
    let mark = self.state().active.get(&room).map(|conv| conv.held.clone());

    if let Some(mark) = mark {
      self.persist(&mark).await;
    }

    let waiting = {
      let mut state = self.state();

      if let Some(conv) = state.active.get_mut(&room) {
        conv.answered = true;
        conv.asked_at = None;
      }

      state.queue.contains_key(&room) || state.active.get(&room).is_some_and(|conv| !conv.buffer.is_empty())
    };

    if !waiting {
      self.0.receiver.news().drop_queued(room);
    }
  }

  /// A send of the session's own work in the room `asking` names, carried as a quiet round of it: the words and
  /// quiet instructions that come while it works are pushed into it, the agent's `say` calls are answered, and what
  /// it took is settled in the rooms that own it. Nothing is opened where a round of the room already pushes into a
  /// run. The caller holds the agent's round.
  pub async fn carry_quietly(&self, asking: &Asking, held: &Held) -> Result<Reply, Failure> {
    let chat_id = asking.chat_id;
    let round = rounds::current().unwrap_or_else(|| rounds::new_name(chat_id));
    let standing_held = self.held_session(chat_id).await;
    let stood = {
      let mut state = self.state();
      let pushing = state
        .active
        .get(&chat_id)
        .and_then(|conv| conv.carried.as_ref())
        .is_some_and(|carried| carried.session.is_some());

      (!pushing).then(|| {
        let opened = !state.active.contains_key(&chat_id);
        let conv = state
          .active
          .entry(chat_id)
          .or_insert_with(|| Conv::new(chat_id, Room::default(), standing_held));
        let stood = Stood {
          opened,
          in_flight: conv.in_flight,
          said: conv.said,
          working: conv.working.take(),
          carried: conv.carried.take(),
        };

        if !conv.in_flight {
          conv.said = false;
          conv.leaving = false;
        }

        conv.quiet = Some(round.clone());
        conv.working = Some(Working {
          round: round.clone(),
          began: asking.began,
          via: String::new(),
          notice: false,
        });
        conv.carried = Some(Carried::open(true, vec![]).quiet(true));

        stood
      })
    };
    let Some(stood) = stood else {
      let follower = Follower::new(self, chat_id).beside();
      let carried = self.0.carrying.carry(asking, held, &follower).await;

      // What is pushed here stays the pushing round's to close: only this send's own picture goes.
      follower.offered().take();
      self.0.receiver.news().clear_standing(follower.slot);

      return carried;
    };
    let mark = QuietMark::new(self.clone(), chat_id, round.clone(), stood);
    // The record of whose words the send answers is opened by the words pushed into it, and goes with the send.
    let _answering = self.state().answering.is_none().then(|| AnsweringRound(self.clone()));
    self.record_round(chat_id, asking, true, None).await;

    self.see_quiet_through(asking, held, round, mark).await
  }

  // A quiet round from its carry to whatever it ends in.
  pub(super) async fn see_quiet_through(
    &self,
    asking: &Asking,
    held: &Held,
    round: String,
    mark: QuietMark,
  ) -> Result<Reply, Failure> {
    let chat_id = asking.chat_id;
    let follower = Follower::new(self, chat_id);
    let send = rounds::within(round.clone(), self.0.carrying.carry(asking, held, &follower));
    let (asked, carried) = self.carried_unless_left(chat_id, &round, &follower, send).await;

    if let Some(carried) = carried {
      self.settle_quiet(chat_id, &round, carried, asked.as_ref().err()).await;
    }

    self.forget_round(&round).await;
    self.stand_again(chat_id, mark).await;

    asked
  }

  // What a quiet round took, settled by how its send ended: read where its words belong and its rows done, or,
  // where the send failed, the words back in their rooms and the rows back in the queue.
  pub(super) async fn settle_quiet(
    &self,
    chat_id: i64,
    round: &str,
    carried: Carried,
    failure: Option<&Failure>,
  ) {
    let ids = carried.settling.clone();
    let pushed = carried.into_shown();
    let db = self.0.receiver.db();
    let ending = match failure {
      None => {
        let own = pushed.iter().any(|message| message.chat_id == chat_id);
        let held = self.state().active.get(&chat_id).map(|conv| conv.held.clone());

        if let Some(mut held) = held {
          let mut read = vec![];

          self.settle_pushed(chat_id, pushed, &mut read, &mut held).await;
          self.read_in_talk(chat_id, &read);
          self.release_held(chat_id);

          if own {
            self.answered_elsewhere(chat_id).await;
          }
        }

        crate::chat::instructions::settle(db, round, &ids).await
      }
      Some(failure) => {
        self.give_back_words(chat_id, pushed);

        if matches!(failure, Failure::Stopped) && !self.keeps_rows(chat_id) {
          crate::chat::instructions::let_go(db, &ids, crate::chat::instructions::why::STOPPED, Some(round))
            .await
            .map(|()| vec![])
        } else {
          crate::chat::instructions::give_back(db, round, &ids, failure.counted(), &failure.said()).await
        }
      }
    };

    match ending {
      Ok(given) if !given.is_empty() => {
        if let Some(pass) = self.0.receiver.pass() {
          pass.kick();
        }
      }
      Ok(_) => {}
      Err(why) => eprintln!("chat {chat_id}: the rows of round {round} were not settled: {}", why.detail),
    }
  }

  // The agent's round lock, taken while no fold `blocked` names is under way: a fold consolidates its session under
  // this lock, so nobody waits for a fold while holding it.
  pub(super) async fn round_clear_of(
    &self,
    what: &'static str,
    blocked: impl Fn(&State) -> bool,
  ) -> RoundGuard {
    loop {
      let lock = self.0.round.take(what).await;

      if !blocked(&self.state()) {
        return lock;
      }

      drop(lock);
      tokio::time::sleep(Duration::from_millis(50)).await;
    }
  }

  /// The session about to be folded asked to consolidate its brain, as a quiet round of the room it is folded in,
  /// behind whatever round is running.
  pub async fn consolidate(&self, session: &str, chat_id: i64) {
    let _lock = self.0.round.take("a consolidation").await;
    let asking = Asking {
      chat_id,
      session: session.to_owned(),
      prompt: crate::chat::consolidation::instruction(),
      via: None,
      answers: vec![],
      began: now_ms(),
      context: vec![],
      standing: true,
      once: true,
      handoff: false,
      going: None,
    };
    let held = Held {
      lane: self.lane().to_owned(),
      chat_id,
      session: Some(session.to_owned()),
      account: None,
      context_tokens: None,
      replaced: vec![],
      last_consumed_id: None,
    };

    if let Err(why) = self.carry_quietly(&asking, &held).await {
      eprintln!(
        "bmo-receiver: {}'s consolidation before the fold of session {session} was skipped: {}",
        self.lane(),
        why.said()
      );
    }
  }

  // A round that ends in silence: its session kept, its read mark written and its room answered, the round over;
  // a round of the system's lines alone closes a conversation nothing keeps open. Where the round put words in the
  // room with its own `say` calls its skip is no part of its ending — the sends themselves are written down — and
  // where it said nothing its skip is written with why.
  async fn silent_end(
    &self,
    chat_id: i64,
    batch: &[Inbound],
    held: &mut Held,
    reason: Option<&str>,
  ) -> Result<(), Failure> {
    self.keep_session(chat_id, held);

    let (consumed, said, lines) = {
      let mut state = self.state();
      let Some(conv) = state.active.get_mut(&chat_id) else {
        return Ok(());
      };

      conv.asked_at = None;
      (conv.held.last_consumed_id, conv.said, std::mem::take(&mut conv.unbriefed))
    };

    // A notice round's lines no `brief` covered are spoken here (docs/voiced-notices.md, 「The summary of a notice
    // round」).
    let lines: Vec<(i64, String)> =
      lines.into_iter().filter_map(|sent| Some((sent.message_id?, sent.text))).collect();

    if !lines.is_empty() && self.summary_owed(chat_id).await {
      crate::chat::briefing::speak_unbriefed(&self.receiver(), self.agent(), chat_id, lines).await;
    }

    self.persist(held).await;

    if !said {
      self
        .record_skip(chat_id, (!batch.is_empty()).then_some(consumed).flatten(), reason)
        .await;
    }

    let close = {
      let mut state = self.state();
      let Some(conv) = state.active.get_mut(&chat_id) else {
        return Ok(());
      };

      conv.in_flight = false;

      // A quiet round standing here keeps its own name for its sends, and the conversation with it.
      if conv.quiet.is_none() {
        conv.working = None;
      }

      if batch.is_empty() {
        !conv.has_round() && !conv.answered && conv.buffer.is_empty() && conv.instructions.is_empty()
      } else {
        conv.answered = true;
        false
      }
    };

    if close {
      self.close(chat_id).await;
      return Ok(());
    }

    self.pump_pending(chat_id);
    Ok(())
  }
}
