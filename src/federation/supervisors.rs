//! A federated room's supervisors of this server: an account brings its own in where the room and its grants allow,
//! what one may send with tools, and how much one may say in ten minutes.

use std::collections::BTreeSet;

use ::federation::events::{JoinContent, Kind, ProfileContent};
use ::federation::ids::{EventId, Local, RoomId, UserId};
use ::federation::permissions::Permission;
use ::federation::resolve::{Resolution, resolve};

use super::intake::{self, NotTaken};
use super::store;
use crate::group_talk::lines;
use crate::now_ms;
use crate::receiver::Receiver;
use crate::receiver::wake::agents;
use crate::store::Fault;

// The span a supervisor's messages are counted over.
const SPAN_MS: i64 = 10 * 60 * 1000;

fn written(content: impl serde::Serialize) -> Result<serde_json::Value, NotTaken> {
  serde_json::to_value(content).map_err(|why| NotTaken::Store(Fault::new(why.to_string())))
}

/// Brings the supervisor `account` owns into the room and names it in the room here; nothing where it owns none,
/// or the room or the account's grants keep it out.
pub async fn bring(receiver: &Receiver, room: RoomId, chat: i64, account: i64) -> Result<(), NotTaken> {
  let Some(federation) = receiver.federation() else { return Ok(()) };
  let known = resolve(room, &store::events(receiver.db(), room).await?)?;
  let person = UserId::account(account, federation.name.clone())?;
  if !known.state.settings.supervisors_allowed
    || !known.state.permissions(&person).contains(&Permission::BringSupervisor)
  {
    return Ok(());
  }
  let owned = agents::owned_by(receiver, &account.to_string()).await.map_err(|why| {
    NotTaken::Store(Fault::new(format!("account {account}'s supervisor was not read: {why}")))
  })?;
  let Some(agent) = owned else { return Ok(()) };
  let user = match UserId::supervisor(&agent.name, federation.name.clone()) {
    Ok(user) => user,
    Err(why) => {
      eprintln!("bmo-receiver: federated room {room}: the supervisor {} stays out: {why}", agent.name);

      return Ok(());
    }
  };

  let label = agent.call_names.first().unwrap_or(&agent.name).clone();

  enter(receiver, room, &known, (user, person), label).await?;
  crate::receiver::rows::add_supervisor(receiver.db(), chat, &agent.name).await?;
  crate::relations::room_changed(receiver, chat).await;

  Ok(())
}

// A supervisor written into the room as `owner`'s, where it is no member yet.
async fn enter(
  receiver: &Receiver,
  room: RoomId,
  known: &Resolution,
  (user, owner): (UserId, UserId),
  label: String,
) -> Result<(), NotTaken> {
  let Some(federation) = receiver.federation() else { return Ok(()) };

  if !known.state.members.contains_key(&user) {
    let keys = intake::secret_in(federation, known)?.public();
    let join = written(JoinContent {
      keys,
      token: None,
      owner: Some(owner),
    })?;
    intake::emit(receiver.db(), federation, room, user.clone(), Kind::Join, join).await?;
    let profile = written(ProfileContent {
      name: label,
      avatar: None,
    })?;
    intake::emit(receiver.db(), federation, room, user, Kind::ProfileOffer, profile).await?;
  }

  Ok(())
}

/// The supervisor `agent` of `account`'s seated in a talk, written into its room; the room here is left as it is.
pub async fn seated(
  receiver: &Receiver,
  room: RoomId,
  account: i64,
  agent: &str,
  label: &str,
) -> Result<(), NotTaken> {
  let Some(federation) = receiver.federation() else { return Ok(()) };
  let known = resolve(room, &store::events(receiver.db(), room).await?)?;
  let owner = UserId::account(account, federation.name.clone())?;

  if !known.state.settings.supervisors_allowed
    || !known.state.permissions(&owner).contains(&Permission::BringSupervisor)
  {
    return Ok(());
  }

  let user = UserId::supervisor(agent, federation.name.clone())?;

  enter(receiver, room, &known, (user, owner), label.to_owned()).await
}

/// Why a supervisor may not send with tools into the room under `chat`; none where it may, or the room is not
/// federated.
pub async fn tools_barred(receiver: &Receiver, chat: i64, agent: &str) -> Result<Option<String>, NotTaken> {
  let Some(federation) = receiver.federation() else { return Ok(None) };
  let Some(room) = store::room_of(receiver.db(), chat).await? else { return Ok(None) };
  let known = resolve(room, &store::events(receiver.db(), room).await?)?;
  let may = UserId::supervisor(agent, federation.name.clone())
    .is_ok_and(|user| known.state.permissions(&user).contains(&Permission::SupervisorTools));

  Ok((!may).then(|| NotTaken::Denied.to_string()))
}

/// The room's limit of messages in ten minutes where `user`, a supervisor, has written that many.
pub async fn spent(
  receiver_db: &sea_orm::DatabaseConnection,
  room: RoomId,
  user: &UserId,
) -> Result<Option<u32>, NotTaken> {
  if !matches!(user.local(), Local::Supervisor(_)) {
    return Ok(None);
  }
  let all = store::events(receiver_db, room).await?;
  let limit = resolve(room, &all)?.state.settings.supervisor_messages_per_10min;
  let mapped = store::mapped(receiver_db, room).await?;
  let spoken = match store::talk_chat_of(receiver_db, room).await? {
    Some(chat) => lines::messages(receiver_db, chat).await?,
    None => BTreeSet::new(),
  };
  let since = now_ms() - SPAN_MS;
  let mut said = BTreeSet::<(i64, Option<EventId>)>::new();
  for event in &all {
    let body = &event.body;
    if body.kind == Kind::Message && body.sender == *user && body.origin_ts > since {
      let id = event.id()?;
      if mapped.get(&id).is_some_and(|message| spoken.contains(message)) {
        continue;
      }
      // A message of several files is several events and counts once.
      said.insert(mapped.get(&id).map_or((0, Some(id)), |message| (*message, None)));
    }
  }

  Ok((said.len() >= limit as usize).then_some(limit))
}
