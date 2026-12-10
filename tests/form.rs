//! The words' form: the scaffolding cut where it begins and a tool call written as text taken out.

use bmo_receiver::form::strip_prompt_scaffolding;

#[test]
fn the_harness_s_scaffolding_is_cut_where_it_begins() {
  assert_eq!(
    strip_prompt_scaffolding("The answer.\n\nNew messages (1):\n[10-09 10:00Z] someone"),
    "The answer.",
  );
  assert_eq!(
    strip_prompt_scaffolding("The answer.\n\nChat -500 (Lab) · a group chat · RESTRICTED · owner 7"),
    "The answer.",
  );
  assert_eq!(strip_prompt_scaffolding("BMO ROOM CONTEXT all of it"), "");
  assert_eq!(strip_prompt_scaffolding("# Context Summary\nold\n---\nThe answer."), "The answer.");
}

#[test]
fn a_tool_call_written_as_text_never_reaches_a_room() {
  let call = "<tool_call>\n<function=mcp__job__job_reports_probe>\n<parameter=itemId>\n694\n</parameter>\n</function>\n</tool_call>";

  assert_eq!(strip_prompt_scaffolding(call), "", "a call alone is no message");
  assert_eq!(
    strip_prompt_scaffolding(&format!("Here is what I found.\n\n{call}\n\nThe rest of the answer.")),
    "Here is what I found.\n\n\n\nThe rest of the answer."
  );
  assert_eq!(
    strip_prompt_scaffolding(&format!("```\n{call}\n```")),
    format!("```\n{call}\n```"),
    "a call quoted in a fenced block stays"
  );
  assert_eq!(
    strip_prompt_scaffolding("<|tool_call|>probe<|/tool_call|>"),
    "",
    "the other wrapper a model writes goes too"
  );
}

#[test]
fn a_verdict_carries_the_first_line_or_nothing() {
  use bmo_receiver::chat::turnover::verdict_of;

  assert_eq!(verdict_of("Right, it is done.\n\nMore."), "REPLY: Right, it is done.");
  assert_eq!(verdict_of("   "), "SKIP");
}
