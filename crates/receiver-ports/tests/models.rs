use receiver_ports::PortFailure;
use receiver_ports::models::{HttpModels, Models, Verdict};
use serde_json::json;

use crate::stand_in::StandIn;

const ROUTE: &str = "POST /v1/chat/completions";

#[tokio::test]
async fn a_judgement_is_asked_of_the_features_agent_and_only_the_two_verdicts_are_taken() {
  let unit = StandIn::start().await;
  let models = HttpModels::new(&unit.peer("gateway-key"));
  let asked = async |content: &str| {
    unit.answer(ROUTE, 200, json!({ "choices": [{ "message": { "content": content } }] }));
    models.verdict("feature-a", "judge this", "words").await
  };

  assert_eq!(asked(r#"{"verdict":"stop"}"#).await, Ok(Verdict::Stop));
  assert_eq!(asked("```json\n{\"verdict\": \"go_on\"}\n```").await, Ok(Verdict::GoOn));
  assert!(matches!(asked(r#"{"verdict":"perhaps"}"#).await, Err(PortFailure::Undecodable { .. })));

  let call = unit.calls().remove(0);
  let body = call.body.unwrap();

  assert_eq!(call.authorization.as_deref(), Some("Bearer gateway-key"));
  assert_eq!(body["model"], "agent:feature-a");
  assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
  assert_eq!(body["messages"][0]["content"], "judge this");
}
