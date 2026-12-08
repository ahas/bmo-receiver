//! An account's notice switches, kept on its private room (docs/api.md, 「Notices」; docs/voiced-notices.md,
//! 「Operating notices per chat」): `restart`, the going-down line and the back notice, and `rest`, the rest's line
//! and its lifting's notice, read and moved one at a time from the console by the account itself.

use axum::{
  body::Bytes,
  extract::{Path, State},
  http::{HeaderMap, StatusCode},
};
use serde_json::{Value, json};

use crate::chat::restart::notice_enabled;
use crate::receiver::rows;
use crate::routes::{Answered, Refusal, Served, answered, refused};

/// The kinds of notice a switch stands for.
pub const KINDS: [&str; 2] = ["restart", "rest"];

// The private room of the account the call names as `Owner-Key`, where its switches stand: refused where the call
// names no account or the account has none.
async fn accounts_room(served: &Served, headers: &HeaderMap) -> Result<i64, Refusal> {
  let Some(account) = super::writable::keyed_account(headers)? else {
    return Err(refused(
      StatusCode::BAD_REQUEST,
      "bad-request",
      "Owner-Key names the account whose notice switches these are.",
    ));
  };

  crate::accounts::private_room_found(&served.receiver, account)
    .await
    .map_err(|why| refused(StatusCode::BAD_GATEWAY, "upstream-failed", &why))?
    .ok_or_else(|| super::rooms::no_private_room(&format!("account {account}")))
}

async fn standing(served: &Served, headers: &HeaderMap) -> Answered {
  let receiver = &served.receiver;
  let owner = accounts_room(served, headers).await?;

  answered(json!({
    "restart": notice_enabled(receiver.db(), owner, "restart").await,
    "rest": notice_enabled(receiver.db(), owner, "rest").await,
  }))
}

/// `GET /notice-switches`: both of the calling account's switches as they stand.
pub async fn switches(State(served): State<Served>, headers: HeaderMap) -> Answered {
  standing(&served, &headers).await
}

/// `PUT /notice-switches/{kind}`: one switch moved, answered with both as they now stand.
pub async fn switch(
  State(served): State<Served>,
  Path(kind): Path<String>,
  headers: HeaderMap,
  body: Bytes,
) -> Answered {
  if !KINDS.contains(&kind.as_str()) {
    return Err(refused(
      StatusCode::NOT_FOUND,
      "not-found",
      &format!("No notice switch is named {kind}."),
    ));
  }

  let on = serde_json::from_slice::<Value>(&body)
    .ok()
    .and_then(|asked| asked.get("on").and_then(Value::as_bool))
    .ok_or_else(|| refused(StatusCode::BAD_REQUEST, "bad-request", "on is a boolean."))?;
  let receiver = &served.receiver;
  let owner = accounts_room(&served, &headers).await?;

  rows::set_notice(receiver.db(), owner, &kind, on)
    .await
    .map_err(|why| refused(StatusCode::INTERNAL_SERVER_ERROR, "failed", &why.to_string()))?;

  standing(&served, &headers).await
}
