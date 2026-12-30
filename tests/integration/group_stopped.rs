//! What follows where words stop a supervisor's line (docs/messages.md, 「The talk of several」): it is given the
//! turn at once, and the lines it had waiting are held unless the turn does not reach it.

use sea_orm::{ConnectionTrait, DbBackend, Statement};
use serde_json::Value;

use bmo_receiver::group_talk::sound::{self, Out};
use receiver_ports::models::Verdict;

use crate::integration::common::helpers::until;
use crate::integration::common::units::{AGENT, OWNER};
use crate::integration::federation_talks;
use crate::integration::group_sound::{next, noted, seat_of, silent, sounding, supervisor_seat};
use crate::integration::group_talks::{GUEST, ROOM, Talk};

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
async fn words_that_stop_another_server_s_line_give_its_supervisor_the_turn() {
  let [ann, bea, cal] = federation_talks::three().await;
  let ear = ann.ear();
  // It names a person of a third server, which alone would leave every supervisor out of it.
  let words = "Finn, hold on a moment";

  bea.on.standing.voice.samples.store(FRAME * 100, std::sync::atomic::Ordering::Relaxed);
  bea.answers_over(&bea.on.receiver, AGENT, 900, "Here is what I found about it.").await;
  assert!(federation_talks::noted(&ear).await);
  ann.on.standing.models.answering(Verdict::Stop);
  ann.says(1, words).await;
  until("its turn", || bea.carried(AGENT, words) == 1).await;
  assert_eq!(ann.carried(AGENT, words) + cal.carried(AGENT, words), 0);
}
