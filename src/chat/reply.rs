//! The agent's own words sent into a room it answers (docs/messages.md, 「What an agent can send back」): the
//! session's scaffolding and the send's own markers taken off, the dashes replaced, and sent on the road
//! the round answers on — the one its words came in on where that road reaches the room — in the one send
//! that road divides into its parts, the first pinned to the message the say names, to none where it names
//! none, folded only where the answer's own mark asks it (docs/wake.md, 「Folds」). Words go into a room only
//! as a `say` of the agent's own round asks this send; the round's send text never goes out. An answer its
//! round asked said aloud goes out as a voice note in the agent's own voice, its words beside it, where the
//! voice engine spoke it, and written where it did not; in a room on the record alone, and for a line said aloud
//! in a live talk, the words stand at once and the sound is added to the same message once it is made
//! (docs/voiced-notices.md, 「An answer said aloud」). A talk for one in a room on the federation's road is the
//! exception.
//! What went out names the round that wrote it, is attached to the run the round's send opened at the
//! agency, and the send's own verdict is written beside the round's.

use bmo_chat_client::{ChatSend, ChatSendRequest, ChatSent, ChatVerb, ChatVoice, FileBody, MissedPicture};
use receiver_codes::{Code, FixedLine, SendRefusal};
use receiver_ports::speech::Briefing;
use serde_json::Value;
use std::collections::BTreeMap;

use super::conversation::{BoxFuture, Sent, Unsent};
use super::live;
use super::spoken::{self, Spoken, Voiced};
use super::talk_floor::{self, Parked};
use super::talk_lane;
use super::talk_review::{self, Kind, Trace};
use super::turnover::judge;
use crate::form::{outgoing, strip_prompt_scaffolding};
use crate::group_talk::{self, turns};
use crate::now_ms;
use crate::receiver::chain::bars_agent;
use crate::receiver::files::Unkept;
use crate::receiver::speech::{KeptLine, NotSaid};
use crate::receiver::{Receiver, rows};
use crate::roads::providers::{self, ActCarriage, AgentWay, Carriage, Carried, Delivery, Outcome, SaidBy};
use crate::roads::{Road, added};
use crate::verbs::sends::{
  LeftOut, carries_files, keep_sent_files, kept_words, none_kept, sent_files, taken_back,
};

/// An answer bound for a room: the agent whose answer it is, its words, the message it answers, the road its words
/// came in on, when the round that wrote it began and its name, and when the room said the earliest thing it
/// answers. An answer naming no agent is the default answerer's. Where the answer is no plain line but a voice
/// note, an album or a file its asker built, `send` holds it and `text` stands as the words the room keeps.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OutgoingReply {
  pub agent: Option<String>,
  pub chat_id: i64,
  pub text: String,
  #[serde(rename = "replyToMessageId")]
  pub reply_to: Option<i64>,
  pub via: Option<String>,
  /// When the round began, in epoch milliseconds, which the round's judgements are attached from; none attaches
  /// only what the send itself is judged by.
  pub round_started_at: Option<i64>,
  pub round: Option<String>,
  pub asked_at: Option<i64>,
  /// The one person whose words alone the line's round held, where it goes into that round's room.
  #[serde(default)]
  pub answers_sender: Option<i64>,
  /// How the answer goes out said aloud, where its round asked it with speak.
  #[serde(skip)]
  pub spoken: Option<Spoken>,
  /// Whether the words are said aloud in a live talk, which keeps them off every chat service.
  #[serde(skip)]
  pub in_talk: bool,
  /// The speech's key, this line's own, so only a try of the same line again takes the same speech.
  #[serde(skip)]
  pub speech_key: Option<String>,
  /// The send as its asker built it, where the answer is no plain line.
  #[serde(skip)]
  pub send: Option<ChatSend>,
  /// The words a `speak` met unread, which hold its line.
  #[serde(skip)]
  pub unread: Vec<i64>,
  /// The voice of a line held as a draft, which is not made again.
  #[serde(skip)]
  pub ready: Option<(Voiced, Option<i64>)>,
  /// The round that said it.
  #[serde(skip)]
  pub origin: Option<Origin>,
  /// How a draft was let go, which its line is timed by.
  #[serde(skip)]
  pub let_go: Option<talk_floor::Kept>,
}

/// The lanes a line was said from and into, and the room its round works in.
#[derive(Clone, Debug)]
pub struct Origin {
  pub round_lane: String,
  pub lane: String,
  pub round_chat: i64,
}

// The round's judgements that were written before the message existed, filed by the gate, whose they are, under
// the message that answers (docs/boundary-api.md, 「The gate」).
async fn attach_judgements(receiver: &Receiver, chat_id: i64, message_id: i64, since: i64) {
  if let Err(why) = receiver.units().gate.attach(chat_id, message_id, since).await {
    eprintln!("chat {chat_id}: the round's judgements could not be attached: {why}");
  }
}

async fn mark_answered(receiver: &Receiver, chat_id: i64, message_id: i64, sender: Option<i64>) {
  let Some(sender) = sender else {
    return;
  };

  if let Err(why) = rows::mark_answered_sender(receiver.db(), chat_id, message_id, sender).await {
    eprintln!("chat {chat_id}: whom line {message_id} answered was not written down: {}", why.detail);
  }
}

async fn mark_round(receiver: &Receiver, chat_id: i64, message_id: i64, round: Option<&str>) {
  let Some(round) = round else {
    return;
  };

  if let Err(why) = rows::mark_message_round(receiver.db(), chat_id, message_id, round).await {
    eprintln!("chat {chat_id}: message {message_id} could not be marked: {}", why.detail);
  }
}

// The answer, as the room keeps it, attached to the newest run the round's sends opened in the agency's ledger
// (docs/boundary-api.md, 「The agency」), so the message reads back the run that wrote it.
async fn attach_run(receiver: &Receiver, chat_id: i64, message_id: i64, round: Option<&str>) {
  let Some(round) = round else {
    return;
  };
  let agency = &receiver.units().agency;
  let run = match agency.round_runs(round).await {
    // The round's last run is its newest, the highest id, whatever order the agency answers in.
    Ok(runs) => runs.iter().max().copied(),
    Err(why) => {
      eprintln!("chat {chat_id}: the runs of {round} could not be read: {why}");

      return;
    }
  };
  // A round whose send never reached the agency opened no run.
  let Some(run) = run else {
    return;
  };

  if let Err(why) = agency.attach_message(run, message_id).await {
    eprintln!("chat {chat_id}: message {message_id} could not be attached to run {run}: {why}");
  }
}

async fn answer_wait(receiver: &Receiver, chat_id: i64, message_id: i64, asked_at: Option<i64>) {
  if let Some(asked_at) = asked_at {
    let sent_at = now_ms();

    if let Err(why) = rows::record_answer_wait(receiver.db(), chat_id, message_id, asked_at, sent_at).await
    {
      eprintln!("chat {chat_id}: the answer's wait could not be written: {}", why.detail);
    }
  }
}

/// The answer sent: the message it went out as and its words as the room received them, or why it did not reach
/// the room, which the journal is told too.
pub async fn send_reply(receiver: &Receiver, reply: &OutgoingReply) -> Result<Sent, Unsent> {
  let chat_id = reply.chat_id;
  let written = strip_prompt_scaffolding(&reply.text);
  let stripped = written;

  if stripped.is_empty() {
    eprintln!("refused to send prompt scaffolding to chat {chat_id}");

    return Err(Unsent::nothing_went("the answer held nothing but prompt scaffolding"));
  }

  let started = now_ms();
  let text = outgoing(&stripped);
  let road = match reply.in_talk {
    true => {
      let agent = reply.agent.clone().unwrap_or_else(|| receiver.default_answerer());

      spoken::talk_road(receiver, chat_id, &agent).await.map(Some)
    }
    false => receiver.roads().answering(chat_id, reply.via.as_deref()).await,
  };
  let road = match road {
    Ok(road) => road,
    Err(why) => {
      eprintln!("chat {chat_id}: the answer was not sent: {why}");

      return Err(Unsent::nothing_went(why));
    }
  };

  match road {
    None => {
      eprintln!("chat {chat_id}: no road to answer on");

      Err(Unsent::nothing_went("no road answers the room"))
    }
    Some(road) => {
      if let Some((ready, service)) = &reply.ready {
        let speech = Some(Speech::Made(ready.clone(), *service));

        return carry(receiver, road, reply, &text, started, speech, None).await;
      }

      // What the talk had been told when the answer was taken to be said aloud.
      let talk = reply.spoken.as_ref().and_then(|_| {
        let agent = reply.agent.clone().unwrap_or_else(|| receiver.default_answerer());

        receiver.live_talks().floor_in(chat_id, &agent)
      });
      let parts = talk.as_ref().map(|talk| talk.floor.parts());
      let called = reply.spoken.as_ref().and_then(|spoken| spoken.called_at);
      // The lines the agent knew were held as this call came, which the new one takes the place of.
      let held_before: Vec<talk_floor::Held> = talk
        .iter()
        .flat_map(|talk| talk.floor.held())
        .filter(|line| {
          line.shown
            || (called.is_some_and(|called| line.first_at < called) && !reply.unread.contains(&line.first))
        })
        .collect();
      let aloud = talk.as_deref().zip(parts);
      let (voiced, registered) = voiced(receiver, &road, reply, &text, aloud, &held_before).await;
      let (mut speech, unsaid) = match voiced {
        Ok(speech) => (speech, None),
        Err(reason) => (None, Some(reason)),
      };

      if let Some(Speech::GivenUp(briefing)) = speech
        && let Some((talk, _)) = aloud
      {
        talk_lane::withdrawn(receiver, talk, reply, briefing).await;

        return Ok(Sent {
          message_id: None,
          text,
          held: false,
          unattached: None,
        });
      }

      if matches!(speech, Some(Speech::Made(..)))
        && let Some((talk, parts)) = aloud
      {
        if let Some(Speech::Made(made, service)) = &speech
          && registered
        {
          let draft = OutgoingReply {
            ready: Some((made.clone(), *service)),
            ..reply.clone()
          };

          match talk.floor.park(made.briefing, &draft) {
            Parked::Send => {}
            Parked::Ended => speech = None,
            Parked::Draft => {
              talk_lane::drop_lines(receiver, talk, &held_before).await;

              return Ok(Sent {
                message_id: None,
                text,
                held: true,
                unattached: None,
              });
            }
            Parked::GivenUp => {
              talk_lane::withdrawn(receiver, talk, &draft, made.briefing).await;

              return Ok(Sent {
                message_id: None,
                text,
                held: false,
                unattached: None,
              });
            }
          }
        } else if let Some((part, words)) = talk.floor.newer_than(parts, called) {
          // The refusal shows the agent these words, so they stop no call it makes from now on.
          talk.floor.printed(&[part], now_ms());

          // A listener that tells no sounding has nothing held for it: asked once more with nothing sent yet.
          if let Some(engine) = receiver.units().speech_engine().await
            && let Err(why) = engine.stop_in(chat_id, spoken::SPEECH).await
          {
            eprintln!("chat {chat_id}: the speech of an answer held back was not stopped: {why}");
          }

          let refusal = SendRefusal::NewWords {
            room: chat_id,
            words,
          };

          let refused = Trace {
            room: chat_id,
            talk: &talk.key,
            line: None,
            kind: Kind::Refused,
            code: refusal.code(),
            numbers: &[],
          };

          talk_review::trace(receiver.db(), refused).await;

          return Err(Unsent::held_back(refusal.to_string()));
        }
      }

      let heard = matches!(speech, Some(Speech::Made(..)));
      let sent = carry(receiver, road, reply, &text, started, speech, parts).await?;
      let agent = reply.agent.clone().unwrap_or_else(|| receiver.default_answerer());

      // Told only now that the words stand in the room.
      match unsaid {
        Some(reason) => spoken::tell_agent(receiver, &agent, chat_id, reply.via.as_deref(), &reason).await,
        None if heard => receiver.unsaid_told().clear(&agent, chat_id),
        None => {}
      }

      if let Some(talk) = &talk {
        talk_lane::drop_lines(receiver, talk, &held_before).await;
      }

      Ok(sent)
    }
  }
}

// Whether the answer is said aloud by a supervisor seated in the room's talk of several.
fn said_in_group(receiver: &Receiver, reply: &OutgoingReply) -> bool {
  let agent = reply.agent.clone().unwrap_or_else(|| receiver.default_answerer());

  reply.in_talk && receiver.group_talks().seats(reply.chat_id, &agent)
}

// A line of a talk of several is heard while its sound is made, and another server's person who speaks over it
// marks how far on the message that server has: its words go to the other servers at once, ahead of the sound.
async fn words_ahead(receiver: &Receiver, delivery: &mut Delivery, text: &str) {
  let federation = Road::Federation.key();
  let listed = match providers::listed(receiver.db(), receiver.roads(), delivery.chat_id).await {
    Ok(listed) => listed.providers,
    Err(why) => {
      eprintln!("chat {}: the room's providers could not be read: {}", delivery.chat_id, why.detail);

      return;
    }
  };
  let to_carry = providers::still_to_carry(receiver.db(), delivery, listed).await;

  if !to_carry.iter().any(|key| key == federation) {
    return;
  }

  let words = Delivery {
    carried: Carried::words(text),
    ..delivery.clone()
  };
  let took = providers::carry_to(receiver.db(), receiver.roads(), &words, federation, false).await;

  if took == Carriage::Carried {
    delivery.standing.push(federation.to_owned());
  }
}

// An answer's speech: made before the answer goes out, or only taken by the engine, its sound to be added to the
// kept message; each with the registered service saying it, none for the engine's own voice.
enum Speech {
  Made(Voiced, Option<i64>),
  Taken(Briefing, Option<i64>),
  // Given up while it was voiced, by the number of its briefing.
  GivenUp(i64),
}

// The answer's speech, where its round asked it said aloud and the road performs a voice note; none where it did
// not, and none where the speech did not stand, which the journal is told, so the answer goes out written: an error
// where the agent is to be told why. The room's record takes a message before its sound, so on that road the speech
// is not waited for. A voice made before its line goes out is registered on the talk's floor as it is taken,
// since its listener may hear it from then on; answered with whether it was.
async fn voiced(
  receiver: &Receiver,
  road: &Road,
  reply: &OutgoingReply,
  text: &str,
  aloud: Option<(&live::Talk, u64)>,
  replaced: &[talk_floor::Held],
) -> (Result<Option<Speech>, String>, bool) {
  let Some(spoken) = reply.spoken.as_ref() else {
    return (Ok(None), false);
  };
  let chat_id = reply.chat_id;

  if !receiver.roads().facts(road).await.can("voice") {
    eprintln!("chat {chat_id}: the road answering performs no voice note, so the answer goes out written");

    return (Ok(None), false);
  }

  let agent = reply.agent.clone().unwrap_or_else(|| receiver.default_answerer());
  let key = reply.speech_key.clone();
  let mut registered = None;
  let speech = match spoken::taken(receiver, &agent, chat_id, text, spoken, key, replaced).await {
    Ok((taken, service)) if matches!(road, Road::Record) => Ok(Speech::Taken(taken, service)),
    Ok((taken, service)) => {
      if let Some((talk, parts)) = aloud.filter(|(talk, _)| talk.floor.told()) {
        registered = Some(taken.id);

        let held = talk.floor.said(talk_floor::Spoke {
          briefing: taken.id,
          message: None,
          words: text,
          called: spoken.called_at,
          parts,
          unread: &reply.unread,
        });

        talk_lane::tell_held(receiver, chat_id, held.as_slice(), true);
      }

      spoken::made(receiver, chat_id, taken).await.map(|voiced| Speech::Made(voiced, service))
    }
    Err(why) => Err(why),
  };

  match speech {
    Ok(speech) => (Ok(Some(speech)), registered.is_some()),
    Err(unsaid) => {
      if let Some((talk, briefing)) = aloud.map(|(talk, _)| talk).zip(registered)
        && talk.floor.unsaid(briefing)
      {
        return (Ok(Some(Speech::GivenUp(briefing))), false);
      }

      eprintln!("chat {chat_id}: the answer was not said aloud, so it goes out written: {}", unsaid.why);
      tell_unsaid(receiver, chat_id, &agent, None, unsaid.code.as_deref()).await;

      (unsaid.reason.map_or(Ok(None), Err), false)
    }
  }
}

// The screens of the agent's live talk in the room told why its words were not heard, and the talk's trace of it.
async fn tell_unsaid(
  receiver: &Receiver,
  chat_id: i64,
  agent: &str,
  message_id: Option<i64>,
  code: Option<&str>,
) {
  if let Some(code) = code
    && let Some(talk) = receiver.live_talks().talk_in(chat_id, agent)
  {
    receiver.news().publish(&crate::events::speech_unsaid(chat_id, message_id, code));

    let unsaid = Trace {
      room: chat_id,
      talk: &talk.key,
      line: message_id,
      kind: Kind::Unsaid,
      code,
      numbers: &[],
    };

    talk_review::trace(receiver.db(), unsaid).await;
  }
}

// The sound of a message kept ahead of it, added once made and carried on to the room's providers as the voice
// note; where there is none the message is left written and carried on so. The service's stop waits for it.
fn add_sound(
  receiver: &Receiver,
  agent: String,
  via: Option<String>,
  taken: Briefing,
  delivery: Delivery,
  text: String,
) {
  let receiver = receiver.clone();
  let going = receiver.sends().going();

  tokio::spawn(async move {
    let _going = going;
    let mut delivery = delivery;
    let (chat_id, message_id) = (delivery.chat_id, delivery.message_id);

    let mut voiced = false;
    let briefing = taken.id;
    let (code, reason) = match spoken::made(&receiver, chat_id, taken).await {
      Ok(made) => {
        voiced = true;

        let send = ChatSend::Voice {
          audio: FileBody::Inline(made.sound),
          said: text,
          caption: None,
          transcript: None,
        };
        let request = ChatSendRequest::new(chat_id, send.clone());

        for unkept in keep_sent_files(&receiver, Road::Record.key(), &request, message_id, &[]).await {
          eprintln!("chat {chat_id}: the answer's voice note was not kept: {}", unkept.why);
        }

        delivery.carried = Carried::Send(send);
        receiver.unsaid_told().clear(&agent, chat_id);

        (None, None)
      }
      Err(unsaid) => {
        eprintln!("chat {chat_id}: the answer was not said aloud, so it stays written: {}", unsaid.why);

        if let Err(why) = rows::update_message_text(receiver.db(), chat_id, message_id, &text).await {
          eprintln!("chat {chat_id}: message {message_id} was not left written: {}", why.detail);
        }

        // After the text, so the mark never stands on a line that no longer says a sound is coming.
        if let Err(why) = rows::set_file_state(receiver.db(), chat_id, message_id, None).await {
          eprintln!(
            "chat {chat_id}: message {message_id} still reads as waiting for a sound: {}",
            why.detail
          );
        }

        delivery.carried = Carried::words(&text);

        (unsaid.code, unsaid.reason)
      }
    };

    let talk = receiver.live_talks().floor_in(chat_id, &agent);
    let sounding = talk.map(|talk| {
      if !voiced {
        talk.floor.unsaid(briefing);
      }

      talk.floor.settled(message_id)
    });

    // A line taken back while its sound was made goes no further.
    if matches!(rows::is_deleted(receiver.db(), chat_id, message_id).await, Ok(true)) {
      return;
    }

    receiver.news().publish(&crate::events::message_changed(chat_id, message_id));
    tell_unsaid(&receiver, chat_id, &agent, Some(message_id), code.as_deref()).await;
    if let Some(reason) = reason {
      spoken::tell_agent(&receiver, &agent, chat_id, via.as_deref(), &reason).await;
    }

    // The other providers are told no line that may yet be given up.
    if let Some(sounding) = sounding {
      let carries_on = tokio::select! {
        carries_on = sounding => carries_on,
        () = receiver.stopped() => true,
      };

      if !carries_on || matches!(rows::is_deleted(receiver.db(), chat_id, message_id).await, Ok(true)) {
        return;
      }
    }

    deliver(&receiver, &delivery).await;
  });
}

// One answer carried on its road, under the agent that says it where that is not the road's own voice, folded
// where the agent asked it.
async fn carry(
  receiver: &Receiver,
  road: Road,
  reply: &OutgoingReply,
  text: &str,
  started: i64,
  speech: Option<Speech>,
  parts: Option<u64>,
) -> Result<Sent, Unsent> {
  let chat_id = reply.chat_id;
  // A voice note says the answer and carries its words, which a road folds under it; a send its asker built goes
  // as it was built; else the answer goes out as a plain line.
  let voice_note = match &speech {
    Some(Speech::Made(voiced, _)) => Some(voiced.sound.clone()),
    Some(Speech::Taken(..)) => Some(Vec::new()),
    Some(Speech::GivenUp(_)) | None => None,
  };
  let send = match (voice_note, &reply.send) {
    (Some(sound), _) => ChatSend::Voice {
      audio: FileBody::Inline(sound),
      said: text.to_owned(),
      caption: None,
      transcript: None,
    },
    (None, Some(send)) => send.clone(),
    (None, None) => ChatSend::Text {
      text: text.to_owned(),
      silent: false,
      fold: false,
      mentions: Vec::new(),
    },
  };
  let mut request = ChatSendRequest::new(chat_id, send.clone());
  request.reply_to_message_id = reply.reply_to;
  let agent = reply.agent.clone().unwrap_or_else(|| receiver.default_answerer());

  // The words carry the agent's name tag where they go out in its owner's own account; a service sending them in
  // any other voice leaves it off.
  request.prefix = Some(crate::receiver::wake::agents::prefix_of(receiver, &agent).await);

  // An agent with no voice in the room sends nothing there, so its words never go out in another's account; the
  // journal and the send's verdict say why.
  if let Err(why) =
    voice_of(receiver, &road, &agent, chat_id, &mut request, crate::listings::Asked::Send).await
  {
    eprintln!("chat {chat_id}: the answer was not sent: {why}");
    judge(receiver, chat_id, None, "send", "FAILED", Some(&why.said), Some(now_ms() - started)).await;

    return Err(Unsent {
      voiceless: why.lasting,
      ..Unsent::nothing_went(why.said)
    });
  }
  let kept_text = kept_words(&request);
  // The answer as the room keeps it, which goes on to the room's other providers as the same send, its fold
  // with it.
  let line = answer_line(reply, &kept_text, &agent, &send);
  // A message whose sound is still to come is kept and carried on only once it has come or failed.
  let mut uncarried = None;
  let files = !sent_files(&send, &[]).is_empty();
  let mut left = LeftOut::default();
  // The number the answer went out as, and the number the room keeps it under.
  let numbers = match road {
    Road::Record | Road::Federation if matches!(speech, Some(Speech::Taken(..))) => receiver
      .speech()
      .kept_uncarried(&line, Carried::Send(send.clone()))
      .await
      .map(|delivery| {
        let kept = delivery.message_id;

        uncarried = Some(delivery);

        (kept, kept)
      })
      .map_err(|why| Unsent::nothing_went(why.to_string())),
    Road::Record | Road::Federation => {
      match kept_keeping(receiver, &line, &request, Road::Record.key(), &[]).await {
        Err(why) => Err(Unsent::nothing_went(why.to_string())),
        Ok((delivery, unkept)) => {
          let kept = delivery.message_id;
          let short = LeftOut {
            unkept,
            ..LeftOut::default()
          };

          // A line the record alone holds is taken back rather than left without its file.
          match short.why() {
            Some(why) => {
              taken_back(receiver, chat_id, kept).await;

              Err(Unsent::held_back(SendRefusal::LineTakenBack { why }.to_string()))
            }
            None => {
              group_talk::answered(receiver, reply, kept).await;
              left.turned_down = deliver(receiver, &delivery).await;

              Ok((kept, kept))
            }
          }
        }
      }
    }
    Road::Service(key) => match receiver.speech().act_as_agent(&key, &request).await {
      // A service's road sends through that service; the room's own store keeps a copy beside it, which
      // the console and every other reader of the room's conversation read, and which goes on to the room's
      // providers but that road. The copy is the answer as the room holds it: the round's judgements, its
      // mark and its wait are filed under it, where it was kept. The copy names the agent that answered and
      // the voice the send went out in, the one the road answers the room by where it names one. A road that
      // carried the line and gave it no number leaves it in the room all the same, kept under the number the
      // record gives it.
      Ok(ChatSent {
        message_id: id,
        missed,
      }) if id.is_none() && !missed.is_empty() && sent_files(&send, &missed).is_empty() => {
        let nothing = LeftOut {
          missed,
          ..LeftOut::default()
        };

        Err(Unsent::nothing_went(nothing.why().unwrap_or_default()))
      }
      Ok(ChatSent {
        message_id: id,
        missed,
      }) => match voice_gone_out(receiver, &key, &request).await {
        Err(why) => Err(Unsent {
          reason: format!(
            "the {key} road carried the line, and the room's voice could not be read to keep it: {why}"
          ),
          may_have_gone: true,
          held: false,
          voiceless: false,
        }),
        Ok(voice) => {
          let line = KeptLine {
            sent: Some((&key, id)),
            voice,
            files_follow: !sent_files(&send, &missed).is_empty(),
            ..line
          };
          let kept = match &speech {
            Some(Speech::Taken(..)) => {
              match receiver.speech().kept_uncarried(&line, Carried::Send(send.clone())).await {
                Ok(delivery) => {
                  group_talk::answered(receiver, reply, delivery.message_id).await;
                  deliver(receiver, &delivery).await;

                  Ok(delivery.message_id)
                }
                Err(why) => Err(why),
              }
            }
            _ => match kept_keeping(receiver, &line, &request, &key, &missed).await {
              Ok((delivery, unkept)) => {
                left.unkept = unkept;
                group_talk::answered(receiver, reply, delivery.message_id).await;
                left.turned_down = deliver(receiver, &delivery).await;

                Ok(delivery.message_id)
              }
              Err(why) => Err(why),
            },
          };

          if let Err(why) = &kept {
            left.unkept = none_kept(&send, &missed, &why.to_string());
          }
          left.missed = missed;

          match (id, kept) {
            (_, Ok(kept)) => Ok((id.unwrap_or(kept), kept)),
            (Some(id), Err(_)) => Ok((id, id)),
            (None, Err(why)) => Err(Unsent {
              reason: format!(
                "the {key} road carried the line with no number, and the room did not keep it: {why}"
              ),
              may_have_gone: true,
              held: false,
              voiceless: false,
            }),
          }
        }
      },
      Err(why) => Err(Unsent {
        voiceless: turned_down(receiver, &key, &agent, &request, &why).await,
        reason: why.to_string(),
        // A file the service may have taken is never sent again by itself.
        may_have_gone: if carries_files(&send) {
          why.outcome() == Outcome::Unsure
        } else {
          why.may_have_reached()
        },
        held: false,
      }),
    },
  };

  // A send that put nothing into the room says why, in the journal and in the send's verdict.
  let (message_id, kept) = match numbers {
    Ok(numbers) => numbers,
    Err(unsent) => {
      eprintln!("chat {chat_id}: the answer was not sent: {}", unsent.reason);
      judge(
        receiver,
        chat_id,
        None,
        "send",
        "FAILED",
        Some(&unsent.reason),
        Some(now_ms() - started),
      )
      .await;

      return Err(unsent);
    }
  };

  // Before its sound carries it on.
  if let Some(delivery) = &mut uncarried {
    group_talk::answered(receiver, reply, delivery.message_id).await;

    if said_in_group(receiver, reply) {
      words_ahead(receiver, delivery, text).await;
    }
  }

  // A line kept ahead of its sound stands unsounded until its listener tells otherwise; one a service already
  // carries cannot be taken back.
  let mut held = false;

  if let Some(Speech::Taken(taken, _)) = &speech
    && let Some(talk) = receiver.live_talks().floor_in(chat_id, &agent)
  {
    let newer = talk.floor.said(talk_floor::Spoke {
      briefing: taken.id,
      message: Some(kept),
      words: text,
      called: reply.spoken.as_ref().and_then(|spoken| spoken.called_at),
      parts: parts.unwrap_or_else(|| talk.floor.parts()),
      unread: &reply.unread,
    });

    if let Some(line) = newer {
      held = true;
      talk_lane::tell_held(receiver, chat_id, std::slice::from_ref(&line), true);
    }
  }

  // A held line sounds only once it is let go, which counts it then.
  if speech.is_some()
    && !held
    && let Some(talk) = receiver.live_talks().floor_in(chat_id, &agent)
  {
    talk.floor.speaks(text);
  }

  if let Some(Speech::Made(_, service) | Speech::Taken(_, service)) = &speech {
    trace_voice(receiver, &agent, chat_id, kept, *service).await;
  }

  // A voice note's speech is told the line it went out as.
  match (speech, uncarried) {
    (Some(Speech::Made(voiced, _)), _) => {
      // Before the line is named, since its listener may report it sounding from then on.
      if let Some(let_go) = &reply.let_go
        && let Some(talk) = receiver.live_talks().floor_in(chat_id, &agent)
      {
        let called = reply.spoken.as_ref().and_then(|spoken| spoken.called_at);

        talk.floor.sent(message_id, called, let_go.clone());
      }

      spoken::name_line(receiver, chat_id, voiced.briefing, message_id).await;
      turns::queue(receiver, chat_id, &agent, voiced.briefing, message_id, text);
    }
    (Some(Speech::Taken(taken, _)), Some(delivery)) => {
      spoken::name_line(receiver, chat_id, taken.id, message_id).await;
      turns::queue(receiver, chat_id, &agent, taken.id, message_id, text);
      add_sound(receiver, agent.clone(), reply.via.clone(), taken, delivery, text.to_owned());
    }
    _ => {}
  }

  mark_round(receiver, chat_id, kept, reply.round.as_deref()).await;
  mark_answered(receiver, chat_id, kept, reply.answers_sender).await;
  attach_run(receiver, chat_id, kept, reply.round.as_deref()).await;
  answer_wait(receiver, chat_id, kept, reply.asked_at).await;

  judge(receiver, chat_id, Some(kept), "send", "SENT", None, Some(now_ms() - started)).await;
  attach_judgements(receiver, chat_id, kept, reply.round_started_at.unwrap_or(started)).await;

  let unattached = left.refusal(Some(message_id)).filter(|_| files);

  if let Some(why) = &unattached {
    eprintln!("chat {chat_id}: {why}");
  }

  Ok(Sent {
    message_id: Some(message_id),
    text: text.to_owned(),
    held,
    unattached,
  })
}

// The line an answer is kept as: said aloud where its round said it in a live talk.
fn answer_line<'a>(reply: &OutgoingReply, text: &'a str, agent: &'a str, send: &ChatSend) -> KeptLine<'a> {
  KeptLine {
    chat_id: reply.chat_id,
    text,
    reply_to: reply.reply_to,
    sent: None,
    agent: Some(agent),
    voice: None,
    line: None,
    // The files a send hands over are kept once the line stands.
    files_follow: !sent_files(send, &[]).is_empty(),
    aloud: reply.in_talk,
  }
}

/// A kept message carried to its room's chat services as `Speech::deliver` carries it, an agent's line going on
/// each in the way `speaking` decides there, by the rule of a send of its own (docs/receiver.md, 「A room's chat
/// providers」).
pub async fn deliver(receiver: &Receiver, delivery: &Delivery) -> Vec<ActCarriage> {
  let SaidBy::Agent { agent, .. } = &delivery.said_by else {
    return receiver.speech().deliver(delivery).await;
  };

  // A line said aloud goes to no chat service, so there is no way of the agent's to settle on one.
  if delivery.aloud {
    return receiver.speech().deliver(delivery).await;
  }

  let chat_id = delivery.chat_id;
  let listed = match providers::listed(receiver.db(), receiver.roads(), chat_id).await {
    Ok(listed) => listed.providers,
    Err(why) => {
      eprintln!("chat {chat_id}: the room's providers were not read for {agent}'s line: {}", why.detail);

      Vec::new()
    }
  };
  let mut ways = BTreeMap::new();

  for key in listed {
    let settles = key != Road::Record.key()
      && key != Road::Federation.key()
      && !delivery.standing.contains(&key)
      && !delivery.barred.contains(&key);

    if settles {
      let way = agent_way(receiver, &key, agent, chat_id).await;

      ways.insert(key, way);
    }
  }

  let settled = Delivery {
    said_by: SaidBy::Agent {
      agent: agent.clone(),
      ways,
    },
    ..delivery.clone()
  };

  receiver.speech().deliver(&settled).await
}

// The way an agent's kept line goes on the service under `key`, or why it has none there.
async fn agent_way(
  receiver: &Receiver,
  key: &str,
  agent: &str,
  chat_id: i64,
) -> Result<AgentWay, Carriage> {
  let speaking = speaking(receiver, key, agent, chat_id, crate::listings::Asked::Send)
    .await
    .map_err(Carriage::unread)?;
  let mut request = ChatSendRequest::new(chat_id, ChatSend::Typing { on: false });

  speak_as(receiver, agent, speaking, &mut request).await.map_err(|why| match why {
    Voiceless::Unread => Carriage::unread(voiceless(agent, chat_id, why)),
    _ => Carriage::NoVoice(voiceless(agent, chat_id, why)),
  })?;

  Ok(AgentWay {
    voice: request.mode,
    speaker: request.speaker,
    account: request.account_id,
  })
}

// A send kept in the room's record with the files it hands over, not yet carried on, and the files not kept.
async fn kept_keeping(
  receiver: &Receiver,
  line: &KeptLine<'_>,
  request: &ChatSendRequest,
  via: &str,
  missed: &[MissedPicture],
) -> Result<(Delivery, Vec<Unkept>), NotSaid> {
  let delivery = receiver.speech().kept_uncarried(line, Carried::Send(request.send.clone())).await?;
  let unkept = keep_sent_files(receiver, via, request, delivery.message_id, missed).await;

  Ok((delivery, unkept))
}

// The voice a line of the agent's live talk was said over, so a talk whose voice changed shows it.
async fn trace_voice(receiver: &Receiver, agent: &str, chat_id: i64, line: i64, service: Option<i64>) {
  let Some(talk) = receiver.live_talks().floor_in(chat_id, agent) else {
    return;
  };
  let numbers: Vec<(&'static str, i64)> = service.map(|id| ("service", id)).into_iter().collect();
  let voice = Trace {
    room: chat_id,
    talk: &talk.key,
    line: Some(line),
    kind: Kind::Voice,
    code: if service.is_some() { "service" } else { "own" },
    numbers: &numbers,
  };

  talk_review::trace(receiver.db(), voice).await;
}

// The voice an agent's send went out in on a service's road: the one it names, an own account's where it names a
// speaker, and else the one the road answers the room by.
async fn voice_gone_out(
  receiver: &Receiver,
  key: &str,
  request: &ChatSendRequest,
) -> Result<Option<ChatVoice>, String> {
  match (request.mode, &request.speaker) {
    (Some(mode), _) => Ok(Some(mode)),
    (None, Some(_)) => Ok(Some(ChatVoice::BotAccount)),
    (None, None) => added::voice_in(receiver.roads(), key, request.room_id).await,
  }
}

/// A fixed line ready to be said in a room as one agent's own words (`ready_line_as`).
#[derive(Debug)]
pub struct ReadyLine {
  agent: String,
  chat_id: i64,
  text: String,
  said_from: Value,
  // The chat service that carries it and the send it takes; none where the room's record alone keeps it.
  send: Option<(String, ChatSendRequest)>,
}

/// A fixed line made ready to be said in a room as one agent's own words, where a line nobody asked for goes there:
/// in the account the agent speaks in on the room's chat service, behind its name tag. The delegation chain is asked
/// for that service (docs/wake.md, 「Who reaches the session」), and nothing is ready where it bars the agent or
/// cannot be read; none where no sentence can be made of the line. Nothing is sent or kept. To a receiver reading
/// strictly (`Receiver::strictly`), what turns on a chat service that did not answer is `NotSaid::Store`.
pub async fn ready_line_as(
  receiver: &Receiver,
  agent: &str,
  chat_id: i64,
  line: &FixedLine,
) -> Result<Option<ReadyLine>, NotSaid> {
  let speech = receiver.speech();
  let Some((text, said_from)) = speech.sentence(line).await else {
    return Ok(None);
  };
  let road = speech.unasked_road(chat_id).await?;

  if let Some(why) = bars_agent(receiver, agent, &road).await {
    // The record, which the chain keeps from nobody, is the line's road where a service shows the room.
    if receiver.roads().is_strict()
      && receiver.roads().chosen(chat_id).await?.is_none()
      && receiver.roads().shown(chat_id).await?
    {
      return Err(format!("room {chat_id}: a road shows it that did not answer a moment ago").into());
    }

    return Err(NotSaid::Barred { chat_id, why });
  }

  let ready = ReadyLine {
    agent: agent.to_owned(),
    chat_id,
    text: text.clone(),
    said_from,
    send: None,
  };
  let Road::Service(key) = road else {
    return Ok(Some(ready));
  };
  let send = ChatSend::Text {
    text,
    silent: false,
    fold: false,
    mentions: Vec::new(),
  };
  let mut request = ChatSendRequest::new(chat_id, send);

  request.prefix = Some(crate::receiver::wake::agents::prefix_of(receiver, agent).await);

  let speaking = speaking(receiver, &key, agent, chat_id, crate::listings::Asked::Send).await?;

  speak_as(receiver, agent, speaking, &mut request).await.map_err(|why| match why {
    // What the agent holds is not known, which a later try may read.
    Voiceless::Unread => NotSaid::from(voiceless(agent, chat_id, why)),
    _ => NotSaid::Voiceless {
      agent: agent.to_owned(),
      chat_id,
      why,
    },
  })?;

  Ok(Some(ReadyLine {
    send: Some((key, request)),
    ..ready
  }))
}

impl ReadyLine {
  /// The line sent and kept as the agent's, and copied to each other chat service of the room the chain lets it use.
  /// The number the road gave it, where it gave one. An error's `NotSaid::outcome` tells whether the line certainly
  /// did not go, was refused or may have gone: once the road has carried it, a record that could not keep it is told
  /// to the journal alone, so no caller says it a second time.
  pub async fn say(&self, receiver: &Receiver) -> Result<Option<i64>, NotSaid> {
    let Self { agent, chat_id, .. } = self;
    let kept = KeptLine {
      chat_id: *chat_id,
      text: &self.text,
      reply_to: None,
      sent: None,
      agent: Some(agent),
      voice: None,
      line: Some(&self.said_from),
      files_follow: false,
      aloud: false,
    };
    let Some((key, request)) = &self.send else {
      return keep_and_copy(receiver, agent, &kept).await.map(Some);
    };
    let number = match receiver.speech().act_as_agent(key, request).await {
      Ok(sent) => sent.message_id,
      Err(why) => {
        turned_down(receiver, key, agent, request, &why).await;

        return Err(why);
      }
    };

    match voice_gone_out(receiver, key, request).await {
      Ok(voice) => {
        let sent = KeptLine {
          sent: Some((key, number)),
          voice,
          ..kept
        };

        if let Err(why) = keep_and_copy(receiver, agent, &sent).await {
          eprintln!("chat {chat_id}: {agent}'s line said on {key} was not kept: {why}");
        }
      }
      Err(why) => eprintln!(
        "chat {chat_id}: {agent}'s line said on {key} was not kept, since the room's voice could not be read: {why}"
      ),
    }

    Ok(number)
  }
}

// An agent's line kept in the room's record, its words copied to the room's other chat services but those the
// delegation chain keeps the agent from.
async fn keep_and_copy(receiver: &Receiver, agent: &str, line: &KeptLine<'_>) -> Result<i64, NotSaid> {
  let speech = receiver.speech();
  let chat_id = line.chat_id;
  let mut delivery = speech.kept_uncarried(line, Carried::words(line.text)).await?;
  let message_id = delivery.message_id;
  let listed = match providers::listed(receiver.db(), receiver.roads(), chat_id).await {
    Ok(listed) => listed,
    Err(why) => {
      eprintln!(
        "chat {chat_id}: the room's providers were not read, so {agent}'s line is copied to none: {why}"
      );

      return Ok(message_id);
    }
  };

  for key in listed.providers {
    if delivery.standing.contains(&key) {
      continue;
    }

    if let Some(why) = bars_agent(receiver, agent, &Road::of(&key)).await {
      eprintln!("chat {chat_id}: {agent}'s line was not copied to {key}: {why}");
      delivery.barred.push(key);
    }
  }

  deliver(receiver, &delivery).await;

  Ok(message_id)
}

/// The sending, as the conversations hold it.
#[derive(Clone)]
pub struct Sender(Receiver);

impl Sender {
  pub fn new(receiver: Receiver) -> Self {
    Sender(receiver)
  }
}

impl crate::chat::conversation::Sending for Sender {
  fn send<'a>(
    &'a self,
    _receiver: &'a Receiver,
    outgoing: &'a OutgoingReply,
  ) -> BoxFuture<'a, Result<Sent, Unsent>> {
    Box::pin(async move { send_reply(&self.0, outgoing).await })
  }
}

/// The account an agent speaks in on a chat service's room (docs/receiver.md, 「A room's chat providers」), the one
/// rule every send of its, the room's answerers and the wake read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speaking {
  /// The account the service answers the room by, which the agency registers as the agent's own on the service:
  /// the voice the service answers the room by.
  Service(Option<ChatVoice>),
  /// Its own account, standing among the room's members, named as the send's speaker.
  Own,
  /// The messenger account of the person who owns it, the account its registration names, behind its name tag.
  Owners(i64),
  /// No voice in the room, and why.
  Voiceless(Voiceless),
}

/// Why an agent has no voice in a room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voiceless {
  /// The agency's list of agents could not be read, so what the agent holds is not known.
  Unread,
  /// The agency registers no agent of the name.
  Unlisted,
  /// No account of its own stands in the room and its registration names no owner account.
  NoOwner,
  /// Its words would go out in a person's own account, and the room's avatar switch is off.
  AvatarOff,
  /// The room's chat service turned its account down there a while ago.
  Refused,
}

/// Why a send was given no voice.
#[derive(Debug)]
pub struct Unvoiced {
  /// The sentence saying why.
  pub said: String,
  /// Whether the agent has no voice there, rather than one that could not be read.
  pub lasting: bool,
}

impl std::fmt::Display for Unvoiced {
  fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    out.write_str(&self.said)
  }
}

impl Speaking {
  /// Whether the words go out in an account of the agent's own rather than a person's.
  pub fn own_account(self) -> bool {
    matches!(
      self,
      Self::Own | Self::Service(Some(ChatVoice::BotAccount | ChatVoice::OwnAccount) | None)
    )
  }
}

impl Voiceless {
  /// The code a screen says it by (docs/api.md, 「Rooms」, `voiceless`).
  pub fn code(self) -> &'static str {
    match self {
      Self::Unread => "agency-unread",
      Self::Unlisted => "unregistered",
      Self::NoOwner => "no-owner-account",
      Self::AvatarOff => "avatar-off",
      Self::Refused => "refused",
    }
  }
}

/// Why an agent's send has no voice in a room, as a sentence (docs/receiver.md, 「A room's chat providers」).
pub fn voiceless(agent: &str, chat_id: i64, why: Voiceless) -> String {
  match why {
    Voiceless::Unread => format!(
      "the agency's list of agents could not be read, so the account {agent}'s words go out in room {chat_id} is \
       not known and nothing was sent"
    ),
    Voiceless::Unlisted => {
      format!("the agency registers no agent {agent}, so its words go out in no account in room {chat_id}")
    }
    Voiceless::NoOwner => format!(
      "{agent} has no account of its own in room {chat_id} and its registration names no owner account, so its \
       words go out in no account there"
    ),
    Voiceless::AvatarOff => format!(
      "room {chat_id} has its avatar switch off, so {agent}'s words go out in no person's account there and \
       nothing was sent"
    ),
    Voiceless::Refused => format!(
      "the chat service turned {agent}'s account down in room {chat_id}, so nothing is sent there for a while"
    ),
  }
}

/// How an agent speaks in a room on the service under `key`, as its registration says what it holds: the service's
/// own voice where one of its accounts on the service is the one the service answers the room by; its own account
/// where one stands among the room's members, or where it holds one and the members are not known; else the
/// messenger account of the person who owns it, and no voice where it names no owner. A person's account, the
/// owner's or the one the service reads the room through, is spoken in only where the room's avatar switch is on,
/// and no voice stands where it is off (docs/receiver.md, 「A room's avatar switch」). It never speaks in another
/// agent's account or another person's.
pub async fn speaking(
  receiver: &Receiver,
  key: &str,
  agent: &str,
  chat_id: i64,
  asked: crate::listings::Asked,
) -> Result<Speaking, String> {
  let designated = match crate::receiver::wake::agents::registered(receiver, agent).await {
    Ok(Some(designated)) => designated,
    Ok(None) => return Ok(Speaking::Voiceless(Voiceless::Unlisted)),
    Err(_) => return Ok(Speaking::Voiceless(Voiceless::Unread)),
  };
  if receiver.refused_voices().get(&(agent.to_owned(), chat_id, key.to_owned())).is_some() {
    return Ok(Speaking::Voiceless(Voiceless::Refused));
  }

  let said = receiver.roads().room_of(key, chat_id).await?;
  let identity = said
    .or_else(|| receiver.roads().last_said(key, chat_id))
    .flatten()
    .and_then(|room| room.identity);

  let avatar_on = receiver.roads().avatar_on(chat_id).await;
  // One gone from the room holds neither the service's voice nor its own there.
  let gone = crate::receiver::standings::gone(receiver.db(), chat_id, key)
    .await
    .map_err(|why| why.detail)?
    .iter()
    .any(|name| name == agent);

  if !gone && identity.is_some_and(|identity| designated.holds(key, identity)) {
    return Ok(match added::reading_voice(receiver.roads(), key, chat_id).await? {
      Some(ChatVoice::HumanAvatar) if !avatar_on => Speaking::Voiceless(Voiceless::AvatarOff),
      voice => Speaking::Service(voice),
    });
  }

  // An agent with an account on the service speaks through it where that stands among the room's members, and
  // where the members are not known: it goes in a person's account only where its own is known not to be there.
  let holds_one = designated.holds_on(key);

  match crate::receiver::wake::agents::account_in_room(receiver, key, agent, chat_id, asked).await? {
    Some(true) => return Ok(Speaking::Own),
    None if holds_one => return Ok(Speaking::Own),
    _ => {}
  }

  Ok(match designated.owner_account {
    None => Speaking::Voiceless(Voiceless::NoOwner),
    Some(_) if !avatar_on => Speaking::Voiceless(Voiceless::AvatarOff),
    Some(account) => Speaking::Owners(account),
  })
}

/// The voice an agent's send to a room goes in, its typing mark among them, as `speaking` decides it; why where it
/// has none there, which leaves the request as it was.
pub async fn voice_of(
  receiver: &Receiver,
  road: &Road,
  agent: &str,
  chat_id: i64,
  request: &mut ChatSendRequest,
  asked: crate::listings::Asked,
) -> Result<(), Unvoiced> {
  let Road::Service(key) = road else { return Ok(()) };

  let unread = |said| Unvoiced {
    said,
    lasting: false,
  };
  let speaking = speaking(receiver, key, agent, chat_id, asked).await.map_err(unread)?;

  speak_as(receiver, agent, speaking, request).await.map_err(|why| Unvoiced {
    said: voiceless(agent, chat_id, why),
    lasting: why != Voiceless::Unread,
  })
}

// The request put in the voice `speaking` decided; why where the agent has none, which leaves it as it was.
async fn speak_as(
  receiver: &Receiver,
  agent: &str,
  speaking: Speaking,
  request: &mut ChatSendRequest,
) -> Result<(), Voiceless> {
  match speaking {
    Speaking::Own => {
      request.speaker = Some(agent.to_owned());
      request.mode = None;
    }
    Speaking::Service(voice) => request.mode = voice,
    Speaking::Owners(account) => {
      request.mode = Some(ChatVoice::HumanAvatar);
      request.account_id = Some(account);
    }
    Speaking::Voiceless(why) => return Err(why),
  }

  name_owners_account(receiver, agent, request).await
}

// An agent's send the service under `key` turned down: where it was the account itself that was refused, the
// voice is closed there and who is in the room is looked at again. Whether it was.
async fn turned_down(
  receiver: &Receiver,
  key: &str,
  agent: &str,
  request: &ChatSendRequest,
  why: &NotSaid,
) -> bool {
  let refused = why.refuses_account() && request.send.kind() != ChatVerb::Typing;

  if refused {
    crate::receiver::standings::refused(receiver, request.room_id, key, agent).await;
  }

  refused
}

/// An agent's send in a person's voice names the account that owns the agent, where it names none of its own
/// (docs/receiver.md, 「A room's chat providers」); every other send is left as it is. An agent whose registration
/// names no owner account has no person's voice, so such a send of its is refused, saying why.
pub async fn in_its_owners_account(
  receiver: &Receiver,
  agent: &str,
  request: &mut ChatSendRequest,
) -> Result<(), String> {
  name_owners_account(receiver, agent, request)
    .await
    .map_err(|why| voiceless(agent, request.room_id, why))
}

async fn name_owners_account(
  receiver: &Receiver,
  agent: &str,
  request: &mut ChatSendRequest,
) -> Result<(), Voiceless> {
  if request.mode == Some(ChatVoice::HumanAvatar)
    && request.speaker.is_none()
    && request.account_id.is_none()
  {
    let listed = receiver.agents().await.ok();

    request.account_id = crate::receiver::wake::agents::owner_among(listed.as_ref(), agent);

    if request.account_id.is_none() {
      return Err(match &listed {
        None => Voiceless::Unread,
        Some(listed) if listed.agents.iter().all(|one| one.name != agent) => Voiceless::Unlisted,
        Some(_) => Voiceless::NoOwner,
      });
    }
  }

  Ok(())
}
