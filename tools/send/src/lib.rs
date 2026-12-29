//! The sends the agents make into rooms, the entries of the `send` tool (docs/chat-mcp.md, 「Its entries」;
//! 「How a call runs」): a line said into a room, a picture or an album, a file or an album of files, a voice
//! note, words said aloud, a reaction, a pin, a sticker and a fair draw. Words go into a room only as a `say` of
//! the agent's own round: the receiver sends them straight into a room that round's agent answers and hands them
//! to the supervisor of any other. Every entry asks the
//! running receiver for the send, as the `bmo` commands doing the same sends ask it. A call reads its line
//! afresh from the session's record and refuses one its agent's reset overtook before it asks anything, and
//! reaches each unit where the record's data root names it (docs/chat-mcp.md, 「How a call runs」).

use serde_json::Value;

use room_calls::{
  bot::Service,
  line::{Line, NO_ROOM, UNNAMED_ROOM},
  sends::{
    Act, Asker, BriefInput, FileInput, HeldLineInput, PhotoInput, PinInput, RandomDrawInput, ReactInput,
    SayInput, SpeakInput, StickerInput, TalkReportInput, Unsent, VoiceClaimInput, VoiceInput, ask,
    claim_voice, decide_held, report_talk,
  },
};
use tool_call::{Answer, Entry, Handed, Session, answer_calls, input_schema};

// A send reaches past this machine into a room, takes nothing away, and a second call sends a second time.
const REACHES_OUT: &[(&str, bool)] = &[("open_world", true)];

/// Every entry the executable answers, as its manifest declares them.
pub const ENTRIES: &[Entry] = &[
  Entry::bound(
    "say",
    "Say words into a room: straight out into the room this round answers or any other room you answer; a room another supervisor answers gets them as a handed order. Always name the room with `chat`, this round's own included. Where a live talk's own session answers the room, `about` helps it and may be left out.",
    "say.json",
    input_schema::<SayInput>,
    REACHES_OUT,
  ),
  Entry::bound(
    "photo",
    "Send a picture, or several as one album.",
    "photo.json",
    input_schema::<PhotoInput>,
    REACHES_OUT,
  ),
  Entry::bound(
    "file",
    "Send a file from this machine, or several as one album. Sounds a person is to choose among go one file per call, each with a `caption` that opens with its number.",
    "file.json",
    input_schema::<FileInput>,
    REACHES_OUT,
  ),
  Entry::bound(
    "voice",
    "Send an OGG/Opus voice note from this machine: straight out into the room this round answers or any other room you answer; a room another supervisor answers gets it as a handed order. Always name the room with `chat`, this round's own included.",
    "voice.json",
    input_schema::<VoiceInput>,
    REACHES_OUT,
  ),
  Entry::bound(
    "speak",
    "Say your own words aloud as a voice note in your own voice. The manual says how words are written for the ear and when `spoken` and `language` are sent. Where a live talk's own session answers the room and you are not that session, `about` helps it and may be left out; that session never writes it.",
    "speak.json",
    input_schema::<SpeakInput>,
    REACHES_OUT,
  ),
  Entry::bound(
    "voice_claim",
    "Save the voice of a live talk's speaker who says it is theirs, by the message they said it in.",
    "voice_claim.json",
    input_schema::<VoiceClaimInput>,
    REACHES_OUT,
  ),
  Entry::bound(
    "talk_report",
    "In a live talk's own session, once you have answered that you take it on, have your working session do asked work, a correction or a cancel.",
    "talk_report.json",
    input_schema::<TalkReportInput>,
    REACHES_OUT,
  ),
  Entry::bound(
    "held_line",
    "Decide on the lines of yours held unsounded in a live talk: `keep` to let them sound as they stand, `drop` to take them back.",
    "held_line.json",
    input_schema::<HeldLineInput>,
    REACHES_OUT,
  ),
  Entry::bound(
    "brief",
    "Make a voice briefing for your own line: after saying a notice line in a notice round, call with `summary`; for a line to be read aloud with your own script, call in your own round with `full`. Where a round's head says the account hears every notice whole, call `full` after each line with nothing of it left out; `summary` is refused there. `emotion` is one of the voice's words, and a summary carries a one-line `title`. The manual says how words are written for the ear and when `spoken` and `language` are sent.",
    "brief.json",
    input_schema::<BriefInput>,
    REACHES_OUT,
  ),
  Entry::bound(
    "react",
    "Put an emoji reaction on a message, or clear your own.",
    "react.json",
    input_schema::<ReactInput>,
    REACHES_OUT,
  ),
  Entry::bound(
    "pin",
    "Pin a message quietly, or unpin it.",
    "pin.json",
    input_schema::<PinInput>,
    REACHES_OUT,
  ),
  Entry::bound(
    "sticker",
    "Send one of the deployment's stickers by its emoji.",
    "sticker.json",
    input_schema::<StickerInput>,
    REACHES_OUT,
  ),
  Entry::bound(
    "random_draw",
    "Make a fair draw, post its result and seed in the room, and answer with the result.",
    "random_draw.json",
    input_schema::<RandomDrawInput>,
    REACHES_OUT,
  ),
];

// What the receiver said of a send: its lines, those of one stopped on purpose, or those it said before the
// refusal with the refusal last.
fn said(answered: Result<Vec<String>, Unsent>) -> Answer {
  match answered {
    Ok(lines) => Answer::text(lines.join("\n")),
    Err(Unsent::Stopped { lines }) => Answer::text(lines.join("\n")),
    Err(Unsent::Unreached(why)) => Answer::failure(why),
    Err(unsent) => Answer::refusal(unsent.lines().join("\n")),
  }
}

/// One send asked of the running receiver as the call's line, in the room the call names, on
/// the road the round names for that room alone. A line naming no agent is asked as the session's holder, in no
/// round.
async fn send(
  receiver: &Service,
  line: &Line,
  holder: &str,
  chat: Option<i64>,
  via: Option<String>,
  act: Act,
) -> Answer {
  let Some(chat) = chat else { return Answer::refusal(UNNAMED_ROOM) };
  let room = line.room(chat);
  let mut asker = Asker::of_line(line, Some(&room));

  if via.is_some() {
    asker.via = via;
  }

  if asker.agent_name.is_none() && !holder.is_empty() {
    asker.agent_name = Some(holder.to_owned());
    asker.by = None;
  }

  said(ask(receiver, &room_calls::sends::Asked { asker, act }).await)
}

/// One call of an entry, by its name, with its arguments, answered through the units the record's data root
/// reaches.
pub async fn call(session: &Session, name: &str, arguments: Value) -> Answer {
  let receiver = Service::of(&session.data_root);
  let line = Line::of(&session.line_variables());

  let asked = async {
    Ok::<Answer, Answer>(match name {
      "say" => {
        let input: SayInput = tool_call::arguments(name, arguments)?;

        send(&receiver, &line, &session.holder_name, input.chat, input.via.clone(), Act::Say(input)).await
      }
      "photo" => {
        let input: PhotoInput = tool_call::arguments(name, arguments)?;

        send(&receiver, &line, &session.holder_name, input.chat, input.via.clone(), Act::Photo(input)).await
      }
      "file" => {
        let input: FileInput = tool_call::arguments(name, arguments)?;

        send(&receiver, &line, &session.holder_name, input.chat, input.via.clone(), Act::File(input)).await
      }
      "voice" => {
        let input: VoiceInput = tool_call::arguments(name, arguments)?;

        send(&receiver, &line, &session.holder_name, input.chat, input.via.clone(), Act::Voice(input)).await
      }
      "speak" => {
        let input: SpeakInput = tool_call::arguments(name, arguments)?;

        send(&receiver, &line, &session.holder_name, input.chat, input.via.clone(), Act::Speak(input)).await
      }
      "voice_claim" => {
        let input: VoiceClaimInput = tool_call::arguments(name, arguments)?;
        let Some(chat) = input.chat.or(line.chat) else { return Ok(Answer::refusal(NO_ROOM)) };
        let asker = Asker::of_line(&line, Some(&line.room(chat)));

        match claim_voice(&receiver, &asker, chat, &input).await {
          Ok(()) => Answer::text("The voice is saved.".to_owned()),
          Err(why) => said(Err(why)),
        }
      }
      "talk_report" => {
        let input: TalkReportInput = tool_call::arguments(name, arguments)?;
        let Some(chat) = input.chat.or(line.chat) else { return Ok(Answer::refusal(NO_ROOM)) };
        let asker = Asker::of_line(&line, Some(&line.room(chat)));

        match report_talk(&receiver, &asker, chat, &input).await {
          Ok(()) => Answer::text("Handed to the working session.".to_owned()),
          Err(why) => said(Err(why)),
        }
      }
      "held_line" => {
        let input: HeldLineInput = tool_call::arguments(name, arguments)?;
        let Some(chat) = input.chat.or(line.chat) else { return Ok(Answer::refusal(NO_ROOM)) };
        let asker = Asker::of_line(&line, Some(&line.room(chat)));

        match decide_held(&receiver, &asker, chat, &input).await {
          Ok(lines) => Answer::text(lines.join("\n")),
          Err(why) => said(Err(why)),
        }
      }
      "brief" => {
        let input: BriefInput = tool_call::arguments(name, arguments)?;

        send(&receiver, &line, &session.holder_name, input.chat, None, Act::Brief(input)).await
      }
      "react" => {
        let input: ReactInput = tool_call::arguments(name, arguments)?;

        send(&receiver, &line, &session.holder_name, input.chat, input.via.clone(), Act::React(input)).await
      }
      "pin" => {
        let input: PinInput = tool_call::arguments(name, arguments)?;

        send(&receiver, &line, &session.holder_name, input.chat, input.via.clone(), Act::Pin(input)).await
      }
      "sticker" => {
        let input: StickerInput = tool_call::arguments(name, arguments)?;

        send(
          &receiver,
          &line,
          &session.holder_name,
          input.chat,
          input.via.clone(),
          Act::Sticker(input),
        )
        .await
      }
      "random_draw" => {
        let input: RandomDrawInput = tool_call::arguments(name, arguments)?;

        send(
          &receiver,
          &line,
          &session.holder_name,
          input.chat,
          input.via.clone(),
          Act::RandomDraw(input),
        )
        .await
      }
      other => Answer::failure(format!("this executable holds no entry {other}")),
    })
  };

  asked.await.unwrap_or_else(|refused| refused)
}

/// One request answered: a call of an entry by its full name, resource requests answered as a tool that serves
/// none, and any other kind refused.
pub async fn answer(handed: Handed) -> Result<Value, String> {
  answer_calls(handed, ENTRIES, |session, name, arguments| async move {
    call(&session, &name, arguments).await
  })
  .await
}
