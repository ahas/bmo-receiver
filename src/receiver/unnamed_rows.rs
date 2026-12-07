//! Naming the agent on the rows the record kept before it marked whose a line is (docs/messages.md, 「The
//! archive」). Every reading of whose a kept line is reads the agent the row names, never a sender's number; rows
//! kept before the receiver wrote that mark stand under an agent's own number with no agent on them. The pass names
//! them after the agent the record already names under the same number, and only where nothing says the number
//! could be a person's: it stands as one agent's alone, it is none of the readings the receiver has of a person,
//! and the row was not heard through a person's account. It writes nothing on a row already named, so it runs at
//! every start and is a no-op once it has run.

use crate::store::Fault;
use crate::{all, run};

use super::{Receiver, ownership};

/// One number the record names exactly one agent under, and how many unnamed rows stand under it.
pub struct Named {
  pub sender: i64,
  pub agent: String,
  pub rows: u64,
}

/// Names the agent on every unnamed row under a number that stands as one agent's own, returning each number it
/// wrote on.
pub async fn name(receiver: &Receiver) -> Result<Vec<Named>, Fault> {
  let db = receiver.db();
  let numbers = all(
    db,
    r#"SELECT "sender_id", min("agent_name") AS "agent" FROM "messages"
       WHERE "agent_name" IS NOT NULL AND "sender_id" IS NOT NULL
       GROUP BY "sender_id" HAVING count(DISTINCT "agent_name") = 1"#,
    vec![],
  )
  .await?;
  let mut named = Vec::new();

  for row in numbers {
    let sender: i64 = row.try_get("", "sender_id")?;
    let agent: String = row.try_get("", "agent")?;

    if ownership::maybe_a_persons_number(receiver, sender).await? {
      continue;
    }

    let rows = run(
      db,
      r#"UPDATE "messages" SET "agent_name" = $2
         WHERE "sender_id" = $1 AND "agent_name" IS NULL AND "reader_account" IS NULL"#,
      vec![sender.into(), agent.clone().into()],
    )
    .await?;

    if rows > 0 {
      named.push(Named {
        sender,
        agent,
        rows,
      });
    }
  }

  Ok(named)
}
