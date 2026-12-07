//! Naming the agent on the rows the record kept before it marked whose a line is (docs/messages.md, 「The
//! archive」). Every reading of whose a kept line is reads the agent the row names, never a sender's number; rows
//! kept before the receiver wrote that mark stand under an agent's own number with no agent on them. The pass names
//! them after the agent the record already names under the same number, and only where nothing says the row could
//! be a person's: the number stands as one agent's alone, it is none of the readings the receiver has of a person,
//! the row stands under a name the agent's own rows there stand under, and it was not heard through a person's
//! account. A number the web unit cannot be asked about waits, and the pass is asked again until none waits. It
//! writes nothing on a row already named, so it runs at every start and is a no-op once it has run.

use std::time::Duration;

use crate::store::Fault;
use crate::{all, run};

use super::{Receiver, ownership};

/// One number whose unnamed rows took the agent the record names under it.
pub struct Named {
  pub sender: i64,
  pub agent: String,
  pub rows: u64,
}

/// What one pass did: the numbers it wrote on, and those it left until the web unit answers for them.
pub struct Pass {
  pub named: Vec<Named>,
  pub waiting: Vec<i64>,
}

/// Names the agent on every unnamed row under a number that stands as one agent's own.
pub async fn name(receiver: &Receiver) -> Result<Pass, Fault> {
  let db = receiver.db();
  let numbers = all(
    db,
    r#"SELECT "sender_id", min("agent_name") AS "agent" FROM "messages"
       WHERE "agent_name" IS NOT NULL AND "sender_id" IS NOT NULL
       GROUP BY "sender_id" HAVING count(DISTINCT "agent_name") = 1"#,
    vec![],
  )
  .await?;
  let mut pass = Pass {
    named: Vec::new(),
    waiting: Vec::new(),
  };

  for row in numbers {
    let sender: i64 = row.try_get("", "sender_id")?;
    let agent: String = row.try_get("", "agent")?;

    match ownership::persons_number_reading(receiver, sender).await? {
      Some(true) => continue,
      None => {
        pass.waiting.push(sender);
        continue;
      }
      Some(false) => {}
    }

    let rows = run(
      db,
      r#"UPDATE "messages" SET "agent_name" = $2
         WHERE "sender_id" = $1 AND "agent_name" IS NULL AND "reader_account" IS NULL
           AND "sender_name" IN (
             SELECT DISTINCT "sender_name" FROM "messages" WHERE "sender_id" = $1 AND "agent_name" = $2
           )"#,
      vec![sender.into(), agent.clone().into()],
    )
    .await?;

    if rows > 0 {
      pass.named.push(Named {
        sender,
        agent,
        rows,
      });
    }
  }

  Ok(pass)
}

/// The pass as the service runs it beside its serve: asked again every `every` while a number waits on the web
/// unit, at most `tries` times, each pass said in the journal.
pub async fn at_start(receiver: &Receiver, every: Duration, tries: u32) {
  for _ in 0..tries {
    match name(receiver).await {
      Ok(pass) => {
        for number in &pass.named {
          println!(
            "bmo-receiver: {} old row(s) under {} named as {}'s",
            number.rows, number.sender, number.agent
          );
        }

        if pass.waiting.is_empty() {
          return;
        }

        println!(
          "bmo-receiver: the old rows under {:?} wait until the web unit answers for them",
          pass.waiting
        );
      }
      Err(why) => println!("bmo-receiver: the old rows were not named: {}", why.detail),
    }

    tokio::time::sleep(every).await;
  }
}
