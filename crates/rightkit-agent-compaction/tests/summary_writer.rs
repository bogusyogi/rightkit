//! Regression checks for what the summary writer is shown.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use rightkit_agent_compaction::compactor::{
    format_message_for_summarizer, CompactError, Compactor, FallibleSummarizer,
};
use rightkit_agent_compaction::transcript::Transcript;
use rightkit_agent_engine_protocol::{ToolCall, TranscriptMessage};

#[derive(Default)]
struct Recorder(Mutex<String>);

#[async_trait]
impl FallibleSummarizer for Recorder {
    async fn try_summarize(
        &self,
        messages: &[TranscriptMessage],
        _prior_summary: Option<&str>,
    ) -> Result<String, CompactError> {
        let mut shown = self.0.lock().unwrap();
        for message in messages {
            shown.push_str(&format_message_for_summarizer(message));
            shown.push('\n');
        }
        Ok("## Goal\nRepair the parser".into())
    }
}

const REQUEST: &str = "Repair the parser in src/a.rs";

/// Compacts a session of many file edits, then the user's latest request; returns what the summary writer was shown.
async fn shown_to_summary_writer() -> String {
    let mut transcript = Transcript::new();
    transcript.push_user("Look at the parser");
    for n in 0..20 {
        let call = ToolCall {
            id: format!("c{n}"),
            name: "edit_file".into(),
            arguments_json: r#"{"path":"src/a.rs"}"#.into(),
            extra_content: None,
        };
        transcript.push_assistant(format!("Edit {n}."), None, vec![call]);
        transcript.push_tool_result(format!("c{n}"), "ok", false);
    }
    transcript.push_user(REQUEST);
    transcript.push_assistant("On it.", None, Vec::new());
    let recorder = Arc::new(Recorder::default());
    let workspace = tempfile::tempdir().unwrap();
    Compactor::new(4, 1)
        .compact_authoritative(&mut transcript, recorder.clone(), "s1", workspace.path())
        .await
        .expect("compaction")
        .expect("a summary was due");
    let shown = recorder.0.lock().unwrap().clone();
    shown
}

#[tokio::test]
async fn f28_summary_writer_sees_tool_calls() {
    let shown = shown_to_summary_writer().await;
    assert!(
        shown.contains(r#"[Call] edit_file {"path":"src/a.rs"}"#),
        "F28: the summary writer is not shown the tool calls"
    );
}

#[tokio::test]
async fn f29_summary_writer_sees_request_and_that_it_stays() {
    let shown = shown_to_summary_writer().await;
    assert!(
        shown.contains(REQUEST) && shown.contains("stays in the conversation word for word"),
        "F29: the summary writer is not told the request stays"
    );
}
