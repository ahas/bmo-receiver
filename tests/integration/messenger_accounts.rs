//! A person's messenger account (`docs/receiver.md`, 「A person's messenger account」): a call that acts in a
//! person's own account carries the account they set on that chat service, every other call carries none, a
//! setting that cannot be read stops the call, and the administrator's own account hands his as anyone's does; and
//! the sender that account attaches as on the service is linked to the person beside the call, once a span.

use std::sync::Arc;
use std::time::Duration;

use bmo_chat_client::{
  AttachedQuery, ChatAccountWay, ChatMessengerAccount, ChatSend, ChatSendRequest, ChatVoice,
};
use bmo_receiver::receiver::chain::Messengers;
use bmo_receiver::roads::Roads;
use receiver_ports::chat::{Chat, ChatServices};
use serde_json::json;

use crate::integration::common::Scratch;
use crate::integration::common::queue::{get, post, stood_on};
use crate::integration::common::units::{StandInChat, StandInWeb};

const ROAD: &str = "chat-a";
const ROOM: i64 = -810;
const ADMINISTRATOR: i64 = 1;

fn on_node(node: &str) -> ChatMessengerAccount {
  ChatMessengerAccount {
    mode: ChatAccountWay::Node,
    handle: None,
    node: Some(node.to_owned()),
  }
}

// The roads to one chat service, reading people's messenger accounts from `web`.
fn roads(chat: &Arc<StandInChat>, web: &Arc<StandInWeb>) -> Roads {
  let roads = Roads::new(ChatServices::of([(ROAD.to_owned(), chat.clone() as Arc<dyn Chat>)]));

  roads.with_messengers(Arc::new(Messengers::new(web.clone(), Duration::from_secs(60))));
  roads
}

fn said(account: Option<i64>, mode: Option<ChatVoice>, speaker: Option<&str>) -> ChatSendRequest {
  let mut request = ChatSendRequest::new(
    ROOM,
    ChatSend::Text {
      text: "hello".into(),
      silent: false,
      fold: false,
    },
  );

  request.account_id = account;
  request.mode = mode;
  request.speaker = speaker.map(str::to_owned);
  request
}

#[tokio::test]
async fn a_send_in_a_persons_own_voice_carries_their_messenger_account_and_no_other_send_does() {
  let chat = Arc::new(StandInChat::new(ROAD));
  let web = Arc::new(StandInWeb::new());

  web.administering(&ADMINISTRATOR.to_string());
  web.setting_messenger(7, ROAD, Some(on_node("node-a")));
  web.setting_messenger(ADMINISTRATOR, ROAD, Some(on_node("node-b")));

  let roads = roads(&chat, &web);
  let sends = [
    said(Some(7), Some(ChatVoice::HumanAvatar), None),
    said(Some(7), Some(ChatVoice::HumanReader), None),
    said(Some(7), Some(ChatVoice::BotAccount), None),
    said(Some(7), Some(ChatVoice::HumanAvatar), Some("agent-a")),
    said(Some(8), Some(ChatVoice::HumanAvatar), None),
    said(Some(ADMINISTRATOR), Some(ChatVoice::HumanAvatar), None),
  ];

  for send in &sends {
    roads.send(ROAD, chat.as_ref(), send).await.unwrap();
  }

  let carried: Vec<Option<ChatMessengerAccount>> =
    chat.sent().into_iter().map(|sent| sent.messenger_account).collect();

  assert_eq!(
    carried,
    [
      Some(on_node("node-a")),
      Some(on_node("node-a")),
      None,
      None,
      None,
      Some(on_node("node-b"))
    ],
    "the administrator's own voice goes through the account he set, as anyone's does"
  );
  // A send for a person who set nothing goes out exactly as it was handed.
  assert_eq!(chat.sent()[4], sends[4]);
}

#[tokio::test]
async fn a_messenger_account_that_cannot_be_read_stops_the_call() {
  let chat = Arc::new(StandInChat::new(ROAD));
  let web = Arc::new(StandInWeb::new());

  web.setting_messenger(9, ROAD, None);

  let refused = roads(&chat, &web)
    .send(ROAD, chat.as_ref(), &said(Some(9), Some(ChatVoice::HumanAvatar), None))
    .await;

  assert!(refused.is_err(), "{refused:?}");
  assert!(chat.sent().is_empty());
}

#[tokio::test]
async fn a_listing_and_a_start_carry_the_persons_own_setting_never_the_one_the_caller_names() {
  let scratch = Scratch::new().await;
  let listing =
    Arc::new(StandInChat::new("road-a").contacting(52, "Contact Two", None).canning(&[
      bmo_chat_client::ChatCapability::ContactList,
      bmo_chat_client::ChatCapability::StartChat,
    ]));
  let front = stood_on(&scratch, 0, vec![listing.clone()]).await;

  front.standing.web.setting_messenger(77, "road-a", Some(on_node("node-a")));

  let (status, page) = get(
    &front,
    "/providers/road-a/contacts?accountId=77&messengerMode=own&messengerHandle=someone-else",
  )
  .await;

  assert_eq!(status.as_u16(), 200, "{page}");
  get(&front, "/providers/road-a/contacts?messengerMode=node&messengerNode=node-z").await;

  let asked: Vec<Option<ChatMessengerAccount>> = listing
    .contacts_asked
    .lock()
    .unwrap()
    .iter()
    .map(|query| query.messenger_account().unwrap())
    .collect();

  assert_eq!(asked, [Some(on_node("node-a")), None]);

  let (status, room) =
    post(&front, "/rooms", json!({ "provider": "road-a", "contactId": 52, "accountId": 77 })).await;

  assert_eq!(status.as_u16(), 201, "{room}");
  assert_eq!(listing.starts.lock().unwrap()[0].messenger_account, Some(on_node("node-a")));
}

#[tokio::test]
async fn the_sender_a_persons_messenger_account_attaches_as_is_linked_to_them_once_a_span() {
  let chat = Arc::new(StandInChat::new(ROAD).attaching_as(8_000_000_000_042));
  let web = Arc::new(StandInWeb::new());

  web.administering(&ADMINISTRATOR.to_string());
  web.setting_messenger(7, ROAD, Some(on_node("node-a")));
  web.setting_messenger(ADMINISTRATOR, ROAD, Some(on_node("node-b")));

  let roads = roads(&chat, &web);

  roads
    .send(ROAD, chat.as_ref(), &said(Some(7), Some(ChatVoice::HumanAvatar), None))
    .await
    .unwrap();
  tokio::time::timeout(Duration::from_secs(10), web.link_heard.notified())
    .await
    .expect("the link is made");
  // Within the span neither the same person's next call nor one for a person who set none asks again; the
  // administrator's account is linked as anyone's is.
  roads
    .send(ROAD, chat.as_ref(), &said(Some(7), Some(ChatVoice::HumanAvatar), None))
    .await
    .unwrap();
  roads
    .send(ROAD, chat.as_ref(), &said(Some(ADMINISTRATOR), Some(ChatVoice::HumanAvatar), None))
    .await
    .unwrap();
  roads
    .send(ROAD, chat.as_ref(), &said(Some(8), Some(ChatVoice::HumanAvatar), None))
    .await
    .unwrap();

  while web.linked.lock().unwrap().len() < 2 {
    tokio::time::timeout(Duration::from_secs(10), web.link_heard.notified())
      .await
      .expect("the administrator's link is made");
  }

  assert_eq!(
    *chat.attached_asked.lock().unwrap(),
    [
      AttachedQuery::of(Some(7), &on_node("node-a")),
      AttachedQuery::of(Some(ADMINISTRATOR), &on_node("node-b"))
    ]
  );
  assert_eq!(
    *web.linked.lock().unwrap(),
    [
      ("7".to_owned(), 8_000_000_000_042, ADMINISTRATOR.to_string()),
      (ADMINISTRATOR.to_string(), 8_000_000_000_042, ADMINISTRATOR.to_string())
    ]
  );
}
