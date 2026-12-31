//! The ways into a talk of several (docs/messages.md, 「The talk of several」): an invitation that wakes nobody, and
//! a link whose guest speaks and hears and reaches nothing else.

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

use bmo_chat_client::ChatCapability;
use bmo_receiver::chat::around::Around;
use bmo_receiver::chat::runner::Runner;
use bmo_receiver::chat::{restart, talk_lane};
use bmo_receiver::config::Sound;
use bmo_receiver::group_talk::{self, udp};
use bmo_receiver::sound_udp::{Limits, SoundUdp};
use receiver_ports::gate::Audience;

use crate::integration::common::helpers::{timings, until};
use crate::integration::common::peer::{LOOPBACK, Offering};
use crate::integration::common::queue::{TOKEN, post};
use crate::integration::common::units::{AGENT, OWNERS_ACCOUNT};
use crate::integration::group_talks::{GUEST, NEVER, OTHER, ROOM, STRANGER, Talk, talk, talk_ending};

pub(crate) const ADDRESS: &str = "https://console.test";

pub(crate) async fn invite(
  on: &Talk,
  open: &Value,
  account: i64,
  address: Option<&str>,
) -> (StatusCode, Value) {
  let path = format!("/rooms/{ROOM}/group-talks/{}/invites", open["groupTalk"]["talkId"]);

  post(&on.front, &path, json!({ "account": account, "address": address })).await
}

async fn accept(on: &Talk, message: &Value, account: i64, name: &str) -> (StatusCode, Value) {
  let path = format!("/rooms/{ROOM}/live-invites/{message}/seats");

  post(&on.front, &path, json!({ "account": account, "name": name })).await
}

// A guest's call: no account, the seat's secret in its header.
async fn asked(on: &Talk, method: Method, path: &str, secret: &str, body: Value) -> (StatusCode, Value) {
  let request = Request::builder()
    .method(method)
    .uri(path)
    .header("authorization", format!("Bearer {TOKEN}"))
    .header("content-type", "application/json")
    .header("talk-seat", secret)
    .body(Body::from(body.to_string()))
    .unwrap();
  let response = on.front.routes.clone().oneshot(request).await.unwrap();
  let status = response.status();
  let answer = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();

  (status, serde_json::from_slice(&answer).unwrap_or(Value::Null))
}

pub(crate) async fn sits(on: &Talk, token: &str, name: &str, secret: &str) -> (StatusCode, Value) {
  let path = format!("/talk-links/{token}/seats");

  asked(on, Method::POST, &path, secret, json!({ "name": name })).await
}

pub(crate) async fn says(on: &Talk, token: &str, guest: &Value, text: &str) -> (StatusCode, Value) {
  let part = |name: &str, value: &str| {
    format!("--line\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
  };
  let heard = json!({ "type": "part", "id": 1, "text": text, "from": 0, "to": 33_600, "more": false, "timings": {}, "speaker": null });
  let body = format!(
    "{}--line\r\ncontent-disposition: form-data; name=\"file\"; filename=\"part.wav\"\r\n\
     content-type: audio/wav\r\n\r\nRIFF-sound\r\n--line--\r\n",
    part("part", &heard.to_string()),
  );
  let request = Request::post(format!("/talk-links/{token}/seats/{}/parts", guest["seat"]))
    .header("authorization", format!("Bearer {TOKEN}"))
    .header("content-type", "multipart/form-data; boundary=line")
    .header("talk-seat", guest["secret"].as_str().unwrap())
    .body(Body::from(body))
    .unwrap();
  let response = on.front.routes.clone().oneshot(request).await.unwrap();
  let status = response.status();
  let answer = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();

  (status, serde_json::from_slice(&answer).unwrap_or(Value::Null))
}

pub(crate) async fn link(on: &Talk, open: &Value, account: i64) -> (StatusCode, Value) {
  let path = format!("/rooms/{ROOM}/group-talks/{}/links", open["groupTalk"]["talkId"]);

  post(&on.front, &path, json!({ "account": account })).await
}

#[tokio::test]
async fn an_invitation_is_a_seated_persons_wakes_nobody_and_lets_in_only_while_the_talk_stands() {
  let on = talk(NEVER).await;
  let open = on.start(OWNERS_ACCOUNT, "Dana").await;

  on.rests().await;

  assert_eq!(invite(&on, &open, STRANGER, Some(ADDRESS)).await.0, StatusCode::FORBIDDEN);
  assert_eq!(invite(&on, &open, GUEST, Some(ADDRESS)).await.0, StatusCode::FORBIDDEN);

  let sent = on.session.carried().len();
  let (status, invited) = invite(&on, &open, OWNERS_ACCOUNT, Some(ADDRESS)).await;

  assert_eq!(status, StatusCode::OK, "{invited}");

  // A restart that reads the room unread wakes no one on it.
  let receiver = on.front.receiver();
  let unread = r#"INSERT INTO "chat_reads" ("chat_id", "last_read_message_id") VALUES ($1, 1)
       ON CONFLICT ("chat_id") DO UPDATE SET "last_read_message_id" = 1"#;

  on.scratch.run(unread, vec![ROOM.into()]).await;
  talk_lane::recover(&receiver).await.unwrap();

  let after =
    Runner::new(receiver.clone(), std::sync::Arc::new(Around::new(receiver.clone())), timings(), AGENT);

  restart::resume_backlog(&receiver, &after).await.unwrap();
  until("nothing left working", || after.idle() && !on.session.working()).await;

  assert_eq!(on.session.carried().len(), sent);

  let message = invited["messageId"].clone();

  assert_eq!(accept(&on, &message, STRANGER, "Finn").await.0, StatusCode::FORBIDDEN);

  let (status, theirs) = accept(&on, &message, GUEST, "Evan").await;

  assert_eq!(status, StatusCode::OK, "{theirs}");

  receiver.group_talks().forget(ROOM);
  group_talk::recover(&receiver).await.unwrap();
  on.scratch
    .run(r#"UPDATE "group_talks" SET "ended_at" = 1 WHERE "chat_id" = $1"#, vec![ROOM.into()])
    .await;
  receiver.group_talks().forget(ROOM);

  assert_eq!(accept(&on, &message, GUEST, "Evan").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_room_reads_external_while_a_guest_sits_in_its_talk() {
  let on = talk(NEVER).await;
  let receiver = on.front.receiver();
  let audience = || bmo_receiver::audience::audience(&receiver, ROOM, AGENT);

  on.chat.cans.lock().unwrap().insert(ChatCapability::MemberList);
  on.chat.relisting(ROOM, vec![]);

  for account in [OWNERS_ACCOUNT, GUEST] {
    on.web.placing(&account.to_string(), 1);
  }

  let open = on.start(OWNERS_ACCOUNT, "Dana").await;

  on.rests().await;
  assert_eq!(audience().await, Audience::Internal);

  let (_, made) = link(&on, &open, OWNERS_ACCOUNT).await;
  let (status, guest) = sits(&on, made["token"].as_str().unwrap(), "Gil", "").await;

  assert_eq!(status, StatusCode::OK, "{guest}");
  assert_eq!(audience().await, Audience::External);
}

// An outsider is offered public addresses alone, of which a road on the loopback address has none.
#[tokio::test]
async fn a_guest_s_offer_is_answered_by_no_private_address() {
  let on = talk(NEVER).await;
  let open = on.start(OWNERS_ACCOUNT, "Dana").await;

  on.rests().await;

  let (_, made) = link(&on, &open, OWNERS_ACCOUNT).await;
  let (status, guest) = sits(&on, made["token"].as_str().unwrap(), "Gil", "").await;

  assert_eq!(status, StatusCode::OK, "{guest}");

  let road = SoundUdp::bind(&Sound::default(), Limits::default(), Some(LOOPBACK)).await.unwrap();
  let receiver = on.front.receiver();
  let talk_id = open["groupTalk"]["talkId"].as_i64().unwrap();

  receiver.hold_sound_udp(road);

  let offered = async |seat: &Value, account: i64| {
    let seat = u32::try_from(seat.as_u64().unwrap()).unwrap();
    let offer = Offering::new(2).await.offer;

    udp::offer(&receiver, ROOM, talk_id, seat, account, &offer).await["udp"].clone()
  };

  assert_eq!(offered(&guest["seat"], OWNERS_ACCOUNT).await, "none");
  assert_eq!(offered(&open["seat"], OWNERS_ACCOUNT).await, "answer");
}

#[tokio::test]
async fn a_guest_speaks_on_its_own_seat_and_reaches_no_other() {
  let on = talk(NEVER).await;
  let open = on.start(OWNERS_ACCOUNT, "Dana").await;

  on.rests().await;
  assert_eq!(link(&on, &open, GUEST).await.0, StatusCode::FORBIDDEN);

  let (status, made) = link(&on, &open, OWNERS_ACCOUNT).await;

  assert_eq!(status, StatusCode::OK, "{made}");

  let token = made["token"].as_str().unwrap().to_owned();
  let kept = r#"SELECT "hash" FROM "group_talk_links""#;

  assert!(!on.scratch.texts(kept).await.contains(&token));
  assert_eq!(sits(&on, &token, "Two\nlines", "").await.0, StatusCode::BAD_REQUEST);

  let (status, guest) = sits(&on, &token, "Gil", "").await;

  assert_eq!(status, StatusCode::OK, "{guest}");
  // Seated again on its own secret, as a socket opening does: the supervisors are told of one coming in.
  let secret = guest["secret"].as_str().unwrap();

  assert_eq!(sits(&on, &token, "Gil", secret).await.0, StatusCode::OK);

  let state = on.scratch.texts(r#"SELECT "state" FROM "group_talks""#).await;

  assert_eq!(state[0].matches("Gil joined the talk.").count(), 1);
  assert!(guest["groupTalk"].get("absent").is_none());
  assert!(guest["groupTalk"]["seats"][0].get("agentName").is_none());

  let words = "Ari, what is on today";
  let (status, heard) = says(&on, &token, &guest, words).await;

  assert_eq!(status, StatusCode::OK, "{heard}");
  assert_eq!(heard.as_object().unwrap().keys().collect::<Vec<_>>(), ["messageId"]);
  on.rests().await;
  assert_eq!(on.lines_saying(words).await, 1);

  let theirs = r#"SELECT COUNT(*)::text FROM "messages" WHERE "sender_name" = 'Gil' AND "sender_id" IN
      (SELECT "sender_id" FROM "provider_users" WHERE "user_id" LIKE 'voice:%')"#;

  assert_eq!(on.scratch.texts(theirs).await, ["1"]);

  // A guest being heard holds the supervisors' voices back, and only its own secret says so.
  let heard = format!("/talk-links/{token}/seats/{}/hearing", guest["seat"]);
  let on_air = json!({ "on": true });

  assert_eq!(asked(&on, Method::PUT, &heard, "wrong", on_air.clone()).await.0, StatusCode::FORBIDDEN);
  assert_eq!(
    asked(&on, Method::PUT, &heard, guest["secret"].as_str().unwrap(), on_air).await.0,
    StatusCode::OK
  );

  let secret = guest["secret"].as_str().unwrap();
  let own = format!("/talk-links/{token}/seats/{}", guest["seat"]);
  let deafened = json!({ "deafened": true });
  let (status, answer) = asked(&on, Method::PUT, &own, secret, deafened.clone()).await;
  let seats = answer["groupTalk"]["seats"].as_array().unwrap_or_else(|| panic!("{status} {answer}"));
  let deaf: Vec<&Value> = seats.iter().filter(|seat| seat["deafened"] == true).collect();

  assert_eq!(deaf.len(), 1, "{answer}");
  assert_eq!((&deaf[0]["seat"], &deaf[0]["muted"]), (&guest["seat"], &json!(false)), "{answer}");

  // Another seat, with the guest's own secret.
  let other = format!("/talk-links/{token}/seats/{}", open["seat"]);
  let muted = json!({ "muted": true });

  assert_eq!(asked(&on, Method::PUT, &other, secret, muted.clone()).await.0, StatusCode::FORBIDDEN);
  assert_eq!(asked(&on, Method::PUT, &other, secret, deafened).await.0, StatusCode::FORBIDDEN);
  assert_eq!(asked(&on, Method::DELETE, &other, secret, json!({})).await.0, StatusCode::FORBIDDEN);

  let supervisor = open["groupTalk"]["seats"]
    .as_array()
    .unwrap()
    .iter()
    .find(|seat| seat["agentName"] == OTHER)
    .unwrap();
  let path = format!("/talk-links/{token}/seats/{}", supervisor["seat"]);

  assert_eq!(asked(&on, Method::PUT, &path, secret, muted).await.0, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_link_lets_nobody_in_once_closed_full_or_over_and_guests_keep_no_talk_alive() {
  let on = talk_ending().await;
  let open = on.start(OWNERS_ACCOUNT, "Dana").await;
  let (_, first) = link(&on, &open, OWNERS_ACCOUNT).await;
  let token = first["token"].as_str().unwrap().to_owned();

  for number in 0..receiver_policy::chat_round::CHAT_ROUND.group_lane.guests_most {
    assert_eq!(sits(&on, &token, &format!("Guest {number}"), "").await.0, StatusCode::OK);
  }

  assert_eq!(sits(&on, &token, "One more", "").await.0, StatusCode::CONFLICT);

  let path = format!("/rooms/{ROOM}/group-talks/{}/links/{}", open["groupTalk"]["talkId"], first["linkId"]);
  let closed = asked(&on, Method::DELETE, &path, "", json!({ "account": OWNERS_ACCOUNT })).await;

  assert_eq!(closed.0, StatusCode::OK, "{}", closed.1);
  assert_eq!(sits(&on, &token, "Late", "").await.0, StatusCode::NOT_FOUND);
  assert_eq!(
    on.front
      .receiver()
      .group_talks()
      .state(ROOM)
      .unwrap()
      .seats
      .iter()
      .filter(|seat| seat.guest.is_some() && !seat.out)
      .count(),
    0
  );

  let (_, second) = link(&on, &open, OWNERS_ACCOUNT).await;
  let token = second["token"].as_str().unwrap().to_owned();

  assert_eq!(sits(&on, &token, "Gil", "").await.0, StatusCode::OK);

  let mine = on.seat_path(&open, &open["seat"]);
  let left = asked(&on, Method::DELETE, &mine, "", json!({ "account": OWNERS_ACCOUNT })).await;

  assert_eq!(left.0, StatusCode::OK, "{}", left.1);
  until("the talk's end", || !on.front.receiver().group_talks().stands(ROOM)).await;
  assert_eq!(sits(&on, &token, "Late", "").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_room_with_an_outside_messenger_is_posted_the_link_and_the_record_keeps_no_token() {
  let on = talk(NEVER).await;

  on.scratch
    .run(
      r#"INSERT INTO "room_providers" ("chat_id", "provider", "place") VALUES ($1, 'road-a', 0)"#,
      vec![ROOM.into()],
    )
    .await;

  let open = on.start(OWNERS_ACCOUNT, "Dana").await;

  assert_eq!(invite(&on, &open, OWNERS_ACCOUNT, None).await.0, StatusCode::BAD_REQUEST);
  assert_eq!(
    invite(&on, &open, OWNERS_ACCOUNT, Some("javascript:alert(1)")).await.0,
    StatusCode::BAD_REQUEST
  );

  let (status, invited) = invite(&on, &open, OWNERS_ACCOUNT, Some(ADDRESS)).await;

  assert_eq!(status, StatusCode::OK, "{invited}");

  let token = invited["link"]["token"].as_str().unwrap();
  let url = format!("{ADDRESS}/talk/{token}");
  let posted: Vec<String> =
    on.chat.sent().iter().map(|send| serde_json::to_string(send).unwrap()).collect();

  assert_eq!(posted.iter().filter(|send| send.contains(&url)).count(), 1, "{posted:?}");

  let sql = r#"SELECT COUNT(*)::text FROM "messages" WHERE "text" LIKE '%/talk/%'"#;

  assert_eq!(on.scratch.texts(sql).await, ["0"]);
}

#[tokio::test]
async fn a_guest_is_told_a_talk_over_apart_from_a_link_closed() {
  let on = talk(NEVER).await;
  let open = on.start(OWNERS_ACCOUNT, "Dana").await;
  let (_, closed) = link(&on, &open, OWNERS_ACCOUNT).await;
  let (_, standing) = link(&on, &open, OWNERS_ACCOUNT).await;
  let path =
    format!("/rooms/{ROOM}/group-talks/{}/links/{}", open["groupTalk"]["talkId"], closed["linkId"]);
  let mine = json!({ "account": OWNERS_ACCOUNT });

  assert_eq!(asked(&on, Method::DELETE, &path, "", mine).await.0, StatusCode::OK);
  assert_eq!(sits(&on, standing["token"].as_str().unwrap(), "Gil", "").await.0, StatusCode::OK);

  let left = json!({ "account": OWNERS_ACCOUNT, "chosen": true });
  let seat = on.seat_path(&open, &open["seat"]);

  assert_eq!(asked(&on, Method::DELETE, &seat, "", left).await.0, StatusCode::OK);

  for (link, code) in [(&standing, "no-talk"), (&closed, "no-link")] {
    let path = format!("/talk-links/{}", link["token"].as_str().unwrap());
    let (status, refused) = asked(&on, Method::GET, &path, "", Value::Null).await;

    assert_eq!((status, refused["code"].as_str()), (StatusCode::NOT_FOUND, Some(code)), "{refused}");
  }
}
