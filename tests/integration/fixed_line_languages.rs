//! A fixed line in a language neither the web unit's packs nor the policy hold a sentence for.

use std::sync::atomic::Ordering;

use bmo_receiver::data_root::DataRoot;
use bmo_receiver::receiver::Deployment;
use receiver_codes::FixedLine;
use receiver_policy::fixed_lines::FIXED_LINES;

use crate::integration::common::Scratch;
use crate::integration::common::queue::front_of;
use crate::integration::common::units::{deployment, standing_on};

#[tokio::test]
async fn it_is_said_translated_from_english_and_in_english_where_no_translation_comes() {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let german = Deployment {
    language: "de".to_owned(),
    ..deployment()
  };
  let front = front_of(
    tempfile::tempdir().unwrap(),
    standing_on(scratch.db(), DataRoot::new(data.path()), vec![], german),
  );
  let english = FIXED_LINES.sentence("en", "chat-denied").expect("an English sentence");
  let receiver = front.receiver();
  let said = || receiver.speech().rendered(&FixedLine::ChatDenied);

  front.standing.web.unpacked.store(true, Ordering::SeqCst);

  assert_eq!(said().await.as_deref(), Some(english));

  *front.standing.gate.reading.lock().unwrap() = Some("Hier hört niemand mehr zu.".to_owned());

  assert_eq!(said().await.as_deref(), Some("Hier hört niemand mehr zu."));
  assert_eq!(said().await.as_deref(), Some("Hier hört niemand mehr zu."));

  let asked = front.standing.gate.translated.lock().unwrap().clone();

  assert_eq!(asked.len(), 2, "a whole translation is asked for once: {asked:?}");
  assert_eq!(asked[1], ("de".to_owned(), vec![english.to_owned()]));
}

#[tokio::test]
async fn a_translation_that_drops_a_field_s_mark_is_not_said() {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let german = Deployment {
    language: "de".to_owned(),
    ..deployment()
  };
  let front = front_of(
    tempfile::tempdir().unwrap(),
    standing_on(scratch.db(), DataRoot::new(data.path()), vec![], german),
  );
  let fields = serde_json::Map::from_iter([("cause".to_owned(), "It ran out of memory.".into())]);
  let receiver = front.receiver();

  front.standing.web.unpacked.store(true, Ordering::SeqCst);
  *front.standing.gate.reading.lock().unwrap() = Some("Die Arbeit ist abgebrochen.".to_owned());

  let said = receiver.speech().rendered_code("run-broken", fields).await.expect("a sentence");

  assert!(said.contains("It ran out of memory."), "{said}");
}
