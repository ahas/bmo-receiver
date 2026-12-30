//! A live talk of one in a room linked to a chat service (docs/receiver.md, 「A room's chat providers」): what is
//! said aloud stays in the room.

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

  // Every send of a line under way has ended.
  async fn carried_on(&self) {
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
