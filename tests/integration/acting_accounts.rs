//! The two reads the agent verbs stand on (docs/verbs.md, 「Who may act」): the account a supervisor's verbs act as,
//! its registered owner account, else the platform administrator the web unit names; and the web unit's entry check
//! relayed for a room, as the console asks it before letting a person in or taking one out.

use axum::http::StatusCode;
use serde_json::json;

use receiver_ports::agency::Agent;
use receiver_ports::web::{EntryAct, EntryCheck};

use crate::integration::common::Scratch;
use crate::integration::common::queue::{get, stood};
use crate::integration::common::units::{AGENT, OWNER};

const OWNED: &str = "agent-e";

fn agent(name: &str, owner: Option<i64>) -> Agent {
  let mut row = serde_json::Map::new();

  if let Some(account) = owner {
    row.insert("ownerAccount".to_owned(), json!(account));
  }

  Agent {
    name: name.to_owned(),
    label: None,
    awake: true,
    brain_folder: None,
    row,
  }
}

#[tokio::test]
async fn a_supervisor_acts_as_its_owner_account_and_one_of_no_account_as_the_administrator() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  front.standing.agency.registering(vec![agent(AGENT, None), agent(OWNED, Some(88))]);
  front.standing.web.administering("1");
  front.standing.web.admin("1".to_owned());

  let (status, owned) = get(&front, &format!("/acting-account?supervisor={OWNED}")).await;

  assert_eq!(status, StatusCode::OK, "{owned}");
  assert_eq!(owned, json!({ "supervisor": OWNED, "account": 88, "administrator": false }));

  let (_, ownerless) = get(&front, &format!("/acting-account?supervisor={AGENT}")).await;

  assert_eq!(ownerless, json!({ "supervisor": AGENT, "account": 1, "administrator": true }));

  let (_, deployment) = get(&front, "/acting-account").await;

  assert_eq!(deployment, json!({ "supervisor": null, "account": 1, "administrator": true }));
}

#[tokio::test]
async fn an_unknown_supervisor_and_a_web_unit_naming_no_administrator_are_refused() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  front.standing.agency.registering(vec![agent(AGENT, None)]);

  let (status, unknown) = get(&front, "/acting-account?supervisor=agent-z").await;

  assert_eq!(status, StatusCode::NOT_FOUND, "{unknown}");
  assert_eq!(unknown["code"], "unknown-supervisor");

  let (status, none) = get(&front, &format!("/acting-account?supervisor={AGENT}")).await;

  assert_eq!(status, StatusCode::CONFLICT, "{none}");
  assert_eq!(none["code"], "no-administrator");
}

#[tokio::test]
async fn the_entry_check_is_relayed_as_the_web_unit_answers_it() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let room = -153;

  scratch.message(room, 1, OWNER).await;
  front.standing.web.letting(EntryCheck {
    room,
    actor: "7".to_owned(),
    user: "9".to_owned(),
    act: EntryAct::LetIn,
  });

  let (status, allowed) = get(&front, &format!("/rooms/{room}/accounts/9/entry?by=7&act=let-in")).await;

  assert_eq!(status, StatusCode::OK, "{allowed}");
  assert_eq!(
    allowed,
    json!({ "room": room, "account": 9, "by": 7, "act": "let-in", "allowed": true })
  );

  let (_, refused) = get(&front, &format!("/rooms/{room}/accounts/9/entry?by=7&act=take-out")).await;

  assert_eq!(refused["allowed"], false);

  let (status, unheld) = get(&front, "/rooms/-154/accounts/9/entry?by=7&act=let-in").await;

  assert_eq!(status, StatusCode::NOT_FOUND, "{unheld}");

  let (status, wrong) = get(&front, &format!("/rooms/{room}/accounts/9/entry?by=7&act=own")).await;

  assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}");
}

#[tokio::test]
async fn a_supervisor_filed_under_a_unit_acts_as_no_account() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;
  let mut filed = agent(OWNED, None);

  filed.row.insert("ownerUnit".to_owned(), json!(12));
  front.standing.agency.registering(vec![agent(AGENT, None), filed]);
  front.standing.web.administering("1");

  let (status, answer) = get(&front, &format!("/acting-account?supervisor={OWNED}")).await;

  assert_eq!(status, StatusCode::CONFLICT, "{answer}");
  assert_eq!(answer["code"], "units-supervisor");
}
