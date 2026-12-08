//! The chat services' port: every provider route of bmo-chat's `docs/protocol.md`, reached through
//! `bmo-chat-client` (`docs/boundary-api.md`, 「The chat services」). The receiver holds one client for each chat
//! service its configuration lists, by the road's name, and no code of any one of them: what differs between them
//! is read from what each declares. A refused connection is offered once and skipped for the turn; a live but slow
//! service is waited on (docs/receiver.md, 「A room's chat providers」).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bmo_chat_client::{
  AccountRoomsQuery, AttachedQuery, AvatarsQuery, ChatAttached, ChatAvatar, ChatAvatarKind, ChatContact,
  ChatDeclaration, ChatHealth, ChatMediaRequest, ChatMembers, ChatPatience, ChatPicture,
  ChatProviderClient, ChatSendRequest, ChatSent, ChatStartRequest, ClientFailure, ContactsQuery,
  DialectChecked, DialectReading, MessageFile, Page, PeopleQuery, ProviderRoom, RealClock,
};
use futures_util::future::BoxFuture;

use crate::http::Peer;

/// What a call on a chat service comes back with.
pub type ChatAnswer<T> = Result<T, ClientFailure>;

/// Every call the receiver makes on one chat service.
pub trait Chat: Send + Sync {
  fn declaration(&self) -> BoxFuture<'_, ChatAnswer<ChatDeclaration>>;

  fn health(&self) -> BoxFuture<'_, ChatAnswer<ChatHealth>>;

  /// A send; one the service does not perform comes back as its refusal.
  fn send<'a>(&'a self, request: &'a ChatSendRequest) -> BoxFuture<'a, ChatAnswer<ChatSent>>;

  /// The files and pictures a message carried, fetched from the service again.
  fn message_files<'a>(
    &'a self,
    request: &'a ChatMediaRequest,
  ) -> BoxFuture<'a, ChatAnswer<Page<MessageFile>>>;

  fn dialect_read<'a>(&'a self, text: &'a str) -> BoxFuture<'a, ChatAnswer<DialectReading>>;

  fn dialect_check<'a>(&'a self, markup: &'a str) -> BoxFuture<'a, ChatAnswer<DialectChecked>>;

  /// What the service says of the room: whether it holds it, the agent's number there, its kind, the person
  /// of a one-to-one and its title.
  fn room(&self, chat_id: i64) -> BoxFuture<'_, ChatAnswer<ProviderRoom>>;

  /// A page of the rooms the service's account is in; refused where the service does not declare `roomList`.
  fn account_rooms<'a>(
    &'a self,
    query: &'a AccountRoomsQuery,
  ) -> BoxFuture<'a, ChatAnswer<Page<ProviderRoom>>>;

  /// A page of the contacts of the service's account; refused where the service does not declare
  /// `contactList`.
  fn contacts<'a>(&'a self, query: &'a ContactsQuery) -> BoxFuture<'a, ChatAnswer<Page<ChatContact>>>;

  /// The people the service's platform offers under a name, beyond the contacts, answered whole as one page; an
  /// empty page found nobody. Refused where the service does not declare `findPeople`.
  fn people<'a>(&'a self, query: &'a PeopleQuery) -> BoxFuture<'a, ChatAnswer<Page<ChatContact>>>;

  /// The members of a room, whole; refused where the service does not declare `memberList`, and answered
  /// `not-found` with the service's reason where it holds none of them.
  fn members(&self, chat_id: i64) -> BoxFuture<'_, ChatAnswer<ChatMembers>>;

  /// A conversation started on the service, answered with its room; refused where the service does not declare
  /// the shape's capability.
  fn start_chat<'a>(&'a self, start: &'a ChatStartRequest) -> BoxFuture<'a, ChatAnswer<ProviderRoom>>;

  /// The person number the account a person's messenger account attaches as stands under on the service
  /// (bmo-chat's `GET /attached-person`); null where the service cannot tell, which is all a service that answers
  /// no such question says.
  fn attached_person<'a>(&'a self, _query: &'a AttachedQuery) -> BoxFuture<'a, ChatAnswer<ChatAttached>> {
    Box::pin(async { Ok(ChatAttached { person_id: None }) })
  }

  /// Word that the people's messenger accounts changed, told to the service at the moment a person sets or
  /// removes one or moves its node, so the service re-reads the accounts list and applies it at once. The
  /// default does nothing, for a service that reads no person's account.
  fn accounts_changed(&self) -> BoxFuture<'_, ChatAnswer<()>> {
    Box::pin(async { Ok(()) })
  }

  /// Whether the room is the service's.
  fn room_owns(&self, chat_id: i64) -> BoxFuture<'_, ChatAnswer<bool>>;

  /// The sender number the agent's own words carry in the room.
  fn room_identity(&self, chat_id: i64) -> BoxFuture<'_, ChatAnswer<Option<i64>>>;

  /// The one person in a one-to-one with the agent.
  fn room_private_of(&self, chat_id: i64) -> BoxFuture<'_, ChatAnswer<Option<i64>>>;

  fn room_title(&self, chat_id: i64) -> BoxFuture<'_, ChatAnswer<Option<String>>>;

  /// The room a person, by their number on the service, is reached in unprompted.
  fn private_room(&self, person: i64) -> BoxFuture<'_, ChatAnswer<Option<i64>>>;

  /// A page of the profile pictures the service keeps, oldest taken first. A service that keeps none answers an
  /// empty page, which is what one that is asked nothing answers too.
  fn avatars<'a>(&'a self, _query: &'a AvatarsQuery) -> BoxFuture<'a, ChatAnswer<Page<ChatAvatar>>> {
    Box::pin(async {
      Ok(Page {
        items: vec![],
        more: false,
      })
    })
  }

  /// The profile picture the service keeps for a room or a person, or none where it keeps none.
  fn avatar(&self, _kind: ChatAvatarKind, _id: i64) -> BoxFuture<'_, ChatAnswer<Option<ChatPicture>>> {
    Box::pin(async { Ok(None) })
  }
}

impl Chat for ChatProviderClient {
  fn declaration(&self) -> BoxFuture<'_, ChatAnswer<ChatDeclaration>> {
    Box::pin(ChatProviderClient::declaration(self))
  }

  fn health(&self) -> BoxFuture<'_, ChatAnswer<ChatHealth>> {
    Box::pin(ChatProviderClient::health(self))
  }

  fn send<'a>(&'a self, request: &'a ChatSendRequest) -> BoxFuture<'a, ChatAnswer<ChatSent>> {
    Box::pin(ChatProviderClient::send(self, request))
  }

  fn message_files<'a>(
    &'a self,
    request: &'a ChatMediaRequest,
  ) -> BoxFuture<'a, ChatAnswer<Page<MessageFile>>> {
    Box::pin(ChatProviderClient::message_files(self, request))
  }

  fn dialect_read<'a>(&'a self, text: &'a str) -> BoxFuture<'a, ChatAnswer<DialectReading>> {
    Box::pin(async move { ChatProviderClient::dialect_reading(self, text).await })
  }

  fn dialect_check<'a>(&'a self, markup: &'a str) -> BoxFuture<'a, ChatAnswer<DialectChecked>> {
    Box::pin(async move { ChatProviderClient::dialect_check(self, markup).await })
  }

  fn room(&self, chat_id: i64) -> BoxFuture<'_, ChatAnswer<ProviderRoom>> {
    Box::pin(ChatProviderClient::room(self, chat_id))
  }

  fn account_rooms<'a>(
    &'a self,
    query: &'a AccountRoomsQuery,
  ) -> BoxFuture<'a, ChatAnswer<Page<ProviderRoom>>> {
    Box::pin(ChatProviderClient::account_rooms(self, query))
  }

  fn contacts<'a>(&'a self, query: &'a ContactsQuery) -> BoxFuture<'a, ChatAnswer<Page<ChatContact>>> {
    Box::pin(ChatProviderClient::contacts(self, query))
  }

  fn people<'a>(&'a self, query: &'a PeopleQuery) -> BoxFuture<'a, ChatAnswer<Page<ChatContact>>> {
    Box::pin(ChatProviderClient::people(self, query))
  }

  fn members(&self, chat_id: i64) -> BoxFuture<'_, ChatAnswer<ChatMembers>> {
    Box::pin(ChatProviderClient::members(self, chat_id))
  }

  fn start_chat<'a>(&'a self, start: &'a ChatStartRequest) -> BoxFuture<'a, ChatAnswer<ProviderRoom>> {
    Box::pin(ChatProviderClient::start_chat(self, start))
  }

  fn attached_person<'a>(&'a self, query: &'a AttachedQuery) -> BoxFuture<'a, ChatAnswer<ChatAttached>> {
    Box::pin(ChatProviderClient::attached_person(self, query))
  }

  fn accounts_changed(&self) -> BoxFuture<'_, ChatAnswer<()>> {
    Box::pin(async move { ChatProviderClient::accounts_changed(self).await })
  }

  fn room_owns(&self, chat_id: i64) -> BoxFuture<'_, ChatAnswer<bool>> {
    Box::pin(async move {
      match ChatProviderClient::room(self, chat_id).await {
        Ok(room) => Ok(room.owns),
        Err(ClientFailure::Answered { status: 404, .. }) => Ok(false),
        Err(why) => Err(why),
      }
    })
  }

  fn room_identity(&self, chat_id: i64) -> BoxFuture<'_, ChatAnswer<Option<i64>>> {
    Box::pin(async move { ChatProviderClient::room(self, chat_id).await.map(|room| room.identity) })
  }

  fn room_private_of(&self, chat_id: i64) -> BoxFuture<'_, ChatAnswer<Option<i64>>> {
    Box::pin(async move { ChatProviderClient::room(self, chat_id).await.map(|room| room.private_to) })
  }

  fn room_title(&self, chat_id: i64) -> BoxFuture<'_, ChatAnswer<Option<String>>> {
    Box::pin(async move {
      match ChatProviderClient::room(self, chat_id).await {
        Ok(room) => Ok(room.title),
        Err(ClientFailure::Answered { status: 404, .. }) => Ok(None),
        Err(why) => Err(why),
      }
    })
  }

  fn private_room(&self, person: i64) -> BoxFuture<'_, ChatAnswer<Option<i64>>> {
    Box::pin(async move { ChatProviderClient::private_room(self, person).await.map(|room| room.room_id) })
  }

  fn avatars<'a>(&'a self, query: &'a AvatarsQuery) -> BoxFuture<'a, ChatAnswer<Page<ChatAvatar>>> {
    Box::pin(ChatProviderClient::avatars(self, query))
  }

  fn avatar(&self, kind: ChatAvatarKind, id: i64) -> BoxFuture<'_, ChatAnswer<Option<ChatPicture>>> {
    Box::pin(ChatProviderClient::avatar(self, kind, id))
  }
}

/// The chat services the configuration lists, each by the name of its road.
#[derive(Clone, Default)]
pub struct ChatServices {
  roads: BTreeMap<String, Arc<dyn Chat>>,
}

impl ChatServices {
  /// A client of each chat service at the address and behind the token its road's peer names, each file a service
  /// answers as a part written into `spool` as it arrives.
  pub fn from_peers(peers: &BTreeMap<String, Peer>, spool: &Path) -> Self {
    Self {
      roads: peers
        .iter()
        .map(|(road, peer)| {
          // A chat service whose connection is refused is skipped at once: a turn must not wait for a road that
          // is down to come up. A service that answers slowly still waits; only a refusal is not
          // offered again (docs/receiver.md, 「A room's chat providers」).
          let patience = ChatPatience {
            window: Duration::ZERO,
            every: Duration::ZERO,
            waiter: Arc::new(RealClock),
          };
          let chat: Arc<dyn Chat> = Arc::new(
            ChatProviderClient::new(peer.base.clone(), peer.token.clone())
              .with_road(bmo_app_transport::apply)
              .with_patience(patience)
              .with_spool(spool),
          );

          (road.clone(), chat)
        })
        .collect(),
    }
  }

  /// The chat services given, each by its road's name.
  pub fn of(roads: impl IntoIterator<Item = (String, Arc<dyn Chat>)>) -> Self {
    Self {
      roads: roads.into_iter().collect(),
    }
  }

  /// The chat service of a road, where the configuration lists it.
  pub fn road(&self, name: &str) -> Option<&Arc<dyn Chat>> {
    self.roads.get(name)
  }

  /// Every road's name, in order.
  pub fn names(&self) -> impl Iterator<Item = &str> {
    self.roads.keys().map(String::as_str)
  }
}
