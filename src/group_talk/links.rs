//! The links guests join a talk by (docs/messages.md, 「The talk of several」). Only a link's hash is kept, and a
//! link lets in no one once its talk is over or its maker closed it. A guest sits, speaks and hears, and reads
//! nothing of the room.

use std::fmt::Write;

use sha2::{Digest, Sha256};

use super::{
  Guest, Joined, Refused, Seat, called_in, emptied, go, policy, save, sits_in, sound, standing_talk,
  talk_name,
};
use crate::chat::{live, talk_floor};
use crate::receiver::Receiver;
use crate::roads::Road;
use crate::roads::providers::{self, ActCarriage, Carriage, Carried, Delivery, SaidBy};
use crate::{accounts, now_ms, one};

/// A link as its maker is told it, once.
pub struct Made {
  pub id: i64,
  pub token: String,
}

impl Made {
  /// The page of the console at `address` a guest opens.
  pub fn at(&self, address: &str) -> String {
    format!("{address}/talk/{}", self.token)
  }
}

/// A link that still lets a guest in.
#[derive(Clone, Copy)]
pub struct Open {
  pub id: i64,
  pub room: i64,
  pub talk: i64,
  /// The maker, whose account what the guests' speech costs is put to.
  pub account: i64,
}

/// A guest seated: what a person joining is given, and the secret that alone changes the seat.
pub struct Sat {
  pub joined: Joined,
  pub secret: String,
  pub account: i64,
}

fn secret() -> String {
  hex(&rand::random::<[u8; 32]>())
}

fn hex(bytes: &[u8]) -> String {
  bytes.iter().fold(String::new(), |mut text, byte| {
    let _ = write!(text, "{byte:02x}");

    text
  })
}

fn hashed(text: &str) -> String {
  hex(&Sha256::digest(text.as_bytes()))
}

/// The console's address as a link is made of it: a web address with no query, fragment or blank.
pub fn address(given: &str) -> Option<String> {
  let given = given.trim().trim_end_matches('/');
  let host = given.strip_prefix("https://").or_else(|| given.strip_prefix("http://"))?;
  let plain = !host.is_empty()
    && given.len() <= 200
    && !given.chars().any(|one| one.is_whitespace() || one.is_control() || "?#@".contains(one));

  plain.then(|| given.to_owned())
}

/// The room's outside messengers, the chat services a link is posted to.
pub async fn messengers(receiver: &Receiver, room: i64) -> Result<Vec<String>, Refused> {
  let listed = providers::listed(receiver.db(), receiver.roads(), room).await?;
  let roads = receiver.roads();

  Ok(
    listed
      .providers
      .into_iter()
      .filter(|key| key != Road::Record.key() && roads.chats().road(key).is_some())
      .collect(),
  )
}

/// The invitation's words with the link, posted to the room's messengers and kept nowhere in the record.
pub(super) async fn post(
  receiver: &Receiver,
  (room, message): (i64, i64),
  messengers: &[String],
  name: &str,
  url: &str,
) {
  let words = receiver_policy::fill_marks(&policy().invite_link, &[("name", name), ("url", url)]);
  let delivery = Delivery {
    chat_id: room,
    message_id: message,
    reply_to: None,
    said_by: SaidBy::Room,
    standing: vec![Road::Record.key().to_owned()],
    barred: vec![],
    carried: Carried::words(&words),
    prefix: None,
    quoted_passage: None,
    aloud: false,
  };

  let mut held_back = vec![];

  for key in messengers {
    let took = providers::carry_to(receiver.db(), receiver.roads(), &delivery, key, false).await;

    if took != Carriage::Carried {
      held_back.push(ActCarriage {
        provider: key.clone(),
        took,
      });
    }
  }

  if held_back.is_empty() {
    return;
  }

  match providers::keep_undelivered(receiver.db(), (room, message), &held_back).await {
    Ok(()) => receiver.news().publish(&crate::events::message_changed(room, message)),
    Err(why) => eprintln!("chat {room}: why the link did not go was not kept: {}", why.detail),
  }
}

/// A new link into the talk, made by a person seated in it.
pub async fn make(receiver: &Receiver, room: i64, talk: i64, account: i64) -> Result<Made, Refused> {
  sits_in(receiver, room, account).await?;

  let state = standing_talk(receiver.group_talks(), room, talk)?;

  state.person(account).filter(|seat| seat.sits()).ok_or(Refused::NotSeated)?;

  let token = secret();
  let row = one(
    receiver.db(),
    r#"INSERT INTO "group_talk_links" ("chat_id", "talk_id", "account", "hash", "made_at")
         VALUES ($1, $2, $3, $4, $5) RETURNING "id""#,
    vec![room.into(), talk.into(), account.into(), hashed(&token).into(), now_ms().into()],
  )
  .await?
  .ok_or_else(|| Refused::Unread("the link was not written down".to_owned()))?;

  Ok(Made {
    id: row.try_get("", "id").map_err(crate::Fault::from)?,
    token,
  })
}

/// The link closed by its maker, and the guests it let in taken off their seats.
pub async fn close(
  receiver: &Receiver,
  room: i64,
  talk: i64,
  account: i64,
  link: i64,
) -> Result<(), Refused> {
  let groups = receiver.group_talks().clone();
  let _changing = groups.changing.lock().await;
  let closed = one(
    receiver.db(),
    r#"UPDATE "group_talk_links" SET "closed_at" = COALESCE("closed_at", $5)
       WHERE "id" = $1 AND "chat_id" = $2 AND "talk_id" = $3 AND "account" = $4 RETURNING "id""#,
    vec![link.into(), room.into(), talk.into(), account.into(), now_ms().into()],
  )
  .await?;

  closed.ok_or(Refused::NoLink)?;

  let seated: Vec<u32> = groups
    .state(room)
    .filter(|state| state.id == talk)
    .map(|state| {
      let theirs = |seat: &&Seat| seat.guest.as_ref().is_some_and(|guest| guest.link == link);

      state.people().filter(theirs).map(|seat| seat.id).collect()
    })
    .unwrap_or_default();

  for seat in seated {
    emptied(receiver, room, seat).await?;
  }

  Ok(())
}

/// The link a token names, while it still lets a guest in.
pub async fn open(receiver: &Receiver, token: &str) -> Result<Open, Refused> {
  let row = one(
    receiver.db(),
    r#"SELECT "id", "chat_id", "talk_id", "account" FROM "group_talk_links"
       WHERE "hash" = $1 AND "closed_at" IS NULL"#,
    vec![hashed(token).into()],
  )
  .await?
  .ok_or(Refused::NoLink)?;
  let read = |column: &str| row.try_get::<i64>("", column).map_err(crate::Fault::from);
  let link = Open {
    id: read("id")?,
    room: read("chat_id")?,
    talk: read("talk_id")?,
    account: read("account")?,
  };

  standing_talk(receiver.group_talks(), link.room, link.talk)?;

  Ok(link)
}

// A name goes into the lines a supervisor reads, so it is one short line.
/// Another server's guest's name as this server shows it: what of it fits here.
pub fn shown_name(name: &str) -> String {
  let fitting: String = name
    .trim()
    .chars()
    .filter(|one| !one.is_control() && !matches!(one, '\u{2028}' | '\u{2029}'))
    .take(policy().guest_name_most)
    .collect();

  if fitting.is_empty() { "?".to_owned() } else { fitting }
}

pub fn named(name: &str) -> Result<&str, Refused> {
  let name = name.trim();
  let fits = !name.is_empty()
    && name.chars().count() <= policy().guest_name_most
    && !name.chars().any(|one| one.is_control() || matches!(one, '\u{2028}' | '\u{2029}'));

  if fits { Ok(name) } else { Err(Refused::BadName) }
}

fn holds(seat: &Seat, link: i64, secret: &str) -> bool {
  seat
    .guest
    .as_ref()
    .is_some_and(|guest| guest.link == link && guest.secret == hashed(secret))
}

/// A guest seated by the link under `name`, on the seat its secret holds where it brings one.
pub async fn sit(receiver: &Receiver, token: &str, name: &str, held: Option<&str>) -> Result<Sat, Refused> {
  let groups = receiver.group_talks().clone();
  let _changing = groups.changing.lock().await;
  let link = open(receiver, token).await?;
  let name = named(name)?;
  let state = standing_talk(&groups, link.room, link.talk)?;
  let before = held.and_then(|held| state.seats.iter().find(|seat| holds(seat, link.id, held)));
  let sitting = state.people().filter(|seat| seat.guest.is_some()).count();

  if !before.is_some_and(Seat::sits) && sitting >= policy().guests_most {
    return Err(Refused::Full);
  }

  let (secret, sender) = match (held, before.and_then(|seat| seat.guest.as_ref())) {
    (Some(held), Some(guest)) => (held.to_owned(), guest.sender),
    _ => (secret(), accounts::guest(receiver.db(), name).await?),
  };
  let returning = before.map(|seat| seat.id);
  let (state, seat, order) = groups
    .with(link.room, |group| {
      let seat = returning.unwrap_or_else(|| group.state.next_seat());
      // A guest already sitting opens its socket or reconnects, which is no coming in.
      let came = !group.state.seats.iter().any(|one| one.id == seat && one.sits());

      match group.state.seats.iter_mut().find(|one| one.id == seat) {
        Some(known) => {
          known.out = false;
          name.clone_into(&mut known.name);
        }
        None => group.state.seats.push(Seat {
          id: seat,
          account: None,
          name: name.to_owned(),
          agent: None,
          owner: None,
          muted: false,
          deafened: false,
          out: false,
          left: false,
          heard: None,
          handed: Default::default(),
          events_heard: 0,
          guest: Some(Guest {
            link: link.id,
            secret: hashed(&secret),
            sender,
          }),
        }),
      }

      if came {
        group
          .state
          .events
          .push(receiver_policy::fill_marks(&policy().joined, &[("name", name)]));
      }

      *group.leaving.entry(seat).or_default() += 1;
      group.away.remove(&seat);

      (group.state.clone(), seat, group.order.clone())
    })
    .ok_or(Refused::NoTalk)?;

  save(receiver.db(), &state).await?;

  let talk = talk_name(link.room, state.id, seat);
  let called = called_in(receiver, &state).await;

  // Held under the maker's account, which what it costs is put to; its words are nobody's of the room.
  receiver.live_talks().open_grouped(
    &talk,
    live::Talk {
      key: talk.clone(),
      room: link.room,
      account: link.account,
      supervisor: String::new(),
      sender_id: sender,
      name: name.to_owned(),
      said_by: SaidBy::Room,
      called,
      heard_last: None,
      order,
      floor: talk_floor::Floor::new(false),
    },
  );

  Ok(Sat {
    joined: Joined { state, seat, talk },
    secret,
    account: link.account,
  })
}

/// The link a token names and the guest's seat by it that `secret` holds.
pub async fn seat(receiver: &Receiver, token: &str, seat: u32, secret: &str) -> Result<Open, Refused> {
  let link = open(receiver, token).await?;
  let state = standing_talk(receiver.group_talks(), link.room, link.talk)?;
  let held = state.seats.iter().find(|one| one.id == seat && one.sits()).ok_or(Refused::NoSeat)?;

  if !holds(held, link.id, secret) {
    return Err(Refused::NotOwnSeat);
  }

  Ok(link)
}

/// The guest's own seat muted or deafened, or either lifted, and its web marked as still there.
pub async fn change(
  receiver: &Receiver,
  token: &str,
  seat_id: u32,
  secret: &str,
  muted: Option<bool>,
  deafened: Option<bool>,
) -> Result<Open, Refused> {
  let groups = receiver.group_talks().clone();
  let _changing = groups.changing.lock().await;
  let link = seat(receiver, token, seat_id, secret).await?;
  let name = talk_name(link.room, link.talk, seat_id);

  if muted.is_none() && deafened.is_none() && receiver.live_talks().named(&name).is_none() {
    return Err(Refused::NoTalk);
  }

  let state = groups
    .with(link.room, |group| {
      if let Some(held) = group.state.seats.iter_mut().find(|one| one.id == seat_id) {
        held.muted = muted.unwrap_or(held.muted);
        held.deafened = deafened.unwrap_or(held.deafened);
      }

      if muted == Some(true) {
        sound::hush(group, seat_id);
      }

      group.state.clone()
    })
    .ok_or(Refused::NoTalk)?;

  save(receiver.db(), &state).await?;
  receiver.live_talks().touch(&name, link.account, now_ms());

  Ok(link)
}

/// The guest's seat left.
pub async fn leave(
  receiver: &Receiver,
  token: &str,
  seat_id: u32,
  secret: &str,
  lost: bool,
) -> Result<(), Refused> {
  let groups = receiver.group_talks().clone();
  let _changing = groups.changing.lock().await;
  let link = seat(receiver, token, seat_id, secret).await?;

  go(receiver, link.room, seat_id, lost, false).await
}

/// The link maker and the guest's name where the seat is a guest's.
pub fn sitting(receiver: &Receiver, room: i64, seat: u32) -> Option<(i64, String)> {
  let state = receiver.group_talks().state(room)?;
  let seat = state.seat(seat).filter(|seat| seat.guest.is_some())?;
  let account = receiver.live_talks().named(&talk_name(room, state.id, seat.id))?.account;

  Some((account, seat.name.clone()))
}
