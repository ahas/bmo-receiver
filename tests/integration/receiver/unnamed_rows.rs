//! Naming the agent on rows kept before the record marked whose a line is (docs/messages.md, 「The archive」): an
//! unnamed row under a number the record names one agent under takes that agent; the owner's number, a number the
//! web unit links to a user, a number two agents stand under, a row heard through a person's account and a row
//! under a name the agent's own rows never stand under are left as they stand; a number the web unit cannot be
//! asked about waits until it can; and the pass asked again writes nothing.

use std::sync::atomic::Ordering;

use bmo_receiver::data_root::DataRoot;
use bmo_receiver::receiver::unnamed_rows;

use crate::integration::common::Scratch;
use crate::integration::common::units::{AGENT, OWNER, StandInChat, standing};

const ROOM: i64 = -7_901;
const ROAD: &str = "road-a";
const ACCOUNT: i64 = 1;
/// The bot's own number, which the record names the agent under.
const BOT: i64 = 8_700;
/// A person the web unit links to a user, under whom an agent line was once kept.
const MEMBER: i64 = 4_242;
/// A number two agents stand under.
const SHARED: i64 = 8_800;
const OTHER_AGENT: &str = "agent-b";

async fn row(scratch: &Scratch, message: i64, sender: i64, agent: Option<&str>, reader: Option<i64>) {
  named_row(scratch, message, sender, "sender-name", agent, reader).await;
}

async fn named_row(
  scratch: &Scratch,
  message: i64,
  sender: i64,
  name: &str,
  agent: Option<&str>,
  reader: Option<i64>,
) {
  scratch
    .run(
      r#"INSERT INTO "messages" ("chat_id", "message_id", "sender_id", "sender_name", "sent_at", "text", "via", "agent_name", "reader_account")
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"#,
      vec![
        ROOM.into(),
        message.into(),
        sender.into(),
        name.into(),
        (1_760_000_000_000 + message).into(),
        "words".into(),
        ROAD.into(),
        agent.into(),
        reader.into(),
      ],
    )
    .await;
}

async fn agents(scratch: &Scratch) -> Vec<String> {
  scratch
    .texts(&format!(
      r#"SELECT concat_ws('|', "message_id", COALESCE("agent_name", '~')) FROM "messages"
         WHERE "chat_id" = {ROOM} ORDER BY "message_id""#
    ))
    .await
}

#[tokio::test]
async fn old_rows_under_an_agents_own_number_take_its_name_and_no_persons_row_does() {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let stand = standing(scratch.db(), DataRoot::new(data.path()), vec![StandInChat::new(ROAD).into()]);

  stand.web.linking(MEMBER, "member-name".to_owned());

  // The bot's number: one line the record marked, two it kept before marking, one heard through an account.
  row(&scratch, 1, BOT, Some(AGENT), None).await;
  row(&scratch, 2, BOT, None, None).await;
  row(&scratch, 3, BOT, None, None).await;
  row(&scratch, 4, BOT, None, Some(ACCOUNT)).await;
  // A line under the same number filed under a name the agent's own rows there never carry.
  named_row(&scratch, 5, BOT, "member-of-the-room", None, None).await;
  // The owner's number, where the agent once answered through his account: his own lines stay his.
  row(&scratch, 10, OWNER, Some(AGENT), None).await;
  row(&scratch, 11, OWNER, None, None).await;
  // A linked person's number, the same.
  row(&scratch, 20, MEMBER, Some(AGENT), None).await;
  row(&scratch, 21, MEMBER, None, None).await;
  // A number two agents stand under says nothing of which one a row would be.
  row(&scratch, 30, SHARED, Some(AGENT), None).await;
  row(&scratch, 31, SHARED, Some(OTHER_AGENT), None).await;
  row(&scratch, 32, SHARED, None, None).await;

  let pass = unnamed_rows::name(&stand.receiver).await.unwrap();

  assert!(pass.waiting.is_empty());
  assert_eq!(
    pass
      .named
      .iter()
      .map(|number| (number.sender, number.agent.as_str(), number.rows))
      .collect::<Vec<_>>(),
    [(BOT, AGENT, 2)],
    "only the bot's two old rows are named"
  );
  assert_eq!(
    agents(&scratch).await,
    [
      "1|agent-a",
      "2|agent-a",
      "3|agent-a",
      "4|~",
      "5|~",
      "10|agent-a",
      "11|~",
      "20|agent-a",
      "21|~",
      "30|agent-a",
      "31|agent-b",
      "32|~"
    ],
    "the row heard through an account, the row under another name, the persons' rows and the shared number's row \
     stand as they were"
  );

  let again = unnamed_rows::name(&stand.receiver).await.unwrap();

  assert!(again.named.is_empty(), "asked again, the pass writes nothing");
}

#[tokio::test]
async fn a_number_the_web_unit_cannot_be_asked_about_waits_until_it_answers() {
  let scratch = Scratch::new().await;
  let data = tempfile::tempdir().unwrap();
  let stand = standing(scratch.db(), DataRoot::new(data.path()), vec![StandInChat::new(ROAD).into()]);

  row(&scratch, 1, BOT, Some(AGENT), None).await;
  row(&scratch, 2, BOT, None, None).await;

  stand.web.linking_nothing();

  let waiting = unnamed_rows::name(&stand.receiver).await.unwrap();

  assert!(waiting.named.is_empty(), "a number that may be a linked person's is never named");
  assert_eq!(waiting.waiting, [BOT], "and it is said to wait");
  assert_eq!(agents(&scratch).await, ["1|agent-a", "2|~"]);

  stand.web.links_down.store(false, Ordering::SeqCst);

  let answered = unnamed_rows::name(&stand.receiver).await.unwrap();

  assert!(answered.waiting.is_empty());
  assert_eq!(
    agents(&scratch).await,
    ["1|agent-a", "2|agent-a"],
    "once the web unit answers, the row is named"
  );
}
