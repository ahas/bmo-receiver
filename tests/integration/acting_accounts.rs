//! The two reads the agent verbs stand on (docs/verbs.md, 「Who may act」): the account a supervisor's verbs act as,
//! the account the agency registers as its own owner and never another's, the platform administrator's alone for a
//! call naming none; and the web unit's entry check relayed for a room, as the console asks it before letting a
//! person in or taking one out.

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
async fn a_named_supervisor_acts_as_its_own_owner_account_alone() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  front.standing.agency.registering(vec![agent(AGENT, None), agent(OWNED, Some(88))]);
  front.standing.web.administering("1");
  front.standing.web.admin("1".to_owned());

  let (status, owned) = get(&front, &format!("/acting-account?supervisor={OWNED}")).await;

  assert_eq!(status, StatusCode::OK, "{owned}");
  assert_eq!(owned, json!({ "supervisor": OWNED, "account": 88, "administrator": false }));
}

#[tokio::test]
async fn a_call_naming_no_supervisor_is_the_deployment_s_own_hand_and_acts_as_the_administrator() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  front.standing.agency.registering(vec![agent(AGENT, None)]);
  front.standing.web.administering("1");
  front.standing.web.admin("1".to_owned());

  let (status, deployment) = get(&front, "/acting-account").await;

  assert_eq!(status, StatusCode::OK, "{deployment}");
  assert_eq!(deployment, json!({ "supervisor": null, "account": 1, "administrator": true }));
}

#[tokio::test]
async fn a_supervisor_with_no_owner_account_is_refused_rather_than_acting_as_the_administrator() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  // The supervisor owns no account, so it is never handed the administrator standing behind the web unit.
  front.standing.agency.registering(vec![agent(AGENT, None)]);
  front.standing.web.administering("1");
  front.standing.web.admin("1".to_owned());

  let (status, ownerless) = get(&front, &format!("/acting-account?supervisor={AGENT}")).await;

  assert_eq!(status, StatusCode::CONFLICT, "{ownerless}");
  assert_eq!(ownerless["code"], "no-owner-account");
  assert!(ownerless["error"].as_str().is_some_and(|why| why.contains(AGENT)), "{ownerless}");
}

#[tokio::test]
async fn an_unknown_supervisor_and_a_web_unit_naming_no_administrator_are_refused() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  front.standing.agency.registering(vec![agent(AGENT, None)]);

  let (status, unknown) = get(&front, "/acting-account?supervisor=agent-z").await;

  assert_eq!(status, StatusCode::NOT_FOUND, "{unknown}");
  assert_eq!(unknown["code"], "unknown-supervisor");

  // Only a call naming no supervisor reaches for the administrator; with none standing the call is refused.
  let (status, none) = get(&front, "/acting-account").await;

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
