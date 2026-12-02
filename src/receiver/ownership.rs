//! The one decision of whose a handed-over line is (docs/messages.md, 「The archive」). A room read through a
//! person's own messenger account files the agent's avatar lines and that person's words under one and the same
//! number (docs/receiver.md, 「A room read through a person's account」), so the sender alone can never say whose
//! a line is: the decision reads what is known of the line itself, in the one order below, and the kept row
//! carries its verdict as the agent's name. Every reading that afterwards asks whose a kept line is reads that
//! mark (`docs/wake.md`, 「Who reaches the session」), never a sender's number.

use bmo_chat_client::ChatVoice;

use super::{Context, Inbound, NotReceived, Receiver, Room};
use crate::one;
use crate::roads::Road;
use crate::roads::added::voice_key;
use crate::store::Fault;

/// The key an account's record identity stands under, beside an agent's name (docs/receiver.md, 「Console rooms
/// and accounts」).
const ACCOUNT_KEY: &str = "account:";

/// Whether a line handed over to the receiver is one of the agent's own, in this order:
///
/// - a line that came in on the record road — put in on the console, or by a program, for a person — is that
///   person's, whatever it begins with and whatever the room's identity is; the name tag is read on lines a chat
///   service hands over, never on these;
/// - a line standing under no sender at all is one the chat service put in the room itself and nobody's words;
/// - a line a chat service read in the agent's avatar voice is the agent's where it stands under a number the
///   road files an agent's words under: the room's identity, or the number this road gave one of the platform's
///   agents. No voice decides on its own, for a service that reads every line of a person's account in that voice
///   says nothing of who spoke, and a line under any other number is whoever's messenger numbered it, whatever
///   voice it came in;
/// - a line standing under the room's identity — the number the room's road files the agent's words under
///   (`docs/receiver.md`, 「Identity, and reaching the owner」) — is the agent's, its name tag among the registered
///   agents' being its mark, and is that person's where the room reads through that person's own account and that
///   identity is one of their own numbers, the person's number being what such a room answers as its identity;
/// - a line standing under any other number is the agent's where that number is the one this road gave one of the
///   platform's agents, and otherwise whoever's messenger numbered it, which is a person's.
///
/// A name tag is read on a line under the identity alone: the tag marks which agent's words a line under that
/// number holds, and a tag typed by a member of a group, or by a stranger, marks nothing.
pub async fn is_agents_own(
  receiver: &Receiver,
  inbound: &Inbound,
  context: &Context,
  room: Room,
) -> Result<bool, NotReceived> {
  // 1. The record's own road carries a person's words and none else: the agent's lines stand in the record from
  //    its own sends and the receiver's own lines, never from a hand-over here.
  if matches!(Road::of(&inbound.via), Road::Record) {
    return Ok(false);
  }

  let Some(sender) = inbound.sender_id else {
    // 2. A line the chat service put in its own room carries no sender and says nothing of its own.
    return Ok(false);
  };

  // 3. The avatar voice is the agent speaking in behind a person's account, read where the line also stands
  //    under a number the road files an agent's words under. The voice alone decides nothing: a service that
  //    hands over every line it reads through a person's account in that voice tells nothing of its own with it,
  //    and a member's line under the member's own number stays theirs however the service read it.
  if inbound.mode.as_deref().is_some_and(|voice| Some(voice) == avatar_voice().as_deref())
    && (Some(sender) == room.identity || agent_of_number(receiver, &inbound.via, sender).await?.is_some())
  {
    return Ok(true);
  }

  if Some(sender) == room.identity {
    // 4. The name tag is the chat service's mark of an agent's line, read where the line stands under the number
    //    the agent's words go under there, and nowhere a member of a room could borrow it.
    let tags = super::wake::agents::name_tags(receiver).await;
    let typed = context.spoken_text.as_deref().unwrap_or(&inbound.text);

    if super::wake::agents::tag_beginning(&tags, typed).is_some() {
      return Ok(true);
    }

    // 5. Such a room's identity is the account's own number, which is the number the room's agents' lines are
    //    filed under there: a line under it that carries neither the avatar voice nor a tag is the person's. That
    //    the number is one a person speaks under is not read off the room or the account but off the record and
    //    the web unit together, the same reading the mending of misfiled rows asks.
    if inbound.reader_account.is_some() && a_persons_number(receiver, sender).await? {
      return Ok(false);
    }

    // 6. Else the room's own number is the number of the agent's own voice, the account the road sends through
    //    where the service reads the room with one of its own, and the lines that voice speaks there stay the
    //    agent's however the room was read.
    return Ok(true);
  }

  // 7. Any other number is the agent's where this road gave it to one of the platform's agents — a room with
  //    several answerers files each under the number its own account has there — and a person's everywhere else.
  Ok(agent_of_number(receiver, &inbound.via, sender).await?.is_some())
}

/// The voice key of the agent's avatar voice, as rows and hand-overs name it.
pub fn avatar_voice() -> Option<String> {
  voice_key(ChatVoice::HumanAvatar)
}

/// The voice key of the person's own voice, which a room is never answered by.
pub fn reader_voice() -> Option<String> {
  voice_key(ChatVoice::HumanReader)
}

/// Whether a number is one a person speaks under: the deployment's owner's own number, a number the record holds
/// as an account's identity, or a sender the web unit links to a user — the readings of a person the receiver has
/// by name, to which an agent's own number answers none. This is the one reading the decision of whose a line is
/// and the mending of misfiled rows both ask (`docs/messages.md`, 「The archive」). A messenger number is a
/// person's only where one of the three says so: the receiver holds no route of its own for which number an
/// account it reads through stands under on that chat service.
pub async fn a_persons_number(receiver: &Receiver, number: i64) -> Result<bool, Fault> {
  if number == receiver.deployment().owner_id {
    return Ok(true);
  }

  let held = one(
    receiver.db(),
    r#"SELECT 1 AS "one" FROM "provider_users" WHERE "user_id" LIKE $1 AND "sender_id" = $2 LIMIT 1"#,
    vec![format!("{ACCOUNT_KEY}%").into(), number.into()],
  )
  .await?;

  if held.is_some() {
    return Ok(true);
  }

  Ok(
    receiver
      .units()
      .web
      .user_of_sender(number)
      .await
      .ok()
      .flatten()
      .is_some_and(|user| !user.trim().is_empty()),
  )
}

/// Which registered agent a road files its words under `number`, where it gave that agent the number
/// (`docs/store.md`, 「The record」: one number stands under one user id of one chat service, so a person never
/// wears an agent's number on the road they both speak in). None where the road gave the number to nobody, or to
/// a person, or to a name the agency no longer registers.
pub async fn agent_of_number(receiver: &Receiver, via: &str, number: i64) -> Result<Option<String>, Fault> {
  let held = one(
    receiver.db(),
    r#"SELECT "user_id" FROM "provider_users" WHERE "provider" = $1 AND "sender_id" = $2 LIMIT 1"#,
    vec![via.into(), number.into()],
  )
  .await?;
  let Some(user_id) = held.and_then(|row| row.try_get::<String>("", "user_id").ok()) else {
    return Ok(None);
  };

  Ok(
    super::wake::agents::name_tags(receiver)
      .await
      .into_iter()
      .find(|(agent, _)| *agent == user_id)
      .map(|(agent, _)| agent),
  )
}
