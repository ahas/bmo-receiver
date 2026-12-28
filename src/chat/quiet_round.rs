//! The refusal of a send an agent asks into a room it is to put no words in: while its quiet round works there
//! (docs/bmo-window.md, 「Quiet instruction」), a round no room's words opened that holds only agent-only rows, a
//! record the agent reads; and from the send that closes its session (docs/api.md, 「Sends」).

use receiver_codes::SendRefusal;
use room_calls::sends::Asker;

use super::handoff::ClosingSend;
use crate::receiver::Receiver;

/// The refusal of a send the agent's session asks into a room its quiet round works in, or into the room its
/// closing send is attached to; none for an asker naming no agent or no room, or a job's send.
pub async fn refused(receiver: &Receiver, asker: &Asker) -> Option<String> {
  let agent = asker.agent_name.as_deref().map(str::trim).filter(|agent| !agent.is_empty())?;
  let room = asker.room?;

  if asker.job {
    return None;
  }

  if receiver
    .runner()
    .is_some_and(|runner| runner.in_quiet_round(agent, asker.session.as_deref(), room))
  {
    return Some(
      SendRefusal::Quiet {
        agent: agent.to_owned(),
        room,
      }
      .to_string(),
    );
  }

  let (session, began) = asker.session.as_deref().zip(asker.began)?;

  match ClosingSend::of(receiver, session).await {
    Ok(mark) => (mark == Some(ClosingSend { room, began })).then(|| {
      SendRefusal::Closing {
        agent: agent.to_owned(),
        room,
      }
      .to_string()
    }),
    Err(why) => Some(why),
  }
}
