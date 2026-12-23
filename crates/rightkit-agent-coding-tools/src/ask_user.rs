//! `ask_user` — ask the operator a structured multiple-choice question
//! (Claude-Code `AskUserQuestion` parity).
//!
//! Binary tool-approval already exists, but the agent had no way to ask the
//! operator a *substantive* question — "which auth strategy?", "ship to staging
//! or prod?" — and get a structured answer back mid-run. This tool blocks the
//! turn, surfaces 1-4 questions (each with 2-4 labelled options) to whatever
//! driver is attached (desktop UI, web, Telegram), and returns the chosen
//! answers. Without a driver wired in it fails cleanly so a headless run isn't
//! left hanging.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use serde_json::{json, Value};

/// Told to the model on the no-driver and no-answer paths, so an
/// unattended run keeps going with a stated assumption instead of stalling.
const NO_ANSWER_GUIDANCE: &str =
    "Proceed with a sensible default and state the assumption you made.";

pub struct AskUserTool;

#[async_trait::async_trait]
impl Tool for AskUserTool {
    fn name(&self) -> &str {
        "ask_user"
    }

    fn is_read_only(&self) -> bool {
        // Communication, not a workspace effect: never permission-gated. Runs in
        // the read batch and simply awaits the operator's answer.
        true
    }

    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        // Asking the operator is itself the consent surface; it must never be
        // preceded by a second "Approve request" card (D17: question card).
        Some(rightkit_agent_policy::CapabilityClass::ReadFile)
    }

    fn description(&self) -> &str {
        "Block and ask operator a structured question (1-4 questions, 2-4 options each; multiSelect for multi-choice). Use only for operator decisions, not facts you can find. Fail: headless/no questioner driver."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["questions"],
            "properties": {
                "questions": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 4,
                    "items": {
                        "type": "object",
                        "required": ["question", "header", "options"],
                        "properties": {
                            "question": { "type": "string" },
                            "header": { "type": "string", "description": "Short chip label (max ~12 chars)" },
                            "multiSelect": { "type": "boolean", "description": "Allow multiple selections (default false)" },
                            "options": {
                                "type": "array",
                                "minItems": 2,
                                "maxItems": 4,
                                "items": {
                                    "type": "object",
                                    "required": ["label"],
                                    "properties": {
                                        "label": { "type": "string" },
                                        "description": { "type": "string" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let questions = match args["questions"].as_array() {
            Some(q) if !q.is_empty() => q,
            _ => {
                return ToolResult::error("`questions` must be a non-empty array (1-4 questions).")
            }
        };
        if questions.len() > 4 {
            return ToolResult::error("Too many questions (max 4).");
        }
        for (i, q) in questions.iter().enumerate() {
            if q["question"].as_str().unwrap_or("").trim().is_empty() {
                return ToolResult::error(format!("questions[{i}].question is required."));
            }
            match q["options"].as_array() {
                Some(opts) if (2..=4).contains(&opts.len()) => {
                    for (j, o) in opts.iter().enumerate() {
                        if o["label"].as_str().unwrap_or("").trim().is_empty() {
                            return ToolResult::error(format!(
                                "questions[{i}].options[{j}].label is required."
                            ));
                        }
                    }
                }
                _ => {
                    return ToolResult::error(format!(
                        "questions[{i}].options must have 2-4 entries."
                    ))
                }
            }
        }

        let questioner = match &ctx.questioner {
            Some(q) => q,
            None => {
                return ToolResult::error(format!(
                    "No operator is available to answer (headless run). {NO_ANSWER_GUIDANCE}"
                ))
            }
        };

        // Contract rule 1: no timeout. The wait ends on an answer, a client
        // detach or a cancelled turn (the questioner returns `Err`), never on a timer.
        match questioner.ask(json!(questions)).await {
            // Headless R8 / client-api R36: the host declines for an unattended turn with
            // `{declined: true, reason: "unattended"}`; the model is told nobody could answer.
            Ok(answers) if is_unattended_decline(&answers) => ToolResult::ok(format!(
                "The question was declined because no human is attached to answer it (unattended). \
                 Do not ask again. {NO_ANSWER_GUIDANCE}"
            )),
            Ok(answers) if is_declined(&answers) => ToolResult::ok(
                "The user declined to answer; no option was chosen. Do not ask these questions \
                 again. Proceed with a sensible default and state the assumption you made.",
            ),
            Ok(answers) => ToolResult::ok(render_answers(questions, &answers)),
            Err(e) => ToolResult::error(format!(
                "Question was not answered: {e}. {NO_ANSWER_GUIDANCE}"
            )),
        }
    }
}

/// `{"__declined": true}`: the marker for a declined question (at its index)
/// or, at the top level, for the whole call.
fn is_declined(value: &Value) -> bool {
    value.get("__declined").and_then(Value::as_bool) == Some(true)
        || value.get("declined").and_then(Value::as_bool) == Some(true)
}

/// A whole-call decline made because no human could answer.
fn is_unattended_decline(value: &Value) -> bool {
    is_declined(value) && value.get("reason").and_then(Value::as_str) == Some("unattended")
}

/// Render the operator's answers as readable text for the transcript.
/// `answers` is an object keyed by question index (R40: never by header, which
/// two questions can share); each value is a string, an array of strings, or
/// the per-question declined marker.
fn render_answers(questions: &[Value], answers: &Value) -> String {
    let mut out = Vec::new();
    for (i, q) in questions.iter().enumerate() {
        let header = q["header"].as_str().unwrap_or("");
        let rendered = match answers.get(i.to_string()) {
            Some(value) if is_declined(value) => "declined".to_string(),
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            Some(other) => other.to_string(),
            None => "(no answer)".to_string(),
        };
        let label = if header.is_empty() {
            q["question"].as_str().unwrap_or("Q")
        } else {
            header
        };
        out.push(format!("{label}: {rendered}"));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::UserQuestioner;
    use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
    use std::pin::Pin;
    use std::sync::Arc;
    use tempfile::tempdir;

    fn ctx(root: &std::path::Path) -> ToolContext {
        ToolContext::new("s1", root, PermissionMode::Bypass, WorkspaceTrust::Trusted)
    }

    struct StubQuestioner(Value);
    impl UserQuestioner for StubQuestioner {
        fn ask(
            &self,
            _questions: Value,
        ) -> Pin<Box<dyn std::future::Future<Output = Result<Value, String>> + Send>> {
            let v = self.0.clone();
            Box::pin(async move { Ok(v) })
        }
    }

    fn one_question() -> Value {
        json!({"questions": [{
            "question": "Which database?",
            "header": "Database",
            "options": [
                {"label": "Postgres", "description": "Relational"},
                {"label": "SQLite", "description": "Embedded"}
            ]
        }]})
    }

    /// #161: Esc declines the question only. The tool result is a normal
    /// (non-error) answer telling the model to continue, so the turn goes on.
    #[tokio::test]
    async fn declined_question_is_a_non_error_result_and_the_turn_continues() {
        let dir = tempdir().unwrap();
        let c = ctx(dir.path())
            .with_questioner(Arc::new(StubQuestioner(json!({ "__declined": true }))));

        let r = AskUserTool.execute(one_question(), &c).await;

        assert!(
            !r.is_error,
            "a declined question must not fail the tool call: {}",
            r.content
        );
        assert!(r.content.contains("declined"), "{}", r.content);
        assert!(
            r.content.contains("Proceed with a sensible default"),
            "{}",
            r.content
        );
    }

    #[tokio::test]
    async fn no_questioner_fails_clearly() {
        let dir = tempdir().unwrap();
        let r = AskUserTool.execute(one_question(), &ctx(dir.path())).await;
        assert!(r.is_error);
        assert!(r.content.contains("headless"));
    }

    #[tokio::test]
    async fn returns_rendered_answer() {
        let dir = tempdir().unwrap();
        // Answers are keyed by question index, never by header (R40).
        let c = ctx(dir.path()).with_questioner(Arc::new(StubQuestioner(json!({"0": "Postgres"}))));
        let r = AskUserTool.execute(one_question(), &c).await;
        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("Database: Postgres"));
    }

    /// Nobody is attached: the host declines at once, and the model must not ask again.
    #[tokio::test]
    async fn an_unattended_decline_tells_the_model_that_nobody_can_answer() {
        let dir = tempdir().unwrap();
        let c = ctx(dir.path()).with_questioner(Arc::new(StubQuestioner(
            json!({ "declined": true, "reason": "unattended" }),
        )));

        let r = AskUserTool.execute(one_question(), &c).await;

        assert!(!r.is_error, "{}", r.content);
        assert!(r.content.contains("no human is attached"), "{}", r.content);
        assert!(r.content.contains("Do not ask again"), "{}", r.content);
    }

    /// The wait ended without an answer (cancelled turn, detached client, the host's own limit).
    #[tokio::test]
    async fn a_wait_that_ends_without_an_answer_is_an_error_with_its_reason() {
        struct Ended;
        impl UserQuestioner for Ended {
            fn ask(
                &self,
                _questions: Value,
            ) -> Pin<Box<dyn std::future::Future<Output = Result<Value, String>> + Send>>
            {
                Box::pin(async { Err("question was cancelled".to_string()) })
            }
        }
        let dir = tempdir().unwrap();
        let c = ctx(dir.path()).with_questioner(Arc::new(Ended));

        let r = AskUserTool.execute(one_question(), &c).await;

        assert!(r.is_error);
        assert!(
            r.content.contains("question was cancelled"),
            "{}",
            r.content
        );
        assert!(
            r.content.contains("Proceed with a sensible default"),
            "{}",
            r.content
        );
    }

    #[tokio::test]
    async fn rejects_too_few_options() {
        let dir = tempdir().unwrap();
        let r = AskUserTool
            .execute(
                json!({"questions": [{"question": "Q?", "header": "H", "options": [{"label": "only"}]}]}),
                &ctx(dir.path()),
            )
            .await;
        assert!(r.is_error);
        assert!(r.content.contains("2-4"));
    }

    #[tokio::test]
    async fn rejects_empty_questions() {
        let dir = tempdir().unwrap();
        let r = AskUserTool
            .execute(json!({"questions": []}), &ctx(dir.path()))
            .await;
        assert!(r.is_error);
    }

fn two_questions_one_header() -> Value {
    json!({"questions": [
        {"question": "Which store?", "header": "Pick",
         "options": [{"label": "Postgres"}, {"label": "SQLite"}]},
        {"question": "Which cache?", "header": "Pick",
         "options": [{"label": "Redis"}, {"label": "None"}]}
    ]})
}

/// Answers are keyed by question index, so two questions that share a header each get
/// their own answer.
#[tokio::test]
async fn answers_match_their_question_when_headers_are_shared() {
    let dir = tempdir().unwrap();
    let c = ctx(dir.path()).with_questioner(Arc::new(StubQuestioner(
        json!({"0": "SQLite", "1": ["Redis"]}),
    )));
    let r = AskUserTool.execute(two_questions_one_header(), &c).await;
    assert!(!r.is_error, "{}", r.content);
    assert_eq!(r.content, "Pick: SQLite\nPick: Redis");
}

/// The API form `{"declined": true}` declines one question or the whole call.
#[tokio::test]
async fn api_decline_form_prints_declined_and_whole_call_text_is_reworded() {
    let dir = tempdir().unwrap();
    let c = ctx(dir.path()).with_questioner(Arc::new(StubQuestioner(
        json!({"0": {"declined": true}, "1": ["Redis"]}),
    )));
    let r = AskUserTool.execute(two_questions_one_header(), &c).await;
    assert!(!r.is_error, "{}", r.content);
    assert_eq!(r.content, "Pick: declined\nPick: Redis");

    let whole =
        ctx(dir.path()).with_questioner(Arc::new(StubQuestioner(json!({"declined": true}))));
    let r = AskUserTool.execute(one_question(), &whole).await;
    assert!(!r.is_error, "{}", r.content);
    assert!(r
        .content
        .starts_with("The user declined to answer; no option was chosen."));
    assert!(r.content.contains("state the assumption"), "{}", r.content);
}

/// A declined question carries a per-question marker; the other answers are kept.
#[tokio::test]
async fn one_declined_question_keeps_the_other_answers() {
    let dir = tempdir().unwrap();
    let c = ctx(dir.path()).with_questioner(Arc::new(StubQuestioner(
        json!({"0": "Postgres", "1": {"__declined": true}}),
    )));
    let r = AskUserTool.execute(two_questions_one_header(), &c).await;
    assert!(!r.is_error, "{}", r.content);
    assert_eq!(r.content, "Pick: Postgres\nPick: declined");
}
}
