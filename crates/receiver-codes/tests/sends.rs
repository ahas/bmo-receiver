use receiver_codes::{SendRefusal, held_back};

#[test]
fn a_send_stopped_on_purpose_is_read_by_its_code_and_a_failed_one_is_not() {
  let agent = || "agent-a".to_owned();
  let stopped = [
    (
      SendRefusal::NewWords {
        room: 1,
        words: "a line".to_owned(),
      },
      "new-words",
    ),
    (
      SendRefusal::Quiet {
        agent: agent(),
        room: 1,
      },
      "quiet",
    ),
    (
      SendRefusal::Closing {
        agent: agent(),
        room: 1,
      },
      "closing",
    ),
    (
      SendRefusal::NoRound {
        agent: agent(),
        room: 1,
      },
      "no-round",
    ),
    (SendRefusal::Overtaken { agent: agent() }, "overtaken"),
  ];

  for (stop, code) in stopped {
    assert_eq!(held_back(&stop.to_string()), Some(code), "{stop}");
  }

  let failed = [
    SendRefusal::LineTakenBack {
      why: "the disk is full".to_owned(),
    },
    SendRefusal::AnotherAgentsRoom { agent: agent() },
  ];

  for failure in failed {
    assert_eq!(held_back(&failure.to_string()), None, "{failure}");
  }
}
