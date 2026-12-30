//! Who answers a line said in a talk of several.

use bmo_receiver::group_talk::addressed::{Exchange, Forwardness, Line, Seated, Turns, turns};
use bmo_receiver::receiver::wake::agents::Designated;
use receiver_ports::agency::Agent;

const FOLLOW: i64 = 1_000;

fn seat(name: &str, called: &str, forwardness: Forwardness) -> Seated {
  let agent: Agent = serde_json::from_value(serde_json::json!({ "name": name, "label": called })).unwrap();

  Seated {
    agent: Designated::of(&agent, ""),
    forwardness,
    muted: false,
    speakers_own: false,
  }
}

fn seats() -> Vec<Seated> {
  let mut seats = vec![
    seat("agent-a", "Ari", Forwardness::Asked),
    seat("agent-b", "Ben", Forwardness::Asked),
    seat("agent-c", "Cleo", Forwardness::Asked),
  ];

  seats[1].speakers_own = true;
  seats
}

fn line(words: &str) -> Line<'_> {
  Line {
    words,
    people: &[],
    exchange: None,
    spoke_last: None,
    stopped: None,
    at: 10_000,
    follow_ms: FOLLOW,
  }
}

fn asked(names: &[&str]) -> Turns {
  Turns {
    asked: names.iter().map(|&name| name.to_owned()).collect(),
    ..Turns::default()
  }
}

#[test]
fn a_name_gives_the_turn_to_the_ones_called_in_the_order_called() {
  assert_eq!(turns(&line("Cleo and Ari, look"), &seats()), asked(&["agent-c", "agent-a"]));

  let mut muted = seats();

  muted[0].muted = true;

  assert_eq!(turns(&line("Ari, look"), &muted), Turns::default(), "nobody stands in for a muted one");
}

#[test]
fn words_put_to_another_person_are_no_supervisors() {
  let people = ["Dana".to_owned()];
  let said = Line {
    people: &people,
    ..line("Dana, are you there")
  };

  assert_eq!(turns(&said, &seats()), Turns::default());
}

#[test]
fn the_one_being_talked_with_goes_on_until_the_exchange_is_old() {
  let exchange = Some(Exchange {
    agent: "agent-c",
    at: 9_500,
  });
  let said = Line {
    exchange,
    ..line("and the next one")
  };

  assert_eq!(turns(&said, &seats()), asked(&["agent-c"]));

  let later = Line {
    at: 9_500 + FOLLOW + 1,
    ..said
  };

  assert_eq!(turns(&later, &seats()).asked, Vec::<String>::new());
}

#[test]
fn words_to_nobody_go_to_one_candidate_alone() {
  let candidate = |said: &Line<'_>, seats: &[Seated]| turns(said, seats).candidate;
  let said = line("what a day");

  assert_eq!(candidate(&said, &seats()).as_deref(), Some("agent-b"), "the speaker's own");

  let after = Line {
    spoke_last: Some("agent-c"),
    ..said
  };

  assert_eq!(candidate(&after, &seats()).as_deref(), Some("agent-c"), "who spoke last");

  let mut nobodys = seats();

  nobodys[1].speakers_own = false;

  assert_eq!(candidate(&said, &nobodys).as_deref(), Some("agent-a"), "the first seat");
}

#[test]
fn a_forward_supervisor_is_given_more_lines_to_decide_on() {
  let mut forward = seats();

  forward[0].forwardness = Forwardness::Pauses;
  forward[2].forwardness = Forwardness::Free;

  let open = turns(&line("what a day"), &forward);

  assert_eq!(open.pausing, ["agent-a"]);
  assert_eq!(open.free, ["agent-c"]);

  let called = turns(&line("Ben, look"), &forward);

  assert_eq!(called.pausing, Vec::<String>::new());
  assert_eq!(called.free, ["agent-c"]);
}

#[test]
fn the_one_the_words_stopped_is_asked_after_those_called_whoever_else_they_name() {
  let people = ["Dana".to_owned()];
  let said = Line {
    people: &people,
    stopped: Some("agent-c"),
    ..line("Dana, hold that thought")
  };

  assert_eq!(turns(&said, &seats()), asked(&["agent-c"]));

  let called = Line {
    words: "Ari, and you, stop",
    ..said
  };

  assert_eq!(turns(&called, &seats()), asked(&["agent-a", "agent-c"]));
}
