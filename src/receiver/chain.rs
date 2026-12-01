//! The delegation chain's word on the chat services a supervisor's account may use (docs/wake.md, 「Who reaches the
//! session」): one judgement, asked afresh each time, for every way a supervisor reaches a chat service through the
//! receiver: the words that would wake it, the answer its turn writes and the sends its tools make.

use super::Receiver;
use super::wake::agents::registered;
use crate::roads::Road;

/// Why the chain keeps the account a supervisor's registration names from the chat service a road carries: the
/// account may not use it, or the chain could not be read. None for no account, for the record's own road, and
/// where the chain lets the account use the service.
pub async fn bars(receiver: &Receiver, account: Option<i64>, road: &Road) -> Option<String> {
  let account = account?;
  let Road::Service(service) = road else {
    return None;
  };

  match receiver.units().web.chat_services_of(account).await {
    Ok(offered) if offered.holds(service) => None,
    Ok(_) => Some(format!("the delegation chain does not let account {account} use {service}")),
    Err(why) => Some(format!("the delegation chain could not be read for account {account}: {why}")),
  }
}

/// Why the chain keeps an agent, by its name, from the chat service a road carries, as `bars` judges the account
/// its registration names; a registration that cannot be read keeps it out as the chain would.
pub async fn bars_agent(receiver: &Receiver, agent: &str, road: &Road) -> Option<String> {
  if !matches!(road, Road::Service(_)) {
    return None;
  }

  match registered(receiver, agent).await {
    Ok(found) => bars(receiver, found.and_then(|designated| designated.owner_account), road).await,
    Err(why) => Some(format!("the registration of {agent} could not be read: {why}")),
  }
}
