//! The words this service's lines open on stand in the pieces it declares for the agents' prompts.

const LINES: &str = include_str!("../deploy/guidance/chat-lines.md");
const SELF: &str = include_str!("../deploy/guidance/chat-self.md");
const ANSWERING: &str = include_str!("../deploy/guidance/chat-answering.md");
const TAGS: &str = include_str!("../deploy/guidance/chat-tags.md");
const TALK: &str = include_str!("../deploy/guidance/live-talk.md");
const APART: &str = include_str!("../deploy/guidance/live-talk-apart.md");
const WORKING: &str = include_str!("../deploy/guidance/live-talk-working.md");
const BESIDE: &str = include_str!("../deploy/guidance/live-talk-beside.md");

#[test]
fn every_tag_a_line_of_the_receiver_opens_on_is_told() {
  let page = [LINES, SELF, ANSWERING, TAGS].join("\n");

  for said in [
    "[voice]",
    "[again]",
    "[room:<id>]",
    "[time:<MM-DD HH:MM>]",
    "[other-language:unsure]",
    "[elsewhere]",
    "[language]",
    "[voice-briefing]",
    "[handed]",
    "[talk]",
  ] {
    assert!(page.contains(said), "{said} is not told");
  }
}

#[test]
fn every_short_line_of_a_live_talk_is_told() {
  let talk = [TALK, APART, WORKING, BESIDE].join("\n");

  for said in [
    "answer owed",
    "His turn is over",
    "Held, unheard",
    "The talk is quiet",
    "That piece is said",
  ] {
    assert!(talk.contains(said), "{said} is not told");
  }
}
