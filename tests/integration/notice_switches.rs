//! An account's own private room's notice switches (docs/api.md, 「Notices」; docs/voiced-notices.md, 「Operating
//! notices per chat」): both read as on until set off, moved one at a time by their kind, an unknown kind, a body
//! whose `on` is not a boolean and a call naming no account refused.

use axum::http::StatusCode;
use bmo_receiver::receiver::wake::rest::NOTICE;
use serde_json::json;

use crate::integration::common::Scratch;
use crate::integration::common::queue::{get, keyed, stood};
use crate::integration::common::units::{OWNER, OWNERS_ACCOUNT};

#[tokio::test]
async fn the_switches_read_as_on_and_move_one_at_a_time_by_their_kind() {
  let scratch = Scratch::new().await;
  let front = stood(&scratch, OWNER).await;

  assert_eq!(
    keyed(&front, OWNERS_ACCOUNT, "GET", "/notice-switches", None).await,
    (StatusCode::OK, json!({ "restart": true, "rest": true }))
  );

  let (status, both) =
    keyed(&front, OWNERS_ACCOUNT, "PUT", "/notice-switches/rest", Some(json!({ "on": false }))).await;

  assert_eq!((status, both), (StatusCode::OK, json!({ "restart": true, "rest": false })));

  let (_, both) =
    keyed(&front, OWNERS_ACCOUNT, "PUT", "/notice-switches/restart", Some(json!({ "on": false }))).await;

  assert_eq!(both, json!({ "restart": false, "rest": false }));

  let (status, body) =
    keyed(&front, OWNERS_ACCOUNT, "PUT", "/notice-switches/weather", Some(json!({ "on": false }))).await;

  assert_eq!((status, body["code"].as_str()), (StatusCode::NOT_FOUND, Some("not-found")));

  let (status, body) =
    keyed(&front, OWNERS_ACCOUNT, "PUT", "/notice-switches/rest", Some(json!({ "on": "off" }))).await;

  assert_eq!((status, body["code"].as_str()), (StatusCode::BAD_REQUEST, Some("bad-request")));

  keyed(&front, OWNERS_ACCOUNT, "PUT", "/notice-switches/rest", Some(json!({ "on": true }))).await;

  assert_eq!(
    keyed(&front, OWNERS_ACCOUNT, "GET", "/notice-switches", None).await.1,
    json!({ "restart": false, "rest": true })
  );
  assert_eq!(NOTICE, "rest");

  let (status, body) = get(&front, "/notice-switches").await;

  assert_eq!(
    (status, body["code"].as_str()),
    (StatusCode::BAD_REQUEST, Some("bad-request")),
    "no account named"
  );
}
