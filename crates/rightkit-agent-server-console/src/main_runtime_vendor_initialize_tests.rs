use super::{claude_initialize_answer, claude_turn_stdin};

#[test]
fn initialize_goes_before_the_prompt_and_its_answer_is_recognised() {
    let stdin = claude_turn_stdin("rk-initialize-1", "{\"type\":\"user\"}\n");
    let mut lines = stdin.lines();
    let first: serde_json::Value =
        serde_json::from_str(lines.next().expect("initialize line")).expect("json");
    assert_eq!(first["type"], "control_request");
    assert_eq!(first["request"]["subtype"], "initialize");
    assert_eq!(lines.next(), Some("{\"type\":\"user\"}"));

    let answer = serde_json::json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": "rk-initialize-1",
            "response": { "models": [] }
        }
    })
    .to_string();
    assert_eq!(
        claude_initialize_answer(&answer, "rk-initialize-1"),
        Some(Ok(serde_json::json!({ "models": [] })))
    );
    assert_eq!(claude_initialize_answer(&answer, "rk-initialize-2"), None);
}
