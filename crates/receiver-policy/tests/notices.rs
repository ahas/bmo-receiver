//! A string of the policy is short: one line of one sentence, at most `MOST` characters beside its marks, so a
//! fixed rule repeated on a notice fails here and goes into the receiver's system prompt instead. What is longer
//! by design is listed below with the rule it is let off and why.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use receiver_policy::chat_round::CHAT_ROUND;
use regex::Regex;
use toml::{Table, Value};

const MOST: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Rule {
  Long,
  Sentences,
  Lines,
}

use Rule::*;

struct Exempt {
  file: &'static str,
  // A key of its own, or a table and all under it, the empty one being the whole file.
  keys: &'static [&'static str],
  rules: &'static [Rule],
  why: &'static str,
}

// Held key by key, so a notice added later is held to the rules until it is listed.
const EXEMPT: &[Exempt] = &[
  Exempt {
    file: "fixed-lines.toml",
    keys: &["sentences", "choices", "timed"],
    rules: &[Sentences],
    why: "a line a room is told, read by its people in their language",
  },
  Exempt {
    file: "words/en.toml",
    keys: &["claim"],
    rules: &[Long],
    why: "a pattern a reply is read by, never sent",
  },
  Exempt {
    file: "roads.toml",
    keys: &["record.shows", "federation.shows"],
    rules: &[Long],
    why: "what a road declares its readers see, different from road to road",
  },
  Exempt {
    file: "roads.toml",
    keys: &["record.shows"],
    rules: &[Sentences],
    why: "what a road declares its readers see, different from road to road",
  },
  Exempt {
    file: "owner-facts.toml",
    keys: &["road.closed", "road.moved"],
    rules: &[Sentences],
    why: "the facts of one move, each of them that move's own",
  },
  Exempt {
    file: "owner-facts.toml",
    keys: &["worker_downgraded.kept"],
    rules: &[Long],
    why: "what became of the session, said once for one downgrade",
  },
  Exempt {
    file: "chat-round.toml",
    keys: &["group_lane.judge"],
    rules: &[Long, Sentences, Lines],
    why: "a model's whole instruction, sent alone for one judgement and held word for word as measured",
  },
  Exempt {
    file: "chat-round.toml",
    keys: &["group_lane.turn_cut"],
    rules: &[Long, Sentences],
    why: "rare, told only to a supervisor whose line was stopped, on the turn that follows",
  },
  Exempt {
    file: "chat-round.toml",
    keys: &["live_lane.answer_first", "live_lane.answer_new"],
    rules: &[Sentences],
    why: "a turn's thinking is lessened only at the end of its own words",
  },
  Exempt {
    file: "chat-round.toml",
    keys: &["live_lane.first_said"],
    rules: &[Long, Sentences],
    why: "told once a turn beside the words already heard, where leaving them at that has to be the usual case",
  },
  Exempt {
    file: "chat-round.toml",
    keys: &["live_lane.first_words_prompt"],
    rules: &[Long, Sentences, Lines],
    why: "the whole of what a program of its own is asked, one fact a line",
  },
  Exempt {
    file: "spoken-words.toml",
    keys: &["instruction"],
    rules: &[Long, Sentences, Lines],
    why: "the whole instruction of the mending question, sent with it and kept in no prompt",
  },
  Exempt {
    file: "talk-review.toml",
    keys: &["line"],
    rules: &[Long, Sentences, Lines],
    why: "a rare long procedure, once after a talk, cheaper sent than kept in every prompt",
  },
  Exempt {
    file: "voice-briefing.toml",
    keys: &[
      "figures_note",
      "first_unread_note",
      "first_refused_note",
      "unread_note",
      "changed_note",
      "read_back_note",
      "polite_note",
      "casual_note",
      "speech_note",
    ],
    rules: &[Long],
    why: "appended to the narrator's role prompt for one asking, each only where its case is",
  },
  Exempt {
    file: "voice-briefing.toml",
    keys: &[
      "figures_note",
      "first_unread_note",
      "first_refused_note",
      "unread_note",
      "refused_note",
      "changed_note",
      "read_back_note",
      "readings_note",
      "speech_note",
    ],
    rules: &[Sentences],
    why: "appended to the narrator's role prompt for one asking, each only where its case is",
  },
  Exempt {
    file: "voice-briefing.toml",
    keys: &["pick_note"],
    rules: &[Long, Sentences, Lines],
    why: "sent alone for one picking, only where a text holds a word read two ways, its words listed below it",
  },
  Exempt {
    file: "voice-briefing.toml",
    keys: &["unsaid_notice"],
    rules: &[Long, Sentences],
    why: "rare, told once until words are heard there again",
  },
  Exempt {
    file: "chat-round.toml",
    keys: &["handed.spoken"],
    rules: &[Sentences],
    why: "the head of a handed voice note's own words",
  },
  Exempt {
    file: "chat-round.toml",
    keys: &["handed.relay_dropped"],
    rules: &[Long, Sentences],
    why: "a rare answer to a refused ask, which says why where it is met",
  },
  Exempt {
    file: "chat-round.toml",
    keys: &["instructions.room_removed"],
    rules: &[Long],
    why: "a rare line saying why kept work arrives in another room",
  },
  Exempt {
    file: "chat-round.toml",
    keys: &["live_lane.opening"],
    rules: &[Long, Sentences],
    why: "once as a talk opens, before the talk's rules are read",
  },
  Exempt {
    file: "chat-round.toml",
    keys: &["group_lane.rules"],
    rules: &[Long, Sentences],
    why: "once as a session joins a talk of several, the rules of that talk alone",
  },
  Exempt {
    file: "chat-round.toml",
    keys: &["live_lane.summary_ask"],
    rules: &[Long, Sentences],
    why: "a rare long procedure, once as a talk ends",
  },
  Exempt {
    file: "chat-round.toml",
    keys: &["live_lane.held_call", "live_lane.report_asked"],
    rules: &[Sentences, Lines],
    why: "the line, then what was held or said below it",
  },
  Exempt {
    file: "chat-round.toml",
    keys: &[
      "live_lane.note_renewed",
      "live_lane.lines_row",
      "live_lane.summary_row",
      "live_lane.report_row",
      "live_lane.handed_down",
      "live_lane.handed_sent",
    ],
    rules: &[Lines],
    why: "the line, then the words' own body below it",
  },
];

// A `{name}` a string is filled by, which counts for nothing of its length.
static MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\{\w*\}").unwrap());
static SECOND_SENTENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[.!?:;]\s+[A-Z]").unwrap());

fn broken(text: &str) -> Vec<Rule> {
  let said = MARK.replace_all(text, "");

  [
    (Long, said.chars().count() > MOST),
    (Sentences, SECOND_SENTENCE.is_match(&said)),
    (Lines, said.contains('\n')),
  ]
  .into_iter()
  .filter_map(|(rule, breaks)| breaks.then_some(rule))
  .collect()
}

fn strings(at: String, value: &Value, out: &mut Vec<(String, String)>) {
  let under = |name: &str| if at.is_empty() { name.to_owned() } else { format!("{at}.{name}") };

  match value {
    Value::String(text) => out.push((at, text.clone())),
    Value::Table(table) => {
      for (name, value) in table {
        strings(under(name), value, out);
      }
    }
    Value::Array(array) => {
      for (index, value) in array.iter().enumerate() {
        strings(under(&index.to_string()), value, out);
      }
    }
    _ => {}
  }
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
  for entry in std::fs::read_dir(dir).unwrap() {
    let path = entry.unwrap().path();

    if path.is_dir() {
      files(&path, out);
    } else if path.extension().is_some_and(|extension| extension == "toml") {
      out.push(path);
    }
  }
}

fn covers(key: &str, listed: &str) -> bool {
  listed.is_empty() || key.strip_prefix(listed).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

#[test]
fn every_policy_string_is_one_short_sentence_unless_listed_with_why() {
  let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../policy");
  let mut paths = Vec::new();
  let mut used = HashSet::new();
  let mut failed = Vec::new();

  files(&root, &mut paths);
  assert!(!paths.is_empty());
  for path in paths {
    let file = path.strip_prefix(&root).unwrap().to_string_lossy().into_owned();
    let table: Table = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let mut said = Vec::new();

    strings(String::new(), &Value::Table(table), &mut said);
    for (key, text) in said {
      for rule in broken(&text) {
        let listed = EXEMPT.iter().enumerate().find(|(_, exempt)| {
          exempt.file == file
            && exempt.rules.contains(&rule)
            && exempt.keys.iter().any(|listed| covers(&key, listed))
        });

        match listed {
          Some((at, _)) => {
            used.insert((at, rule as u8));
          }
          None => failed.push(format!("{file} {key}: {rule:?}")),
        }
      }
    }
  }

  assert!(
    failed.is_empty(),
    "a fixed rule belongs in the receiver's system prompt, not on the line; where the text is long by design, list it with why:\n{}",
    failed.join("\n")
  );
  for (at, exempt) in EXEMPT.iter().enumerate() {
    for rule in exempt.rules {
      assert!(
        used.contains(&(at, *rule as u8)),
        "{} {:?} is let off {rule:?} and needs it no more",
        exempt.file,
        exempt.keys
      );
    }
    assert!(!exempt.why.is_empty());
  }
}

// The openers the prompt explains, as agency's tests/server/lines/chat.rs lists them.
#[test]
fn each_short_live_talk_line_opens_on_the_words_the_prompt_explains() {
  let lane = &CHAT_ROUND.live_lane;

  for (line, opener) in [
    (&lane.answer_first, "[live-talk] His turn is over"),
    (&lane.answer_new, "[live-talk] His turn is over"),
    (&lane.held, "[live-talk] Held, unheard"),
    (&lane.held_call, "[held back: held-line] Held, unheard"),
    (&lane.pause, "[live-talk] The talk is quiet"),
    (&lane.piece, "[live-talk] That piece is said"),
  ] {
    assert!(line.starts_with(opener), "{line}");
  }
}
