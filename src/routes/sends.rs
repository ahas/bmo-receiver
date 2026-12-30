//! A send asked of the running receiver (docs/api.md, 「Sends」; docs/chat-mcp.md, 「How a call runs」):
//! a picture or an album, a file or an album of files, a reaction, a pin, a sticker or a fair draw, carried on the
//! receiver's own lines as the agent the asker names, on the road the round names — since a sending tool's process
//! and a shell's hold none of them — and the verbs the road a room is answered on performs.
//!
//! Words go into a room as a `say` of the agent's own round (docs/messages.md, 「What an agent can send back」):
//! an act holding words — a line, a voice note, words said aloud, a picture or a file with a caption — asked in
//! its agent's own round for the room its round works in or any other room the agent answers goes straight there
//! through the round's own gates, and every other send is handed to the room's supervisor as an order, whose round
//! there takes it up in its own round, and nothing goes out on that call. A live talk's session asking into its own
//! room needs no round: its words go straight there while the talk stands. Once it is over, a `say` or `speak`
//! goes out written and any other send outside a round is refused. A send an agent asks into a room its
//! quiet round works in is refused before any of these, which no room's words opened and which holds only
//! agent-only rows. A send the round puts straight into a room, words or a picture or a file, is held while words
//! a person said there are unread by the round's program, stopped with their lines; a `speak` whose line a live
//! talk can hold is held instead and answered with them.

use std::sync::Arc;

use axum::{
  body::Bytes,
  extract::{Path, RawQuery, State},
  http::StatusCode,
};
use bmo_chat_client::ChatSend;
use serde::Deserialize;
use serde_json::{Value, json};

use receiver_codes::{SendRefusal, SupervisorRefusal, held_back};
use receiver_policy::chat_round::CHAT_ROUND;
use receiver_policy::fill_marks;
use room_calls::line::NO_ROOM;
use room_calls::reach::Reach;
use room_calls::sends::{Act, Asked, Asker};

use super::{Answered, Served, query, read, refused};
use crate::chat::conversation::Look;
use crate::chat::conversation::Saying;
use crate::chat::cut_off;
use crate::chat::handed;
use crate::chat::live;
use crate::chat::output_language::{self, OutputLanguages};
use crate::chat::owner_order;
use crate::chat::prompt;
use crate::chat::quiet_round;
use crate::chat::relays::{self, Relay};
use crate::chat::spoken::{self, Unspoken};
use crate::chat::talk_handdown::{self, Told};
use crate::chat::talk_review::{self, Kind, Trace};
use crate::chat::work_results;
use crate::form::outgoing;
use crate::now_ms;
use crate::receiver::Receiver;
use crate::receiver::wake::agents;
use crate::roads::Road;
use crate::verbs::room_files::Asking;
use crate::verbs::sends::Sends;
use crate::verbs::{VerbError, draws, messages};

// Whose word a room's file named in this send into `chat` goes on, `named` being the owner's message and `item`
// the item of work the call names.
async fn asking(
  receiver: &Receiver,
  asker: &Asker,
  chat: i64,
  named: Option<i64>,
  item: Option<i64>,
) -> Asking {
  if asker.job {
    Asking::Job
  } else if owner_order::owners(receiver, asker, named).await {
    Asking::Owner
  } else if let Some(item) = item {
    Asking::Work {
      item,
      left: work_results::left_for(receiver, item, chat).await,
    }
  } else {
    Asking::Round
  }
}

// Holds a send of the asker's round into `chat`, asked at `asked_at`, while words a person said there are unread by its program: the
// refusal, those words in the lines a push shows them as.
async fn unread_there(
  receiver: &Receiver,
  asker: &Asker,
  chat: i64,
  asked_at: i64,
) -> Result<(), Unspoken> {
  let agent = asker.agent_name.as_deref().map(str::trim).filter(|agent| !agent.is_empty());
  let (Some(runner), Some(agent), Some(round_chat)) = (receiver.runner(), agent, handed::round_room(asker))
  else {
    return Ok(());
  };
  let look = Look::Send { asked_at };
  let words = runner.unread_words(agent, asker.session.as_deref(), round_chat, chat, look).await;

  if words.is_empty() {
    return Ok(());
  }

  let (lines, _) = prompt::lines_in_order(receiver, &words, &[], &[]).await.map_err(|why| why.detail)?;

  Err(
    SendRefusal::NewWords {
      room: chat,
      words: lines.join("\n"),
    }
    .into(),
  )
}

// The words a `speak` into a talk meets unread, which hold its line rather than refuse it: their numbers, those
// of bare agreement left out, and their lines.
async fn met_unread(
  receiver: &Receiver,
  asker: &Asker,
  chat: i64,
  talk: &live::Talk,
  called_at: i64,
) -> Result<(Vec<i64>, String), String> {
  let agent = talk.supervisor.as_str();
  let (Some(runner), Some(round_chat)) = (receiver.runner(), handed::round_room(asker)) else {
    return Ok(Default::default());
  };
  // A line already with a chat service cannot be held, so words still heard are waited for there.
  let wait_heard = receiver.roads().answering(chat, None).await? != Some(Road::Record);
  let look = Look::Speak { wait_heard };
  let mut words = runner.unread_words(agent, asker.session.as_deref(), round_chat, chat, look).await;

  // Words printed to the agent before this call was made are words it was written past.
  words.retain(|word| {
    !talk.floor.bare(word.message_id) && !talk.floor.was_printed(word.message_id, Some(called_at))
  });

  if words.is_empty() {
    return Ok(Default::default());
  }

  let (lines, _) = prompt::lines_in_order(receiver, &words, &[], &[]).await.map_err(|why| why.detail)?;

  Ok((words.iter().map(|word| word.message_id).collect(), lines.join("\n")))
}

// The sends of a picture or a file that holds no words, held as words are.
fn held_for_unread(sends: Sends, receiver: &Receiver, asker: &Asker, chat: i64, asked_at: i64) -> Sends {
  let (receiver, asker) = (receiver.clone(), asker.clone());

  sends.held_by(Arc::new(move || {
    let (receiver, asker) = (receiver.clone(), asker.clone());

    Box::pin(async move { unread_there(&receiver, &asker, chat, asked_at).await.map_err(|why| why.why) })
  }))
}

// One send that holds no words carried as its asker, answering the lines it said, or those lines with the refusal
// it ended in.
async fn carried(receiver: &Receiver, asked: &Asked, asked_at: i64) -> Result<Vec<String>, VerbError> {
  let Asked { asker, act } = asked;
  let chat = asker.room.ok_or_else(|| VerbError::Refused(NO_ROOM.to_owned()))?;
  let sends = Sends::new(receiver.clone(), asker.agent_name.clone(), asker.via.clone());

  match act {
    Act::Photo(input) => {
      let pictures: Vec<messages::Picture> = input
        .pictures
        .iter()
        .map(|picture| messages::Picture {
          url: picture.url.clone(),
          label: picture.label.clone(),
        })
        .collect();

      let reach = reach(receiver, asker).await?;

      let asking = asking(receiver, asker, chat, input.owner_message, input.item).await;

      let sends = held_for_unread(sends, receiver, asker, chat, asked_at);

      messages::photo(&reach, &sends, receiver.data_root(), chat, &pictures, input.reply_to, &asking).await
    }
    Act::File(input) => {
      let files: Vec<messages::SendFile> = input
        .files
        .iter()
        .map(|file| messages::SendFile {
          path: file.path.clone(),
          name: file.name.clone(),
        })
        .collect();

      let reach = reach(receiver, asker).await?;

      let asking = asking(receiver, asker, chat, input.owner_message, input.item).await;

      let sends = held_for_unread(sends, receiver, asker, chat, asked_at);

      messages::file(&reach, &sends, receiver.data_root(), chat, &files, input.reply_to, &asking).await
    }
    Act::React(input) => messages::react(&sends, chat, input.message, &input.emoji).await,
    Act::Pin(input) => messages::pin(&sends, chat, input.message, input.unpin).await,
    Act::Sticker(input) => messages::sticker(&sends, chat, &input.emoji, input.reply_to).await,
    Act::RandomDraw(input) => draws::draw(&sends, chat, &input.request(), asker.via.as_deref()).await,
    // Words are never carried: `sends` sends them in the round's own room or hands them before it comes here.
    Act::Say(_) | Act::Talk(_) | Act::Voice(_) | Act::Speak(_) | Act::Brief(_) => Err(VerbError::Refused(
      "words go into a room with a say of the agent's own round".to_owned(),
    )),
  }
}

// Holds the written words of an act, a line or a caption, to the message language of the agent saying them.
fn in_message_language(languages: OutputLanguages, act: &Act, closings: &str) -> Result<(), SendRefusal> {
  let (text, as_is) = match act {
    Act::Say(input) => (Some(input.text.as_str()), &input.as_is),
    Act::Photo(input) => (input.caption.as_deref(), &input.as_is),
    Act::File(input) => (input.caption.as_deref(), &input.as_is),
    Act::Voice(input) => (input.caption.as_deref(), &input.as_is),
    Act::Speak(input) => (Some(input.text.as_str()), &input.as_is),
    _ => return Ok(()),
  };
  let Some(text) = text.filter(|text| !text.trim().is_empty()) else { return Ok(()) };
  let Some(language) = languages.message else { return Ok(()) };

  match room_calls::output_language::foreign(language, text, as_is, closings) {
    None => Ok(()),
    Some(sentence) => Err(SendRefusal::OutputLanguage {
      language: language.code().to_owned(),
      sentence,
    }),
  }
}

// Holds a sound file to the voice language of the agent sending it, by what it is told the sound says, since the
// receiver hears none of it.
fn in_voice_language(languages: OutputLanguages, act: &Act, closings: &str) -> Result<(), SendRefusal> {
  let Act::Voice(input) = act else { return Ok(()) };
  let Some(language) = languages.voice else { return Ok(()) };
  let code = language.code().to_owned();
  let filled = |words: &Option<String>| words.clone().filter(|words| !words.trim().is_empty());
  let Some(transcript) = filled(&input.transcript) else {
    return Err(SendRefusal::VoiceUntranscribed { language: code });
  };
  let foreign = [Some(transcript), filled(&input.said)]
    .into_iter()
    .flatten()
    .find_map(|words| room_calls::output_language::foreign(language, &words, &input.as_is, closings));

  match foreign {
    None => Ok(()),
    Some(sentence) => Err(SendRefusal::SpokenLanguage {
      language: code,
      sentence,
    }),
  }
}

// One act holding words, asked by the agent's own round for a room its words go straight into: its send built as
// the tool asked it, and put into the room through the round's own gates, which carry everything that follows the
// room's answer going out (docs/messages.md, 「What an agent can send back」). The lines the room is answered with,
// and the refusal where the message stands without its file.
async fn said(
  receiver: &Receiver,
  asked: &Asked,
  silent: bool,
  called_at: i64,
) -> Result<(Vec<String>, Option<String>), Unspoken> {
  let Asked { asker, act } = asked;
  let chat = asker.room.ok_or_else(|| NO_ROOM.to_owned())?;
  let agent = asker
    .agent_name
    .as_deref()
    .map(str::trim)
    .filter(|agent| !agent.is_empty())
    .ok_or_else(|| "no agent's round asks this send".to_owned())?;
  let round_chat = handed::round_room(asker).ok_or_else(|| NO_ROOM.to_owned())?;
  let runner = receiver.runner().ok_or_else(|| "no conversations stand to say anything".to_owned())?;

  let languages = output_language::of(receiver, agent).await;

  let closings = &receiver.deployment().words.closings;

  in_message_language(languages, act, closings)?;
  in_voice_language(languages, act, closings)?;

  let (words, send, reply_to, via, spoken, mut lines) = match act {
    Act::Say(input) => (
      input.text.clone(),
      None,
      input.reply_to,
      input.via.clone().or_else(|| asker.via.clone()),
      None,
      vec![],
    ),
    Act::Speak(input) => (
      input.text.clone(),
      None,
      input.reply_to,
      input.via.clone().or_else(|| asker.via.clone()),
      match silent {
        true => None,
        false => Some(spoken::Spoken {
          called_at: Some(called_at),
          ..spoken::said_aloud(
            receiver,
            agent,
            chat,
            input,
            languages.voice,
            (asker.session.clone(), asker.began),
          )
          .await?
        }),
      },
      vec![],
    ),
    Act::Voice(input) => {
      let reach = reach(receiver, asker).await.map_err(|why| why.to_string())?;
      let audio = reach
        .carried(&input.path)
        .map_err(|why| format!("{} is no file on this machine: {why}", input.path))?;
      let caption = input.caption.as_deref().map(outgoing).filter(|caption| !caption.trim().is_empty());
      let said = input.said.as_deref().or(input.caption.as_deref()).map(outgoing).unwrap_or_default();
      let send = ChatSend::Voice {
        audio,
        transcript: input.transcript.as_deref().map(outgoing),
        caption: caption.clone(),
        said: said.clone(),
      };

      (
        said,
        Some(send),
        input.reply_to,
        input.via.clone().or_else(|| asker.via.clone()),
        None,
        vec![],
      )
    }
    Act::Photo(input) => {
      let reach = reach(receiver, asker).await.map_err(|why| why.to_string())?;
      let pictures: Vec<messages::Picture> = input
        .pictures
        .iter()
        .map(|picture| messages::Picture {
          url: picture.url.clone(),
          label: picture.label.clone(),
        })
        .collect();
      let caption = input.caption.as_deref().map(outgoing);
      let asking = asking(receiver, asker, chat, input.owner_message, input.item).await;
      let (send, lines) =
        messages::album(&reach, receiver.data_root(), chat, &pictures, caption.clone(), &asking)
          .await
          .map_err(|why| why.to_string())?;

      (
        caption.unwrap_or_default(),
        Some(send),
        input.reply_to,
        input.via.clone().or_else(|| asker.via.clone()),
        None,
        lines,
      )
    }
    Act::File(input) => {
      let reach = reach(receiver, asker).await.map_err(|why| why.to_string())?;
      let sends = Sends::new(receiver.clone(), asker.agent_name.clone(), asker.via.clone());
      let limit = sends.file_limit(chat).await.map_err(|why| why.to_string())?;
      let files: Vec<messages::SendFile> = input
        .files
        .iter()
        .map(|file| messages::SendFile {
          path: file.path.clone(),
          name: file.name.clone(),
        })
        .collect();
      let caption = input.caption.as_deref().map(outgoing);
      let asking = asking(receiver, asker, chat, input.owner_message, input.item).await;
      let send = messages::files_album(
        &reach,
        receiver.data_root(),
        chat,
        &files,
        caption.clone(),
        &asking,
        limit.as_ref(),
      )
      .await
      .map_err(|why| why.to_string())?;

      (
        caption.unwrap_or_default(),
        Some(send),
        input.reply_to,
        input.via.clone().or_else(|| asker.via.clone()),
        None,
        vec![],
      )
    }
    // A spoken talk is asked by its words alone and goes to the room's supervisor, never straight out.
    Act::Talk(_) => return Err("a spoken talk is handed to the room's supervisor".to_owned().into()),
    Act::Brief(_) => return Err("a briefing is made by its own act".to_owned().into()),
    other => return Err(format!("{} holds no words to say", other.tool()).into()),
  };

  // A line the talk can hold is held for unread words; every other send is refused for them.
  let talk = spoken
    .as_ref()
    .and_then(|_| receiver.live_talks().floor_in(chat, agent))
    .filter(|talk| talk.floor.told());
  let (unread, came) = match &talk {
    Some(talk) => met_unread(receiver, asker, chat, talk, called_at).await?,
    None => {
      unread_there(receiver, asker, chat, called_at).await?;
      Default::default()
    }
  };

  let printed = unread.clone();
  let sent = runner
    .say(
      agent,
      asker.session.as_deref(),
      round_chat,
      chat,
      Saying {
        words,
        send,
        reply_to,
        via,
        spoken,
        unread,
      },
    )
    .await
    // Once given to the room, only a hold for newer words is traced, where it is made (`chat::reply`).
    .map_err(|why| Unspoken { code: None, why })?;

  match (&talk, sent.message_id) {
    (Some(talk), _) if sent.held => {
      let (printed, came) = match came.is_empty() {
        true => talk.floor.latest().map(|(part, words)| (vec![part], words)).unwrap_or_default(),
        false => (printed, came),
      };

      lines.push(held_call(talk, &printed, &came));
    }
    (_, Some(message)) => lines.push(fill_marks(
      &CHAT_ROUND.said.line,
      &[("room", &chat.to_string()), ("id", &message.to_string())],
    )),
    _ => lines.push(CHAT_ROUND.live_lane.held_dropped.clone()),
  }

  Ok((lines, sent.unattached))
}

// A `speak` that ended before it was given to the room, traced on the agent's live talk there.
async fn trace_refused(receiver: &Receiver, asked: &Asked, why: &Unspoken) {
  let Asked {
    asker,
    act: Act::Speak(_),
  } = asked
  else {
    return;
  };
  let Some(((room, agent), code)) = asker.room.zip(asker.agent_name.as_deref()).zip(why.code) else {
    return;
  };
  let Some(talk) = receiver.live_talks().talk_in(room, agent.trim()) else {
    return;
  };
  let refused = Trace {
    room,
    talk: &talk.key,
    line: None,
    kind: Kind::Refused,
    code,
    numbers: &[],
  };

  talk_review::trace(receiver.db(), refused).await;
}

/// The answer naming the lines held in a talk and what came, `words` being the messages `came` prints: the agent
/// is then taken to know both.
pub fn held_call(talk: &live::Talk, words: &[i64], came: &str) -> String {
  let held = talk.floor.held();

  talk.floor.show(&held);
  talk.floor.printed(words, now_ms());
  fill_marks(&CHAT_ROUND.live_lane.held_call, &[("lines", &live::held_items(&held)), ("words", came)])
}

// The words of an act the talk's session tells in the working session's place.
fn words_to_tell(act: &Act) -> Option<Told<'_>> {
  let (how, words, about, urgent) = match act {
    Act::Say(input) => ("say", &input.text, &input.about, input.urgent),
    Act::Speak(input) => ("speak", &input.text, &input.about, input.urgent),
    _ => return None,
  };
  let about = about.as_deref().unwrap_or_default().trim();

  Some(Told {
    how,
    words,
    about,
    urgent,
  })
}

// The talk's session told of a picture or a file that went into its room; the send stands whether or not it is.
async fn tell_sent(receiver: &Receiver, asked: &Asked) {
  let (what, words) = match &asked.act {
    Act::Photo(input) => ("a picture", input.caption.as_deref()),
    Act::File(input) => ("a file", input.caption.as_deref()),
    Act::Voice(input) => ("a voice note", input.said.as_deref().or(input.caption.as_deref())),
    _ => return,
  };
  let Some((room, agent)) = asked.asker.room.zip(asked.asker.agent_name.as_deref()) else {
    return;
  };

  if let Err(why) = talk_handdown::sent(receiver, room, agent.trim(), what, words.unwrap_or_default()).await
  {
    eprintln!("chat {room}: the talk's session was not told of {what} sent there: {}", why.detail);
  }
}

// The acts whose words a round can say itself.
fn says_words(act: &Act) -> bool {
  matches!(act, Act::Say(_) | Act::Speak(_) | Act::Voice(_) | Act::Photo(_) | Act::File(_))
}

// Whether the words of the asker's own round go straight into the room the act names: the room its round works
// in, or any room the asker's own agent answers. Only another supervisor's room is handed.
async fn goes_direct(receiver: &Receiver, asked: &Asked) -> bool {
  let Asked { asker, act } = asked;

  if !says_words(act) {
    return false;
  }

  let Some(chat) = asker.room else { return false };

  handed::goes_direct(receiver, asker, chat).await.unwrap_or(false)
}

// How far the asker of a send reaches on this machine: the reach of the account the supervisor it names acts as,
// which is the one rule every call that names a path is judged by (docs/room-files.md, 「Tools that take a
// path」). A send whose asker names no supervisor acts as no account and is refused, reaching nothing.
async fn reach(receiver: &Receiver, asker: &Asker) -> Result<Reach, VerbError> {
  super::supervisors::reach(receiver, asker.agent_name.as_deref())
    .await
    .map_err(|why| VerbError::Refused(why.error))
}

// Why a supervisor of one room may not send to the room the asker names; none where it may, or no such supervisor
// asks. A registration that cannot be read sends nothing.
async fn held_elsewhere(receiver: &Receiver, asker: &Asker) -> Option<String> {
  let agent = asker.agent_name.as_deref().map(str::trim).filter(|agent| !agent.is_empty())?;

  match agents::bound_room(receiver, agent).await {
    Ok(Some(own)) if asker.room != Some(own) => Some(
      SupervisorRefusal::RoomBound {
        supervisor: agent.to_owned(),
        room: own,
      }
      .to_string(),
    ),
    Ok(_) => None,
    Err(why) => Some(why.to_string()),
  }
}

// One send handed to the room's supervisor, answering the line saying so and the order's number. A line asking
// for an answer back from a round of another room waits on the order for that answer.
async fn handed(receiver: &Receiver, asked: &Asked) -> Result<serde_json::Value, VerbError> {
  let Asked { asker, act } = asked;
  let chat = asker.room.ok_or_else(|| VerbError::Refused(NO_ROOM.to_owned()))?;
  let refused = |why: crate::receiver::NotReceived| VerbError::Refused(why.to_string());
  let agent = handed::supervisor(receiver, asker, chat).await.map_err(refused)?;

  // An answer wanted back in another room would carry the words of a supervisor of one room out of it.
  if let Act::Say(input) = act
    && input.reply
    && handed::round_room(asker).is_some_and(|asking| asking != chat)
    && let Some(room) = agents::bound_room(receiver, &agent).await.map_err(refused)?
  {
    return Err(VerbError::Refused(
      SupervisorRefusal::RoomBound {
        supervisor: agent,
        room,
      }
      .to_string(),
    ));
  }

  let handing = handed::hand(receiver, asker, &agent, chat, &handed::asked(asker, act))
    .await
    .map_err(refused)?;
  let mut lines = vec![handing.line()];

  if let Act::Say(input) = act
    && input.reply
    && let Some(asking) = handed::round_room(asker).filter(|asking| *asking != chat)
    && relays::wait_on_order(receiver.db(), chat, asking, handing.id, &input.text)
      .await
      .map_err(VerbError::Store)?
      == Relay::Dropped
  {
    lines.push(handed::relay_dropped());
  }

  Ok(json!({ "lines": lines, "handed": handing.id }))
}

// Every answer of a send leaves through here: one stopped on purpose is no refusal, its sentence the last line.
fn answered(mut said: Value) -> Answered {
  let stopped = said["refusal"]
    .as_str()
    .and_then(|why| Some((why.to_owned(), held_back(why)?.to_owned())));

  if let Some((why, code)) = stopped
    && let Some(answer) = said.as_object_mut()
  {
    answer.remove("refusal");
    answer.insert("stopped".to_owned(), code.into());

    if let Some(lines) = answer.get_mut("lines").and_then(Value::as_array_mut) {
      lines.push(why.into());
    }
  }

  super::answered(said)
}

pub async fn sends(State(served): State<Served>, body: Bytes) -> Answered {
  let received = crate::now_ms();
  let mut asked = read::<Asked>(&body)?;
  let receiver: Receiver = (*served.receiver).clone();

  if let Some(refusal) = cut_off::overtaken(&receiver, &asked.asker).await {
    return answered(json!({ "lines": [], "refusal": refusal }));
  }

  if let Some(refusal) = held_elsewhere(&receiver, &asked.asker).await {
    return answered(json!({ "lines": [], "refusal": refusal }));
  }

  if let Some(phrase) = asked.act.absent_as_is() {
    let refusal = SendRefusal::AsIsAbsent {
      phrase: phrase.to_owned(),
    };

    return answered(json!({ "lines": [], "refusal": refusal.to_string() }));
  }

  if let Some((list, phrase)) = asked.act.absent_noise() {
    let refusal = SendRefusal::NoiseAbsent {
      list: list.to_owned(),
      phrase: phrase.to_owned(),
    };

    return answered(json!({ "lines": [], "refusal": refusal.to_string() }));
  }

  if let Act::Brief(input) = &asked.act {
    let answer = if asked.asker.job || !handed::own_round(&receiver, &asked.asker) {
      json!({
        "lines": [],
        "refusal": "a briefing is made only in the agent's own round: call brief from a round working in the room \
                    of its line",
      })
    } else {
      match crate::chat::briefing::briefed(&receiver, &asked.asker, input).await {
        Ok(lines) => json!({ "lines": lines }),
        Err(refusal) => json!({ "lines": [], "refusal": refusal }),
      }
    };

    return answered(answer);
  }

  if let Some(refusal) = quiet_round::refused(&receiver, &asked.asker).await {
    return answered(json!({ "lines": [], "refusal": refusal }));
  }

  // A room a live talk stands in is spoken in by the talk's session: with the exchange on the working session's
  // words are that session's to tell, and with it off they go out written.
  let beside = talk_handdown::beside(&receiver, &asked.asker);

  if beside.is_some_and(|setup| setup.exchange)
    && let Some(told) = words_to_tell(&asked.act)
    && let Some((room, agent)) = asked.asker.room.zip(asked.asker.agent_name.as_deref())
  {
    return answered(match talk_handdown::handed_down(&receiver, room, agent.trim(), told).await {
      Ok(line) => json!({ "lines": [line] }),
      Err(why) => json!({ "lines": [], "refusal": why.detail }),
    });
  }

  let own_round = handed::own_round(&receiver, &asked.asker);
  let own_talk = handed::own_talk(&asked.asker);
  let talk_over = own_talk.is_some_and(|room| !spoken::said_live(&receiver, room));

  // Words nothing else takes up once their talk is over still go out, written.
  if !own_round
    && talk_over
    && !matches!(asked.act, Act::Say(_) | Act::Speak(_))
    && let Some((room, agent)) = own_talk.zip(asked.asker.agent_name.as_deref())
  {
    let refusal = SendRefusal::NoRound {
      agent: agent.trim().to_owned(),
      room,
    };

    return answered(json!({ "lines": [], "refusal": refusal.to_string() }));
  }

  // A talk's session says its words without a round, as if its room had set the send off.
  let talking = own_talk.filter(|_| !own_round && asked.act.holds_words() && says_words(&asked.act));

  if let Some(room) = talking {
    asked.asker.by = Some(format!("chat:{room}"));
  }

  let in_round = own_round || talking.is_some();

  // A supervisor's own line to its room is its answer; anything else it sends there is sent with its tools.
  if in_round
    && !matches!(asked.act, Act::Say(_))
    && (!asked.act.holds_words() || goes_direct(&receiver, &asked).await)
    && let Some(room) = asked.asker.room
    && let Some(agent) = asked.asker.agent_name.as_deref()
  {
    match crate::federation::supervisors::tools_barred(&receiver, room, agent).await {
      Ok(None) => {}
      Ok(Some(refusal)) => return answered(json!({ "lines": [], "refusal": refusal })),
      Err(why) => return answered(json!({ "lines": [], "refusal": why.to_string() })),
    }
  }

  if in_round && asked.act.holds_words() && goes_direct(&receiver, &asked).await {
    let exchange = beside.is_some_and(|setup| setup.exchange);
    let silent =
      beside.is_some_and(|setup| !setup.exchange) || (talk_over && matches!(asked.act, Act::Speak(_)));
    let going = receiver.sends().going();
    // A caller that stops waiting drops this request, and a line said aloud may wait its turn for longer.
    let delivery = tokio::spawn(async move {
      let _going = going;

      match said(&receiver, &asked, silent, received).await {
        Ok((lines, refusal)) => {
          if exchange {
            tell_sent(&receiver, &asked).await;
          }

          match refusal {
            Some(refusal) => json!({ "lines": lines, "refusal": refusal }),
            None => json!({ "lines": lines }),
          }
        }
        Err(why) => {
          // With the exchange off this is the working session's line, none of the talk's.
          if !silent {
            trace_refused(&receiver, &asked, &why).await;
          }

          json!({ "lines": [], "refusal": why.why })
        }
      }
    });

    return answered(match delivery.await {
      Ok(said) => said,
      Err(why) => json!({ "lines": [], "refusal": why.to_string() }),
    });
  }

  if !own_round || asked.act.holds_words() {
    return answered(match handed(&receiver, &asked).await {
      Ok(said) => said,
      Err(why) => json!({ "lines": [], "refusal": why.to_string() }),
    });
  }

  let said = match carried(&receiver, &asked, received).await {
    Ok(lines) => json!({ "lines": lines }),
    Err(VerbError::Partly { lines, refusal }) => json!({ "lines": lines, "refusal": refusal }),
    Err(why) => json!({ "lines": [], "refusal": why.to_string() }),
  };

  answered(said)
}

#[derive(Deserialize, Default)]
struct CanBody {
  #[serde(default)]
  via: Option<String>,
}

pub async fn can(State(served): State<Served>, Path(room): Path<i64>, raw: RawQuery) -> Answered {
  let asked = query::<CanBody>(raw)?;
  let receiver: Receiver = (*served.receiver).clone();
  let sends = Sends::new(receiver.clone(), None, asked.via.clone());

  match sends.answering_can(room).await {
    Ok(can) => super::answered(json!({ "items": can, "more": false })),
    Err(VerbError::Refused(why)) => Err(refused(StatusCode::CONFLICT, "conflict", &why)),
    Err(why) => Err(refused(StatusCode::CONFLICT, "conflict", &why.to_string())),
  }
}
