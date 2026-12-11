//! Who drives the receiver's news: the caller's own word flattened to one line and cut to what a journal line
//! carries, and the one line a windowful of calls is named by.

use bmo_receiver::events::relay::{WHO_LIMIT, relay_caller};

#[test]
fn a_caller_is_one_line_cut_short_and_unnamed_where_it_said_nothing() {
  assert_eq!(relay_caller(Some("  todo.ts[1]\n forged  ")), "todo.ts[1] forged");
  assert_eq!(relay_caller(Some(" \n")), "unnamed");
  assert_eq!(relay_caller(None), "unnamed");
  let long = "a very long word that some caller writes about itself over and over again and again";

  assert_eq!(relay_caller(Some(long)).chars().count(), WHO_LIMIT);
}
