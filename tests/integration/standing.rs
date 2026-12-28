//! Where the agent's work stands: the items by where they stand, which of them a room hears, and the `[work]`
//! lines on what its other sessions do.

use axum::http::StatusCode;
use bmo_receiver::chat::lane::Lane;
use bmo_receiver::chat::{loops, other_work, standing};
use bmo_receiver::now_ms;
use bmo_receiver::routes::routes;
use receiver_ports::agency::ListedJob;
use receiver_ports::job::Item;
use room_calls::sends::Asker;
use serde_json::{Value, json};

use crate::integration::common::queue::{TOKEN, as_console, posted_to};
use crate::integration::common::units::{AGENT, OWNERS_ACCOUNT};
use crate::integration::elsewhere::{PROJECT, Rooms, SHARED, rooms};
use crate::integration::room_round::SESSION;

fn item(id: i64, state: &str, more: Value) -> Item {
  let mut item = json!({
    "id": id,
    "title": format!("work {id}"),
    "state": state,
    "account": OWNERS_ACCOUNT,
    "labels": { "ordered-by": AGENT },
  });

  for (key, value) in more.as_object().unwrap() {
    item[key] = value.clone();
  }

  serde_json::from_value(item).unwrap()
}

fn job(id: i64, item: i64, state: &str, ended_at: Option<i64>) -> ListedJob {
  serde_json::from_value(
    json!({ "id": id, "itemId": item, "roleName": "coder", "state": state, "endedAt": ended_at }),
  )
  .unwrap()
}

fn queued(rooms: &Rooms) {
  let units = &rooms.standing;
  let live = json!({ "closeRecord": [{ "phase": "waiting-batch" }] });

  units.job.items.lock().unwrap().extend([
    item(1, "draft", json!({ "scope": SHARED.to_string() })),
    item(2, "open", json!({ "labels": { "ordered-by": AGENT, "asked-in": SHARED.to_string() } })),
    item(3, "leased", json!({})),
    item(4, "leased", json!({ "roomId": SHARED })),
    item(5, "held", json!({ "hold": { "reason": "waits for a part" } })),
    item(6, "done", json!({})),
    item(7, "done", live),
    item(8, "merged", json!({})),
    item(9, "open", json!({ "account": 2 })),
    item(
      10,
      "open",
      json!({ "labels": { "ordered-by": "agent-b" }, "scope": SHARED.to_string() }),
    ),
    item(11, "done", json!({})),
    item(12, "leased", json!({ "closeRecord": [{ "phase": "open" }] })),
  ]);
  units.agency.running.lock().unwrap().push(job(30, 3, "running", None));

  let ended = [(31, 6, now_ms()), (32, 7, now_ms()), (33, 8, now_ms()), (34, 11, 1)];

  units
    .agency
    .recent
    .lock()
    .unwrap()
    .extend(ended.map(|(id, item, at)| job(id, item, "finished", Some(at))));
}

async fn standing_in(rooms: &Rooms, room: i64) -> [Vec<i64>; 4] {
  let read = standing::read(&rooms.standing.receiver, AGENT, room).await.unwrap();

  [read.in_progress, read.stopped, read.not_started, read.finished]
    .map(|group| group.iter().map(|entry| entry.item).collect())
}

#[tokio::test]
async fn each_item_stands_in_one_group_and_a_shared_room_hears_only_what_was_asked_in_it() {
  let rooms = rooms().await;

  queued(&rooms);

  assert_eq!(standing_in(&rooms, PROJECT).await, [vec![3], vec![4, 5, 12, 7], vec![1, 2], vec![6]]);
  assert_eq!(standing_in(&rooms, SHARED).await, [vec![], vec![4], vec![1, 2], vec![]]);
}

#[tokio::test]
async fn a_commit_only_permitted_to_merge_is_not_said_to_be_on_main() {
  let rooms = rooms().await;

  queued(&rooms);

  let read = standing::read(&rooms.standing.receiver, AGENT, PROJECT).await.unwrap();
  let why = |item| read.stopped.iter().find(|entry| entry.item == item).and_then(|entry| entry.why.clone());

  assert_eq!(why(12).as_deref(), Some("no job is running now"));
  assert_eq!(why(7).as_deref(), Some("on main, not live yet"));
}

#[tokio::test]
async fn items_that_were_not_read_are_not_answered_as_none() {
  let rooms = rooms().await;

  *rooms.standing.job.items_down.lock().unwrap() = true;

  assert!(standing::read(&rooms.standing.receiver, AGENT, PROJECT).await.is_err());

  let port = routes(rooms.standing.receiver.clone(), as_console(TOKEN));
  let body = json!({ "asker": Asker { agent_name: Some(AGENT.to_owned()), ..Asker::default() } });
  let (status, refusal) = posted_to(port, "/standings", body).await;

  assert_eq!(
    (status, &refusal["code"]),
    (StatusCode::FORBIDDEN, &json!("not-own-round")),
    "{refusal}"
  );
}

#[tokio::test]
async fn a_working_session_is_told_the_other_lanes_once_and_that_they_stopped_and_a_shared_room_nothing() {
  let rooms = rooms().await;
  let receiver = &rooms.standing.receiver;
  let main = Lane::main(AGENT).key();
  let working = loops::begin(receiver, &Lane::own(AGENT, PROJECT), PROJECT, false);
  let owed = async |room| other_work::owed(receiver, &main, true, SESSION, room).await;

  assert!(owed(SHARED).await.is_none());

  let (lines, told) = owed(PROJECT).await.unwrap();

  assert!(lines.contains(&format!("in chat {PROJECT}")), "{lines}");
  other_work::told(receiver, told, Some(SESSION)).await;
  assert!(owed(PROJECT).await.is_none(), "unchanged, it is not told again");

  drop(working);

  let (lines, _) = owed(PROJECT).await.unwrap();

  assert_eq!(lines, "[work] now: idle");
}
