//! Which of a send's words answer its own line (docs/instruction.md, 「The situation note」).

use bmo_receiver::chat::conversation::{Entered, Reply};
use bmo_receiver::chat::own_answer::picked;
use receiver_ports::agency::RunLine;

use crate::integration::common::session::run_line;

const NOTE: &str = "The kettle order waits on a colour.";
const LAST: &str = "The drill is on the shelf.";

fn at(after: i64) -> Entered {
  Entered { after, now: false }
}

// What the case shows, the run's log, what was pushed and the answer told apart.
type Case<'a> = (&'a str, &'a [RunLine], Vec<Entered>, Option<&'a str>);

#[test]
fn the_answer_to_the_send_s_line_is_told_apart_from_what_was_said_to_pushed_words() {
  let plain: Vec<RunLine> = vec![
    run_line(1, "text", Some("a"), NOTE),
    run_line(2, "text", Some("b"), LAST),
    run_line(3, "end", None, ""),
  ];
  let worked: Vec<RunLine> = vec![
    run_line(1, "text", Some("a"), "Let me look."),
    run_line(2, "tool", Some("a"), "{}"),
    run_line(3, "tool-result", None, "two rows"),
    run_line(4, "text", Some("b"), NOTE),
    run_line(5, "end", None, ""),
  ];
  let unnamed: Vec<RunLine> = vec![run_line(1, "text", None, NOTE)];
  let cases: [Case; 9] = [
    ("nothing pushed", &plain, vec![], Some(NOTE)),
    ("words after the answer", &plain, vec![at(1)], Some(NOTE)),
    ("words before the first output", &plain, vec![at(0)], None),
    ("a call's own words are no answer", &worked, vec![], Some(NOTE)),
    ("words after the last result", &worked, vec![at(3)], Some(NOTE)),
    ("words before that result", &worked, vec![at(2)], None),
    (
      "words read at once",
      &worked,
      vec![Entered {
        after: 3,
        now: true,
      }],
      None,
    ),
    ("no request named", &unnamed, vec![], Some(LAST)),
    ("no request named and words pushed", &unnamed, vec![at(1)], None),
  ];

  for (what, lines, pushed, expected) in cases {
    let reply = Reply {
      text: LAST.to_owned(),
      pushed,
      ..Reply::default()
    };

    assert_eq!(picked(lines, &reply).as_deref(), expected, "{what}");
  }
}
