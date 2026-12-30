//! A live talk of one in a room linked to a chat service (docs/receiver.md, 「A room's chat providers」): what is
//! said aloud stays in the room.

use bmo_chat_client::ChatSend;

use super::*;
use crate::integration::group_outside::kept_said;

impl Talking {
  // A device's speech heard in the talk.
  async fn overhears(&self) {
    let part = |name: &str, value: &str| {
      format!("--line\r\ncontent-disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
    };
    let sound = json!({
      "type": "sound", "id": 7, "voice": 2, "from": 0, "to": 16_000, "start": 0, "end": 16_000,
      "sounds": [{ "name": "Background speech", "code": "speech", "score": 1 }],
    });
    let body = format!(
      "{}{}--line\r\ncontent-disposition: form-data; name=\"file\"; filename=\"sound.wav\"\r\n\
       content-type: audio/wav\r\n\r\nRIFF-sound\r\n--line--\r\n",
      part("talk", &format!("{ROOM}-0")),
      part("sound", &sound.to_string()),
    );
    let request = Request::post(format!("/rooms/{ROOM}/live-sounds"))
      .header("authorization", format!("Bearer {TOKEN}"))
      .header("content-type", "multipart/form-data; boundary=line")
      .body(Body::from(body))
      .unwrap();
    let status = self.front.routes.clone().oneshot(request).await.unwrap().status();

    assert_eq!(status, StatusCode::OK);
  }

  // How many recordings the room holds under the line with these words.
  async fn recordings(&self, words: &str) -> i64 {
    let line = self.aloud(words).await.expect("the line stands");
    let sql = r#"SELECT COUNT(*) FROM "collected_items"
      WHERE "chat_id" = $1 AND "message_id" = $2 AND "stored_path" <> ''"#;

    self.scratch.count(sql, vec![ROOM.into(), line.into()]).await
  }

  // What went to the chat service, by what each send is.
  fn went_out(&self) -> Vec<&'static str> {
    let kinds = self.chat.sent().into_iter().map(|held| match held.send {
      ChatSend::Voice { .. } => "voice",
      ChatSend::Text { .. } => "text",
      _ => "other",
    });

    kinds.collect()
  }

  // Every send of a line under way has ended.
  pub(super) async fn carried_on(&self) {
    self.front.receiver().sends().done().await;
  }
}

#[tokio::test]
async fn a_persons_words_said_aloud_go_to_no_chat_service() {
  let talk = talking_and_telling().await;

  talk.part(1, "the bench is free").await;
  talk.carried_on().await;

  assert!(talk.chat.sent().is_empty(), "{:?}", talk.chat.sent());
  assert_eq!(kept_said(&talk.scratch, ROOM).await, ["the bench is free|1|0|0"]);

  talk.session.let_go();
  talk.rests().await;
}

#[tokio::test]
async fn a_restored_sound_goes_to_no_chat_service() {
  let talk = talking_and_telling().await;

  talk.overhears().await;

  let sql = format!(
    r#"SELECT "message_id"::text FROM "messages" WHERE "chat_id" = {ROOM} AND "kind" = 'live-sound'"#
  );
  let sound: i64 = talk.scratch.texts(&sql).await[0].parse().unwrap();

  talk.session.let_go();
  talk.close().await;
  *talk.front.standing.voice.words.lock().unwrap() = Some("turn it off".to_owned());

  let path = format!("/rooms/{ROOM}/live-sounds/{sound}/spoken");
  let (status, answer) = put(&talk.front, &path, json!({ "account": OWNERS_ACCOUNT, "service": 7 })).await;

  assert_eq!(status, StatusCode::OK, "{answer}");
  talk.carried_on().await;

  assert!(talk.chat.sent().is_empty(), "{:?}", talk.chat.sent());
  assert_eq!(kept_said(&talk.scratch, ROOM).await, ["turn it off|1|0|0"]);

  talk.rests().await;
}

// A room linked to a chat service, with no list of providers chosen and with the service alone on it.
const LINKED: [Option<&str>; 2] = [None, Some("road-a")];

async fn linked(settings: Value, list: Option<&str>, grace: Duration) -> Talking {
  let talk = talking(answering().holding_the_first(), settings, grace, HELD).await;

  *talk.front.standing.voice.state.lock().unwrap() = "done".to_owned();

  if let Some(road) = list {
    talk.choose(road).await;
  }

  talk
}

#[tokio::test]
async fn what_a_supervisor_speaks_in_a_talk_stays_in_the_room_and_what_it_writes_goes_out() {
  for list in LINKED {
    let talk = linked(speaking(), list, HELD).await;

    talk.open().await;
    until("the opening send", || talk.session.working()).await;
    talk.sends(LIVE, "speak", "the bench is free").await;
    talk.carried_on().await;
    assert_eq!(talk.went_out(), Vec::<&str>::new(), "{list:?}");
    assert_eq!(talk.recordings("the bench is free").await, 1, "{list:?}");

    *talk.front.standing.voice.state.lock().unwrap() = "failed".to_owned();
    talk.sends(LIVE, "speak", "until noon").await;
    talk.carried_on().await;
    assert_eq!(talk.went_out(), Vec::<&str>::new(), "{list:?}");
    assert_eq!(talk.recordings("until noon").await, 0, "{list:?}");

    talk.sends(LIVE, "say", "bench 12, gate B").await;
    talk.carried_on().await;
    assert_eq!(talk.went_out(), ["text"], "{list:?}");

    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("plan.txt");

    std::fs::write(&path, "the plan").unwrap();
    talk.sends_with(LIVE, "file", json!({ "files": [{ "path": path }] })).await;
    talk.carried_on().await;
    assert_eq!(talk.went_out(), ["text", "other"], "{list:?}");

    talk.session.let_go();
    talk.rests().await;
  }
}

#[tokio::test]
async fn a_speak_with_no_talk_goes_out_as_a_voice_message() {
  for list in LINKED {
    let talk = linked(speaking(), list, HELD).await;

    talk.written(ROOM, 900, "read this to me").await;
    until("the working session's round", || talk.session.working()).await;
    talk.sends(MAIN, "speak", "the bench is free").await;
    talk.carried_on().await;
    assert_eq!(talk.went_out(), ["voice"], "{list:?}");

    talk.session.let_go();
    talk.rests().await;
  }
}

#[tokio::test]
async fn words_the_working_session_answered_in_a_talk_are_not_handed_again_with_the_next_written_line() {
  let settings = json!({ "liveAnswer": "working", "voice": "tester" });

  for list in LINKED {
    let talk = linked(settings.clone(), list, SOON).await;

    talk.open().await;
    talk.part(1, "is the bench free").await;
    until("the part's round", || talk.session.working()).await;
    talk.sends(MAIN, "speak", "it is free until noon").await;
    talk.session.let_go();
    talk.close().await;
    until("the talk's end", || talk.front.receiver().live_talks().floor_in(ROOM, AGENT).is_none()).await;
    talk.rests().await;
    talk.written(ROOM, 900, "and on friday").await;
    talk.reaches("and on friday").await;
    talk.rests().await;
    talk.carried_on().await;
    assert_eq!(talk.handed("and on friday").len(), 1, "{list:?}");
    assert_eq!(talk.handed("is the bench free").len(), 1, "{list:?}");
    assert_eq!(talk.went_out(), Vec::<&str>::new(), "{list:?}");
  }
}
