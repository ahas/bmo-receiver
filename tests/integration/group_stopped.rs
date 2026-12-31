//! What follows where words stop a supervisor's line (docs/messages.md, 「The talk of several」): it is given the
//! turn at once, and the lines it had waiting are held unless the turn does not reach it.

use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::{Value, json};

use bmo_receiver::group_talk::mesh::{self, Note};
use bmo_receiver::group_talk::sound::{self, Out};
use bmo_receiver::receiver::rows;
use receiver_ports::models::Verdict;

use crate::integration::common::helpers::{said_in, until};
use crate::integration::common::units::{AGENT, OWNER};
use crate::integration::federation_talks;
use crate::integration::group_sound::{next, noted, seat_of, silent, sounding, supervisor_seat};
use crate::integration::group_talks::{GUEST, OTHER, ROOM, Talk};

const FRAME: usize = 2400;

// Two lines of the answering supervisor's, the first sounding and the second waiting, and a person about to speak.
async fn two_lines() -> (Talk, Value, std::sync::Arc<sound::Listener>) {
  let (talk, mine) = sounding(std::time::Duration::from_millis(20), FRAME * 100).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();

  talk.says(AGENT, 100, "The afternoon train leaves from the second platform.").await;
  talk.says(AGENT, 101, "The evening one leaves from the first.").await;
  assert_eq!(noted(&listener).await, (supervisor_seat(&mine, AGENT), true));

  (talk, mine, listener)
}

#[tokio::test]
async fn the_stopped_one_is_given_the_turn_at_once_and_its_waiting_line_is_not_heard() {
  let (talk, mine, listener) = two_lines().await;
  // It names another person, which alone would leave every supervisor out of it.
  let words = "Evan, hold on a moment";

  talk.join(&mine, GUEST, "Evan").await;
  talk.front.standing.models.answering(Verdict::Stop);
  talk.part(&mine, 1, words).await;
  until("the turn", || !talk.carried(AGENT, words).is_empty()).await;
  assert_eq!(noted(&listener).await, (supervisor_seat(&mine, AGENT), false));
  assert!(silent(&listener).await, "the line that waited is not heard");

  let told = talk.carried(AGENT, words).concat();

  assert!(told.contains("You were stopped while speaking"), "{told}");
  assert!(told.contains("cut: he spoke over your message 100 "), "{told}");
  assert!(told.contains("cut: your messages 101 were never heard"), "{told}");
  talk.rests().await;
  talk.part(&mine, 2, "Ben, and you").await;
  until("the other's turn", || !talk.carried(OTHER, "Ben, and you").is_empty()).await;

  let others = talk.carried(OTHER, "Ben, and you").concat();

  assert!(!others.contains("cut:") && !others.contains("You were stopped"), "{others}");
}

#[tokio::test]
async fn a_turn_that_does_not_reach_the_stopped_one_lets_its_waiting_line_be_heard() {
  let (talk, mine, listener) = two_lines().await;
  let seat = supervisor_seat(&mine, AGENT);
  let muted = Statement::from_sql_and_values(
    DbBackend::Postgres,
    r#"INSERT INTO "muted_members" ("chat_id", "user_id") VALUES ($1, $2)"#,
    [ROOM.into(), OWNER.into()],
  );

  talk.scratch.db().execute(muted).await.unwrap();
  talk.part(&mine, 1, "Ari, stop").await;
  assert_eq!(noted(&listener).await, (seat, false));
  assert_eq!(noted(&listener).await, (seat, true));
  assert!(matches!(next(&listener).await, Out::Sound(_)));
  assert_eq!(talk.carried(AGENT, "Ari, stop"), Vec::<String>::new());
}

#[tokio::test]
async fn a_line_said_before_the_turn_waits_with_the_others() {
  let (talk, mine, listener) = two_lines().await;
  let seat = supervisor_seat(&mine, AGENT);
  let first = json!({ "type": "part", "id": 1, "text": "Ari, stop", "from": 0, "to": 33_600, "more": true,
    "timings": {}, "speaker": null });

  talk.posts(&mine, first).await;
  assert_eq!(noted(&listener).await, (seat, false));
  talk.says(AGENT, 102, "There is also a bus at noon.").await;
  assert!(silent(&listener).await, "no turn has said the line was stopped");
  talk.part(&mine, 2, "and listen").await;
  until("the turn", || !talk.carried(AGENT, "and listen").is_empty()).await;
  assert!(silent(&listener).await);
}

#[tokio::test]
async fn words_that_stop_a_line_but_give_its_supervisor_no_turn_let_its_waiting_line_be_heard() {
  let (talk, mine) = sounding(std::time::Duration::from_millis(20), FRAME * 100).await;
  let listener = sound::listen(&talk.front.receiver(), ROOM, seat_of(&mine)).unwrap();
  let seat = supervisor_seat(&mine, AGENT);

  // Called and answered, so that the two are talking once the agents can no longer be listed.
  talk.part(&mine, 1, "Ari, what did you find").await;
  talk.rests().await;
  talk.says(AGENT, 100, "The afternoon train leaves from the second platform.").await;
  talk.says(AGENT, 101, "The evening one leaves from the first.").await;
  assert_eq!(noted(&listener).await, (seat, true));
  talk.front.standing.agency.going_down();
  talk.part(&mine, 2, "which day is that").await;
  assert_eq!(noted(&listener).await, (seat, false));
  assert_eq!(noted(&listener).await, (seat, true));
}

// The deciding server told of a stop only after it judged the words, the line it names over and never kept there.
#[tokio::test]
async fn a_stop_told_after_its_words_were_judged_still_gives_the_turn() {
  let servers = federation_talks::three().await;
  let names = [(0, "Ari"), (1, "Cleo"), (2, "Dune")].map(|(at, name)| (servers[at].on.name.clone(), name));
  let [first, second, third] = federation_talks::by_name(servers);
  let called = names.iter().find(|(server, _)| *server == first.on.name).unwrap().1;
  // It calls the deciding server's own supervisor, whose turn shows the words were judged.
  let words = format!("{called}, hold on a moment");
  let words = words.as_str();

  second.says(1, words).await;
  until("the words judged", || first.carried(AGENT, words) == 1).await;
  assert_eq!(third.carried(AGENT, words), 0);

  let said = Statement::from_sql_and_values(
    DbBackend::Postgres,
    r#"SELECT "message_id" FROM "messages" WHERE "transcript" = $1 OR "text" = $1"#,
    [words.into()],
  );
  let row = second.on.receiver.db().query_one(said).await.unwrap().unwrap();
  let note = Note::Cut {
    began_ago: 2_000,
    ended_ago: 1_000,
    stops: Some(((third.on.name.clone(), 900), supervisor_seat(&third.joined, AGENT).try_into().unwrap())),
    words: Some(row.try_get("", "message_id").unwrap()),
  };

  mesh::noted(&first.on.receiver, first.room, &second.on.name, note).await;
  until("its turn", || third.carried(AGENT, words) == 1).await;
}

// Two parts of one utterance that each stopped the line would each tell of it.
#[tokio::test]
async fn a_late_stop_told_twice_gives_one_turn_and_offers_the_words_to_nobody_else() {
  let [first, second, third] = federation_talks::by_name(federation_talks::three().await);
  // It calls nobody, so that a candidate stands to be offered it.
  let words = "which day is that";
  let kept = Statement::from_sql_and_values(
    DbBackend::Postgres,
    r#"SELECT "message_id" FROM "messages" WHERE "transcript" = $1 OR "text" = $1"#,
    [words.into()],
  );

  second.says(1, words).await;
  let row = second.on.receiver.db().query_one(kept.clone()).await.unwrap().unwrap();
  let note = Note::Cut {
    began_ago: 2_000,
    ended_ago: 1_000,
    stops: Some(((third.on.name.clone(), 900), supervisor_seat(&third.joined, AGENT).try_into().unwrap())),
    words: Some(row.try_get("", "message_id").unwrap()),
  };

  let arrives = async {
    while first.on.receiver.db().query_one(kept.clone()).await.unwrap().is_none() {
      tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
  };

  tokio::time::timeout(std::time::Duration::from_secs(20), arrives)
    .await
    .expect("the words never came there");
  mesh::noted(&first.on.receiver, first.room, &second.on.name, note.clone()).await;
  mesh::noted(&first.on.receiver, first.room, &second.on.name, note).await;
  until("its turn", || third.carried(AGENT, words) == 1).await;
  first.rests().await;
  third.rests().await;
  // Past the wait after which a candidate is offered the words.
  tokio::time::sleep(std::time::Duration::from_millis(600)).await;
  assert_eq!(first.carried(AGENT, words) + second.carried(AGENT, words), 0);
  assert_eq!(first.carried(OTHER, words), 0);
  assert_eq!(third.carried(AGENT, words), 1);
}

#[tokio::test]
async fn the_recording_of_another_server_s_words_asks_nobody_back() {
  let [first, second, third] = federation_talks::by_name(federation_talks::three().await);
  let words = "which day is that";
  let kept = Statement::from_sql_and_values(
    DbBackend::Postgres,
    r#"SELECT "message_id" FROM "messages" WHERE "transcript" = $1 OR "text" = $1"#,
    [words.into()],
  );

  second.says(1, words).await;
  let row = second.on.receiver.db().query_one(kept).await.unwrap().unwrap();
  let note = Note::Cut {
    began_ago: 2_000,
    ended_ago: 1_000,
    stops: Some(((third.on.name.clone(), 900), supervisor_seat(&third.joined, AGENT).try_into().unwrap())),
    words: Some(row.try_get("", "message_id").unwrap()),
  };

  mesh::noted(&first.on.receiver, first.room, &second.on.name, note).await;
  until("its turn", || third.carried(AGENT, words) == 1).await;
  third.rests().await;

  let handed = third.carried(AGENT, "");
  let recording = mesh::Arrived {
    server: second.on.name.clone(),
    seat: seat_of(&second.joined),
    number: 950,
    more: false,
    supervisor: false,
    message: said_in(third.room, 950, ""),
  };
  let facts = third.on.receiver.roads().room_facts(third.room).await.unwrap();

  rows::save_message(third.on.receiver.db(), &recording.message, None, None)
    .await
    .unwrap();
  mesh::heard(&third.on.receiver, third.room, recording, facts).await;
  third.rests().await;

  assert_eq!(third.carried(AGENT, ""), handed);
}

#[tokio::test]
async fn words_that_stop_another_server_s_line_give_its_supervisor_the_turn() {
  // The first by name decides, the second speaks over the third's line.
  let [first, second, third] = federation_talks::by_name(federation_talks::three().await);
  let ear = second.ear();
  // It names people of every server, which alone would leave every supervisor out of it.
  let words = "Dana, Evan, Finn, hold on a moment";

  third.on.standing.voice.samples.store(FRAME * 100, std::sync::atomic::Ordering::Relaxed);
  third
    .answers_over(&third.on.receiver, AGENT, 900, "Here is what I found about it.")
    .await;
  assert!(federation_talks::noted(&ear).await);
  // Words are over a line only once its sound has come there.
  federation_talks::hears(&ear).await;
  second.on.standing.models.answering(Verdict::Stop);
  second.says(1, words).await;
  until("its turn", || third.carried(AGENT, words) == 1).await;
  assert_eq!(third.carried(AGENT, "You were stopped while speaking"), 1);
  assert_eq!(first.carried(AGENT, words) + second.carried(AGENT, words), 0);
  assert!(!federation_talks::noted(&ear).await, "the line is over");

  third.on.standing.voice.samples.store(FRAME * 4, std::sync::atomic::Ordering::Relaxed);
  third.answers_over(&third.on.receiver, AGENT, 901, "And that is all of it.").await;
  assert!(federation_talks::noted(&ear).await, "its next line is heard");
}
