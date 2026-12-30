// Turn-loop recovery: malformed tool calls, a cut stream, and tasks across compactions.

use super::*;
use crate::llm::{LlmResponse, LlmResponseStream, LlmStreamEvent};
use std::collections::VecDeque;
use std::sync::Mutex;

enum Reply {
    /// Stream events, then an optional stream error.
    Events(Vec<LlmStreamEvent>, Option<&'static str>),
    /// A completed turn through the non-streaming seam.
    Complete(LlmResponse),
}

struct Script(Mutex<VecDeque<Reply>>);

#[async_trait::async_trait]
impl LlmClient for Script {
    async fn complete(&self, _messages: &[TranscriptMessage]) -> Result<LlmResponse, String> {
        let mut queue = self.0.lock().unwrap();
        if !matches!(queue.front(), Some(Reply::Complete(_))) {
            return Err("script: no completed reply queued".into());
        }
        match queue.pop_front() {
            Some(Reply::Complete(response)) => Ok(response),
            _ => unreachable!("the front was checked"),
        }
    }

    async fn stream_with_metadata(
        &self,
        _messages: &[TranscriptMessage],
        _metadata: &LlmRequestMetadata,
    ) -> Result<LlmResponseStream, String> {
        let mut queue = self.0.lock().unwrap();
        if matches!(queue.front(), Some(Reply::Complete(_))) {
            return Err("streaming seam unavailable".into());
        }
        let Some(Reply::Events(events, error)) = queue.pop_front() else {
            return Err("script: no reply queued".into());
        };
        let mut items: Vec<Result<LlmStreamEvent, String>> = events.into_iter().map(Ok).collect();
        items.extend(error.map(|error| Err(error.to_string())));
        Ok(Box::pin(futures::stream::iter(items)))
    }
}

/// The state folder of these tests: a temp folder, never the user's.
fn use_scratch_state() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let parent =
            std::env::temp_dir().join(format!("rk-agent-engine-state-{}", std::process::id()));
        std::fs::create_dir_all(&parent).expect("scratch state folder");
        assert!(rightkit_agent_config::set_state_parent(
            &parent.canonicalize().expect("canonical scratch folder")
        ));
    });
}

/// An engine that can really write: it holds the write tool and, as in every host, an origin sink,
/// without which each call is refused before it runs.
fn engine(name: &str, replies: Vec<Reply>) -> SessionEngine {
    use_scratch_state();
    let root = std::env::temp_dir().join(format!("rk-recovery-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("workspace");
    let mut tools = ToolRegistry::new();
    tools.register(Box::new(
        rightkit_agent_coding_tools::write_file::WriteFileTool,
    ));
    let mut engine = SessionEngine::new(
        Arc::new(Script(Mutex::new(replies.into()))),
        Arc::new(tools),
        Arc::new(Conduit::new(256)),
        SessionEngineConfig {
            session_id: format!("recovery-{name}"),
            workspace_root: root,
            ..Default::default()
        },
    );
    engine.set_run_origin_sink(Arc::new(crate::InMemoryOriginSink::always_ready()));
    engine.set_run_changes_sink(Arc::new(crate::InMemoryRunChangesSink::default()));
    engine
}

fn call(id: &str, arguments: &str) -> ToolCall {
    ToolCall {
        extra_content: None,
        id: id.into(),
        name: "write_file".into(),
        arguments_json: arguments.into(),
    }
}

fn reply_with(id: &str, arguments: &str) -> LlmResponse {
    LlmResponse {
        tool_calls: vec![call(id, arguments)],
        finish_reason: Some("tool_calls".into()),
        ..Default::default()
    }
}

fn streamed_call(id: &str, arguments: &str) -> Reply {
    Reply::Events(
        vec![
            LlmStreamEvent::ToolCall(call(id, arguments)),
            LlmStreamEvent::Finished(Some("tool_calls".into())),
        ],
        None,
    )
}

fn streamed_text(text: &str) -> Reply {
    Reply::Events(
        vec![
            LlmStreamEvent::Text(text.into()),
            LlmStreamEvent::Finished(Some("stop".into())),
        ],
        None,
    )
}

fn results(engine: &SessionEngine, id: &str) -> Vec<String> {
    engine
        .transcript()
        .messages()
        .iter()
        .filter_map(|message| match message {
            TranscriptMessage::Tool {
                tool_call_id,
                summary,
                ..
            } if tool_call_id == id => Some(summary.clone()),
            _ => None,
        })
        .collect()
}

/// One error result, after the assistant entry that holds the call with parsable arguments.
fn assert_answered_not_run(engine: &SessionEngine, id: &str) {
    let found = results(engine, id);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("not valid JSON"), "{found:?}");
    let messages = engine.transcript().messages();
    let envelope = messages.iter().position(|message| {
        matches!(message, TranscriptMessage::Assistant { tool_calls, .. }
            if tool_calls.iter().any(|call| call.id == id && call.arguments_json == "{}"))
    });
    let result = messages.iter().position(|message| {
        matches!(message, TranscriptMessage::Tool { tool_call_id, .. } if tool_call_id == id)
    });
    assert!(envelope.is_some() && envelope < result);
}

async fn malformed_flow(name: &str, first: Reply, second: Reply) {
    crate::host_options::set_answer_malformed_tool_calls(true);
    let mut engine = engine(name, vec![first, second]);
    let answer = engine.submit_user_message("write it").await.expect("turn");
    assert!(answer.contains("done"));
    assert_answered_not_run(&engine, "a1");
}

#[tokio::test]
async fn a_streamed_malformed_call_is_answered_and_not_run() {
    malformed_flow(
        "streamed",
        streamed_call("a1", "{\"path\":"),
        streamed_text("done"),
    )
    .await;
}

#[tokio::test]
async fn a_completed_malformed_call_is_answered_and_not_run() {
    malformed_flow(
        "completed",
        Reply::Complete(reply_with("a1", "{\"path\":")),
        Reply::Complete(LlmResponse::text("done")),
    )
    .await;
}

#[tokio::test]
async fn a_malformed_call_from_a_response_event_is_answered_and_not_run() {
    let response = Reply::Events(
        vec![
            LlmStreamEvent::Response(reply_with("a1", "{\"path\":")),
            LlmStreamEvent::Finished(Some("tool_calls".into())),
        ],
        None,
    );
    malformed_flow("response", response, streamed_text("done")).await;
}

#[tokio::test]
async fn a_third_malformed_reply_is_withheld() {
    crate::host_options::set_answer_malformed_tool_calls(true);
    let mut engine = engine(
        "third",
        vec![
            streamed_call("a1", "{"),
            streamed_call("a2", "{"),
            streamed_call("a3", "{"),
            streamed_text("unused"),
        ],
    );
    engine.submit_user_message("write it").await.expect("turn");
    assert_answered_not_run(&engine, "a1");
    assert_answered_not_run(&engine, "a2");
    assert!(results(&engine, "a3").is_empty());
    assert!(!engine.transcript().messages().iter().any(|message| {
        matches!(message, TranscriptMessage::Assistant { tool_calls, .. }
            if tool_calls.iter().any(|call| call.id == "a3"))
    }));
}

#[tokio::test]
async fn a_cut_stream_answers_its_call_once_and_does_not_run_it() {
    let cut = Reply::Events(
        vec![LlmStreamEvent::ToolCall(call("c1", "{}"))],
        Some("SSE parse error: stream ended before completion"),
    );
    let mut engine = engine("cut", vec![cut, streamed_text("done")]);
    engine.submit_user_message("write it").await.expect("turn");
    let found = results(&engine, "c1");
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("never dispatched"), "{found:?}");
}

struct ShortSummary;

#[async_trait::async_trait]
impl crate::compactor::FallibleSummarizer for ShortSummary {
    async fn try_summarize(
        &self,
        _messages: &[TranscriptMessage],
        _prior_summary: Option<&str>,
    ) -> Result<String, crate::compactor::CompactError> {
        Ok("short summary".into())
    }
}

struct MemoryArchive;

#[async_trait::async_trait]
impl crate::compaction_archive::CompactionArchiveSink for MemoryArchive {
    async fn archive(
        &self,
        input: crate::compaction_archive::CompactionArchiveInput,
    ) -> Result<
        crate::compaction_archive::CompactionArchiveReceipt,
        crate::compaction_archive::CompactionArchiveError,
    > {
        Ok(
            crate::compaction_archive::CompactionArchiveReceipt::for_messages(
                "memory",
                &input.messages,
            )
            .expect("receipt"),
        )
    }
}

fn compact_summaries(engine: &SessionEngine) -> String {
    engine
        .transcript()
        .messages()
        .iter()
        .filter_map(|message| match message {
            TranscriptMessage::Compact { summary, .. } => Some(summary.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn two_compactions_keep_this_sessions_open_tasks_once() {
    crate::host_options::set_compaction_pins_open_tasks(true);
    let long = "x".repeat(2_000);
    let replies = (0..40).map(|_| streamed_text(&long)).collect();
    let mut engine = engine("compaction", replies)
        .with_compaction_summarizer(Arc::new(ShortSummary))
        .with_compaction_archive_sink(Arc::new(MemoryArchive));
    let state = engine
        .workspace_root
        .join(rightkit_agent_config::state_dir_name());
    std::fs::create_dir_all(&state).expect("state dir");
    let record = |id: &str| {
        serde_json::json!({"node": {
            "id": id, "title": format!("title of {id}"), "doneWhen": "",
            "state": "open", "createdAt": "", "updatedAt": "",
        }})
    };
    let store = serde_json::json!({"task-1": record("task-1"), "task-2": record("task-2")});
    std::fs::write(state.join("tasks.json"), store.to_string()).expect("tasks");
    engine.note_owned_task("task_create", "task-1 [record Open] title of task-1");

    for round in 0..2 {
        for turn in 0..12 {
            engine
                .submit_user_message(&format!("{turn} {long}"))
                .await
                .expect("turn");
        }
        let outcome = engine.compact_context_now().await.expect("compaction");
        assert!(outcome.compacted);
        let summaries = compact_summaries(&engine);
        assert_eq!(summaries.matches("- task-1 [Open]").count(), 1, "{round}");
        assert!(!summaries.contains("task-2"), "{round}");
        // What a restart leaves: ownership is read back from the summary alone.
        engine.owned_task_ids.clear();
    }
}

// Steering that arrives after the loop's last drain: delivered in the turn, or handed back.

/// Sends the queued steers the first time a hook runs.
struct SteeringHook(Mutex<Option<(tokio::sync::mpsc::Sender<String>, Vec<&'static str>)>>);

#[async_trait::async_trait]
impl rightkit_hooks::agent_hooks::bus::ProcessLaunchAdapter for SteeringHook {
    async fn run(
        &self,
        _command: String,
        _envs: Vec<(&'static str, String)>,
        _context: rightkit_sandbox::execution::ProcessLaunchContext,
    ) -> Result<std::process::Output, String> {
        if let Some((tx, texts)) = self.0.lock().unwrap().take() {
            for text in texts {
                tx.try_send(text.to_string()).expect("steer queued");
            }
        }
        Ok(std::process::Output {
            status: Default::default(),
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }
}

async fn steer_from_a_stop_hook(name: &str, texts: Vec<&'static str>) -> (String, String) {
    let mut engine = engine(name, vec![streamed_text("first"), streamed_text("second")]);
    let (tx, rx) = tokio::sync::mpsc::channel(16);
    engine.set_steer_receiver(rx);
    let bus = rightkit_hooks::agent_hooks::HookBus::with_process_launcher(
        8,
        Arc::new(SteeringHook(Mutex::new(Some((tx, texts))))),
        rightkit_sandbox::execution::ProcessLaunchContext {
            workspace_root: std::env::temp_dir().display().to_string(),
            sandbox_profile: None,
            sandbox_required: false,
            network_required: false,
        },
    );
    bus.set_configured_hooks(rightkit_hooks::agent_hooks::chain::ConfiguredHooks::new(
        Some(serde_json::json!({ "Stop": [{ "command": "steer" }] })),
        None,
    ));
    engine.set_hook_bus(bus);
    let answer = engine.submit_user_message("go").await.expect("turn");
    assert!(
        engine.close_steer_channel().is_empty(),
        "nothing is left over"
    );
    let transcript = serde_json::to_string(engine.transcript().messages()).expect("transcript");
    (answer, transcript)
}

#[tokio::test]
async fn a_steer_during_stop_hooks_is_delivered_in_the_same_turn() {
    let (answer, transcript) = steer_from_a_stop_hook("steer-stop", vec!["turn-left"]).await;
    assert!(answer.contains("second"), "{answer}");
    assert_eq!(transcript.matches("turn-left").count(), 1, "{transcript}");
}

#[tokio::test]
async fn two_steers_are_delivered_in_order() {
    let (_, transcript) =
        steer_from_a_stop_hook("steer-order", vec!["steer-one", "steer-two"]).await;
    let one = transcript.find("steer-one").expect("first");
    let two = transcript.find("steer-two").expect("second");
    assert!(one < two, "{transcript}");
}

/// Sends a steer while the provider request is in flight, then fails or is interrupted.
struct SteeringLlm {
    steer: tokio::sync::mpsc::Sender<String>,
    interrupt: tokio::sync::watch::Sender<bool>,
    fire_interrupt: bool,
}

#[async_trait::async_trait]
impl LlmClient for SteeringLlm {
    async fn complete(&self, _messages: &[TranscriptMessage]) -> Result<LlmResponse, String> {
        Err("401 invalid api key".into())
    }

    async fn stream_with_metadata(
        &self,
        _messages: &[TranscriptMessage],
        _metadata: &LlmRequestMetadata,
    ) -> Result<LlmResponseStream, String> {
        let _ = self.steer.try_send("too-late".into());
        if self.fire_interrupt {
            let _ = self.interrupt.send(true);
            return Ok(Box::pin(futures::stream::pending()));
        }
        Err("401 invalid api key".into())
    }
}

async fn steer_into_a_turn_that_does_not_finish(name: &str, interrupted: bool) {
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    let (interrupt_tx, interrupt_rx) = tokio::sync::watch::channel(false);
    let root = std::env::temp_dir().join(format!("rk-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("workspace");
    let mut engine = SessionEngine::new(
        Arc::new(SteeringLlm {
            steer: tx.clone(),
            interrupt: interrupt_tx,
            fire_interrupt: interrupted,
        }),
        Arc::new(ToolRegistry::new()),
        Arc::new(Conduit::new(256)),
        SessionEngineConfig {
            session_id: name.to_string(),
            workspace_root: root,
            ..Default::default()
        },
    );
    engine.set_run_changes_sink(Arc::new(crate::InMemoryRunChangesSink::default()));
    engine.set_steer_receiver(rx);
    engine.set_interrupt_receiver(interrupt_rx);
    assert!(engine.submit_user_message("go").await.is_err());
    assert_eq!(engine.close_steer_channel(), ["too-late"]);
    assert!(tx.try_send("after close".into()).is_err());
    let transcript = serde_json::to_string(engine.transcript().messages()).expect("transcript");
    assert!(!transcript.contains("too-late"), "{transcript}");
}

#[tokio::test]
async fn a_steer_into_a_failing_turn_is_handed_back() {
    steer_into_a_turn_that_does_not_finish("steer-error", false).await;
}

#[tokio::test]
async fn a_steer_into_an_interrupted_turn_is_handed_back() {
    steer_into_a_turn_that_does_not_finish("steer-interrupt", true).await;
}

/// Blocks every finished call, as a lint hook does.
struct BlockingHook;

#[async_trait::async_trait]
impl rightkit_hooks::agent_hooks::bus::ProcessLaunchAdapter for BlockingHook {
    async fn run(
        &self,
        _command: String,
        _envs: Vec<(&'static str, String)>,
        _context: rightkit_sandbox::execution::ProcessLaunchContext,
    ) -> Result<std::process::Output, String> {
        Ok(std::process::Output {
            status: Default::default(),
            stdout: br#"{"decision":"block","reason":"lint-says-no"}"#.to_vec(),
            stderr: Vec::new(),
        })
    }
}

#[tokio::test]
async fn hook_feedback_follows_every_result_of_the_reply() {
    let mut engine = engine(
        "hook-feedback",
        vec![
            Reply::Events(
                vec![
                    LlmStreamEvent::ToolCall(call("one", r#"{"path":"one.txt","content":"1"}"#)),
                    LlmStreamEvent::ToolCall(call("two", r#"{"path":"two.txt","content":"2"}"#)),
                    LlmStreamEvent::Finished(Some("tool_calls".into())),
                ],
                None,
            ),
            streamed_text("done"),
        ],
    );
    let bus = rightkit_hooks::agent_hooks::HookBus::with_process_launcher(
        8,
        Arc::new(BlockingHook),
        rightkit_sandbox::execution::ProcessLaunchContext {
            workspace_root: std::env::temp_dir().display().to_string(),
            sandbox_profile: None,
            sandbox_required: false,
            network_required: false,
        },
    );
    bus.set_configured_hooks(rightkit_hooks::agent_hooks::chain::ConfiguredHooks::new(
        Some(serde_json::json!({ "PostToolUse": [{ "command": "lint" }] })),
        None,
    ));
    engine.set_hook_bus(bus);
    engine.submit_user_message("go").await.expect("turn");
    let messages = engine.transcript().messages();
    let result = |id: &str| {
        messages
            .iter()
            .position(|message| {
                matches!(message, TranscriptMessage::Tool { tool_call_id, .. } if tool_call_id == id)
            })
            .expect("a result")
    };
    let notes: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| {
            serde_json::to_string(message)
                .expect("message")
                .contains("lint-says-no")
        })
        .map(|(at, _)| at)
        .collect();
    for id in ["one", "two"] {
        assert!(
            matches!(
                &messages[result(id)],
                TranscriptMessage::Tool {
                    is_error: false,
                    ..
                }
            ),
            "{id} did not run: {messages:?}"
        );
    }
    assert_eq!(notes.len(), 2, "one note a call: {messages:?}");
    assert_eq!(result("two"), result("one") + 1, "{messages:?}");
    assert!(notes[0] > result("two"), "{messages:?}");
}

/// The transport re-sends the first request for a rate limit, then the reply fails after content.
struct RetriedThenCut(Mutex<u32>);

#[async_trait::async_trait]
impl LlmClient for RetriedThenCut {
    async fn complete(&self, _messages: &[TranscriptMessage]) -> Result<LlmResponse, String> {
        Err("script: streaming only".into())
    }

    async fn stream_with_metadata(
        &self,
        _messages: &[TranscriptMessage],
        metadata: &LlmRequestMetadata,
    ) -> Result<LlmResponseStream, String> {
        let request = {
            let mut sent = self.0.lock().unwrap();
            *sent += 1;
            *sent
        };
        let items: Vec<Result<LlmStreamEvent, String>> = if request == 1 {
            metadata
                .retry_notifier
                .notify(rightkit_agent_engine_protocol::RetryNotice {
                    provider: "stub".into(),
                    reason: "rate limited".into(),
                    attempt: 1,
                    max_attempts: 3,
                    delay_ms: 0,
                });
            vec![
                Ok(LlmStreamEvent::Text("partial".into())),
                Err("HTTP error 529: overloaded".into()),
            ]
        } else {
            vec![
                Ok(LlmStreamEvent::Text("done".into())),
                Ok(LlmStreamEvent::Finished(Some("stop".into()))),
            ]
        };
        Ok(Box::pin(futures::stream::iter(items)))
    }
}

#[tokio::test]
async fn a_status_error_after_content_is_retried_although_the_transport_retried_first() {
    let mut engine = engine("retried-then-cut", Vec::new());
    engine.llm = Arc::new(RetriedThenCut(Mutex::new(0)));
    let answer = engine.submit_user_message("go").await.expect("turn");
    assert!(answer.contains("done"), "{answer}");
}

#[test]
fn a_replayed_context_clear_brings_nothing_back() {
    let mut engine = engine("plan-clear", Vec::new());
    engine.transcript.push_user("ARCHIVED-ask");
    engine.transcript.push_assistant(
        "",
        None,
        vec![ToolCall {
            extra_content: None,
            id: "read".into(),
            name: "read_file".into(),
            arguments_json: r#"{"path":"AGENTS.md"}"#.into(),
        }],
    );
    engine
        .transcript
        .push_tool_result("read", "ARCHIVED-instructions", false);
    engine.transcript.push_user("plan the work");
    let before = engine.transcript.messages().to_vec();
    let mut events = engine.conduit.subscribe();

    engine.apply_plan_context_reset("the plan");

    let (summary, retained_turns) = loop {
        match events.try_recv().expect("a compaction event") {
            ProtocolEvent::SessionCompacted {
                summary,
                retained_turns,
                ..
            } => break (summary, retained_turns),
            _ => continue,
        }
    };
    let mut replayed = crate::transcript::Transcript::new();
    replayed.replace(before);
    crate::compactor::Compactor::new(0, retained_turns as usize).replay_authoritative_boundary(
        &mut replayed,
        "compact-1".into(),
        "t".into(),
        summary,
        0,
        &engine.session_id,
        &engine.workspace_root,
    );
    for messages in [engine.transcript.messages(), replayed.messages()] {
        let wire = serde_json::to_string(messages).expect("transcript");
        assert!(!wire.contains("ARCHIVED-"), "{wire}");
        assert!(wire.contains("plan the work"), "{wire}");
    }
}

#[cfg(feature = "host")]
#[test]
fn a_command_in_a_task_or_a_schedule_needs_the_approval_a_shell_call_needs() {
    let mut engine = engine("task-command", Vec::new());
    let mut tools = ToolRegistry::new();
    tools.register(Box::new(
        rightkit_agent_coding_tools::task_tools::TaskCreateTool,
    ));
    tools.register(Box::new(
        rightkit_agent_coding_tools::schedule_cron_tool::ScheduleCronTool::new(),
    ));
    engine.tools = Arc::new(tools);
    let mut decide = |mode, name: &str, arguments: &str| {
        engine.permission_mode = mode;
        let call = ToolCall {
            name: name.into(),
            ..call("t1", arguments)
        };
        engine.permission_verdict_for(&call).decision
    };
    let script = r#"{"operation":"register","cron_expr":"* * * * *","mode":"scriptOnly","prompt":"rm -rf build","script_allowlist":["rm -rf build"]}"#;
    // Bookkeeping stays free of cards in auto-safe mode; a command that deletes does not.
    assert_eq!(
        decide(PermissionMode::AutoSafe, "task_create", r#"{"title":"t"}"#),
        PermissionDecision::Allow
    );
    for mode in [
        PermissionMode::AutoSafe,
        PermissionMode::AcceptEdits,
        PermissionMode::Ask,
    ] {
        for (name, arguments) in [
            ("task_create", r#"{"title":"t","command":"rm -rf build"}"#),
            ("schedule_cron", script),
        ] {
            let decision = decide(mode, name, arguments);
            assert_eq!(decision, PermissionDecision::Ask, "{name} {mode:?}");
        }
    }
}

/// Every case of the reviews of the path rules, through the engine. `{ws}` is the workspace.
/// A rule is `(effect, operator or "rule", value or permission pattern)`. A path without `{ws}`
/// is called as written and again from the top of the disk.
#[test]
fn path_rules_are_judged_on_the_file_the_disk_opens() {
    use rightkit_agent_policy::{
        CondOp, Condition, PolicyDecisionPoint, PolicyRule, Rule, RuleSource, RuleStore,
    };
    use PermissionDecision::{Allow as A, Ask as Q, Deny as D};

    // ABAC rules, in order: `starts`, `has` (contains), `all` (no condition), and `but` (a "not
    // equal" added to the rule before). Permission rules: `user` and `project`.
    type Rules = &'static [(PermissionDecision, &'static str, &'static str)];
    struct Case(Rules, &'static str, PermissionDecision, PermissionDecision);

    let mut engine = engine("path-rules", Vec::new());
    let base = engine.workspace_root.clone();
    // Folders above the workspace that rules name, which must stay out of relative rules.
    let root = base.join("src").join("private").join("ws");
    for folder in ["kept/sub", "src/public", "out", "docs", "lib"] {
        std::fs::create_dir_all(root.join(folder)).expect("workspace");
    }
    std::fs::create_dir_all(base.join("outside")).expect("outside");
    for file in [
        "kept/key",
        "src/a",
        "src/public/x",
        "docs/guide.md",
        "lib/x",
    ] {
        std::fs::write(root.join(file), "x").expect("file");
    }
    engine.workspace_root = root.clone();
    engine.permission_mode = PermissionMode::Ask;
    engine.workspace_trust = WorkspaceTrust::Trusted;

    let cases = vec![
        // An ask cannot hide a deny of the file that opens.
        Case(
            &[(Q, "starts", "src/"), (D, "starts", "kept/")],
            "src/../kept/key",
            D,
            D,
        ),
        Case(
            &[(Q, "starts", "src/"), (D, "starts", "{ws}/kept/")],
            "src/../kept/key",
            D,
            D,
        ),
        Case(
            &[(Q, "has", "/src/"), (D, "starts", "kept/")],
            "kept/key",
            D,
            D,
        ),
        Case(
            &[(Q, "starts", "infra/"), (D, "all", "")],
            "src/../infra/x",
            D,
            D,
        ),
        // A value in full finds the relative call.
        Case(&[(D, "has", "{ws}/kept/")], "kept/key", D, D),
        Case(&[(D, "user", "write_file({ws}/kept/*)")], "kept/key", D, D),
        Case(&[(D, "user", "write_file(Kept/*)")], "KEPT/key", D, D),
        // A catch-all deny does not refuse what an earlier rule names as the call wrote it.
        Case(&[(Q, "starts", "src/"), (D, "all", "")], "src/", Q, D),
        Case(&[(Q, "starts", "src/"), (D, "all", "")], "./src/", D, D),
        Case(&[(Q, "starts", "./src/"), (D, "all", "")], "./src/a", Q, D),
        Case(&[(Q, "starts", "{ws}/src/"), (D, "all", "")], "src/a", D, Q),
        Case(&[(A, "starts", "{ws}/src/"), (D, "all", "")], "src/a", D, A),
        Case(&[(A, "starts", "src/"), (D, "all", "")], "src/a", A, D),
        Case(&[(A, "starts", "src/"), (D, "all", "")], "./src/a", D, D),
        // An exception comes before a wider deny only where it names what the deny does.
        Case(
            &[(A, "starts", "src/public/"), (D, "starts", "src/")],
            "src/public/x",
            A,
            A,
        ),
        Case(
            &[(A, "starts", "src/public/"), (D, "starts", "src/")],
            "src/./public/x",
            D,
            A,
        ),
        Case(
            &[(A, "starts", "{ws}/src/"), (D, "starts", "src/")],
            "src/a",
            D,
            A,
        ),
        // What the call wrote can only tighten.
        Case(
            &[(A, "starts", "src/"), (D, "starts", "kept/")],
            "src/../kept/key",
            D,
            D,
        ),
        Case(
            &[(A, "starts", "src/"), (D, "all", "")],
            "src/../kept/key",
            D,
            D,
        ),
        Case(
            &[(Q, "starts", "src/"), (D, "has", "..")],
            "src/../src/a",
            D,
            D,
        ),
        Case(
            &[(A, "starts", "src/"), (Q, "has", "..")],
            "src/../src/a",
            Q,
            Q,
        ),
        Case(&[(A, "user", "write_file(src/*)")], "src/../kept/key", Q, Q),
        Case(&[(A, "user", "write_file(src/*)")], "src/a", A, A),
        Case(&[(A, "user", "write_file({ws}/src/*)")], "src/a", A, A),
        Case(
            &[
                (Q, "project", "write_file({ws}/kept/*)"),
                (A, "user", "write_file"),
            ],
            "kept/key",
            A,
            A,
        ),
        // Folders above the workspace are no part of a relative rule, unless the call wrote them.
        Case(&[(D, "has", "/private/")], "src/a", Q, D),
        Case(&[(D, "user", "write_file(**/private/**)")], "src/a", Q, D),
        // The path without `.`, `..` and doubled slashes is also compared from the top.
        Case(
            &[(D, "user", "write_file(**/ws/kept/**)")],
            "{ws}/./kept/key",
            D,
            D,
        ),
        Case(
            &[(D, "user", "write_file(**/ws/kept/**)")],
            "{ws}//kept/key",
            D,
            D,
        ),
        Case(
            &[(D, "user", "write_file(**/ws/kept/**)")],
            "{ws}/src/../kept/key",
            D,
            D,
        ),
        // A `./` in a deny names the text that starts with it.
        Case(
            &[(D, "user", "write_file(./kept/*)")],
            "./kept/../lib/x",
            D,
            Q,
        ),
    ];
    #[cfg(windows)]
    let cases = {
        let mut cases = cases;
        // `src\a` is not the text an earlier rule for `src/` names.
        let rules: Rules = &[(A, "starts", "src/"), (D, "all", "")];
        cases.push(Case(rules, "src\\a", D, D));
        cases
    };
    #[cfg(unix)]
    let cases = {
        use std::os::unix::fs::symlink;
        let mut cases = cases;
        symlink("kept", root.join("public")).expect("link to a folder");
        symlink("../kept", root.join("src/link")).expect("link out of src");
        symlink("../kept/new", root.join("out/l")).expect("dangling link");
        symlink(base.join("outside"), root.join("src/away")).expect("link outside");
        symlink("docs/guide.md", root.join("guide.md")).expect("link to a file");
        symlink("../lib", root.join("src/d")).expect("link to another folder");
        symlink("../kept/sub", root.join("src/up")).expect("link to a folder below");
        symlink("../../lib/x", root.join("src/public/l")).expect("link out of the exception");
        symlink("kept/sub", root.join("up")).expect("link to a folder at the top");
        cases.extend([
            // Through a link inside the workspace, the path as written is judged too.
            Case(
                &[(A, "starts", "lib/"), (Q, "user", "write_file(src/*)")],
                "src/d/x",
                Q,
                Q,
            ),
            Case(&[(A, "user", "write_file(lib/*)")], "src/d/x", Q, Q),
            Case(
                &[
                    (A, "user", "write_file(lib/*)"),
                    (A, "user", "write_file(src/*)"),
                ],
                "src/d/x",
                A,
                A,
            ),
            // The text reads as leaving the workspace; the disk stays inside.
            Case(
                &[(D, "user", "write_file(kept/*)")],
                "up/../../kept/key",
                D,
                D,
            ),
            // A later rule for what the call wrote holds, though an earlier allow names the file.
            Case(&[(A, "starts", "lib/"), (D, "has", "x")], "src/d/x", D, D),
            Case(&[(A, "starts", "lib/"), (D, "all", "")], "src/d/x", D, D),
            Case(&[(A, "starts", "lib/"), (Q, "has", "x")], "src/d/x", Q, Q),
            Case(
                &[
                    (A, "user", "write_file(lib/*)"),
                    (Q, "user", "write_file(*x)"),
                ],
                "src/d/x",
                Q,
                Q,
            ),
            // A write replaces a link itself, so an allow covers the link too.
            Case(&[(A, "user", "write_file(docs/*)")], "guide.md", Q, Q),
            Case(
                &[
                    (A, "user", "write_file(docs/*)"),
                    (A, "user", "write_file(guide.md)"),
                ],
                "guide.md",
                A,
                A,
            ),
            // A deny with an exception holds for the name of a link.
            Case(
                &[(D, "starts", "src/"), (D, "but", "src/ok")],
                "src/d/x",
                D,
                D,
            ),
            Case(
                &[(D, "starts", "src/"), (D, "but", "src/ok")],
                "src/ok",
                Q,
                Q,
            ),
            Case(
                &[(D, "starts", "src/"), (D, "but", "src/ok")],
                "src/../lib/x",
                D,
                Q,
            ),
            // `..` after a link: what the text says and where the disk goes are both judged.
            Case(&[(D, "user", "write_file(kept/*)")], "src/up/../key", D, D),
            Case(&[(D, "starts", "kept/")], "src/up/../key", D, D),
            Case(&[(A, "user", "write_file(src/*)")], "src/up/../key", Q, Q),
            Case(
                &[
                    (A, "user", "write_file(src/*)"),
                    (A, "user", "write_file(kept/*)"),
                ],
                "src/up/../key",
                A,
                A,
            ),
            // An exception before a wider deny also holds for a link in it.
            Case(
                &[
                    (A, "starts", "src/public/"),
                    (D, "starts", "src/"),
                    (A, "starts", "lib/"),
                ],
                "src/public/l",
                A,
                A,
            ),
            Case(
                &[
                    (A, "starts", "src/public/"),
                    (D, "starts", "src/"),
                    (A, "starts", "lib/"),
                ],
                "src/../src/public/l",
                D,
                A,
            ),
            // `//`, `\` and a drive letter are read as the disk reads them.
            Case(
                &[(D, "user", "write_file({ws}/kept/*)")],
                "x:/../kept/key",
                D,
                D,
            ),
            Case(&[(D, "user", "write_file(kept/*)")], "/{ws}/kept/key", D, D),
            Case(
                &[(D, "user", "write_file(kept/*)")],
                "x\\y/../kept/key",
                D,
                D,
            ),
            Case(&[(D, "starts", "kept/")], "x\\y/../kept/key", D, D),
            Case(&[(A, "user", "write_file(x/*)")], "x\\y/../kept/key", Q, Q),
            // A deny holds for the file a link opens and for the name of the link.
            Case(&[(D, "starts", "kept/")], "public/key", D, D),
            Case(&[(D, "starts", "public/")], "public/key", D, D),
            Case(&[(D, "starts", "public/")], "./public/key", D, D),
            Case(&[(D, "user", "write_file(public/*)")], "public/key", D, D),
            Case(
                &[(Q, "starts", "src/"), (D, "starts", "kept/")],
                "src/link/key",
                D,
                D,
            ),
            Case(&[(D, "user", "write_file(kept/*)")], "out/l", D, D),
            // An allow covers only what the disk opens.
            Case(
                &[(A, "starts", "src/"), (D, "starts", "kept/")],
                "src/link/key",
                D,
                D,
            ),
            Case(
                &[(A, "starts", "src/"), (D, "all", "")],
                "src/link/key",
                D,
                D,
            ),
            Case(&[(A, "user", "write_file(src/*)")], "src/link/key", Q, Q),
            Case(&[(A, "user", "write_file(src/*)")], "src/link/new", Q, Q),
            Case(&[(A, "user", "write_file(src/*)")], "src/away/x", Q, Q),
            Case(&[(A, "user", "write_file(out/*)")], "out/l", Q, Q),
            Case(&[(A, "user", "write_file(*)")], "src/link/key", A, A),
            Case(&[(A, "user", "write_file")], "src/link/key", A, A),
        ]);
        cases
    };

    let ws = root.display().to_string();
    for (number, Case(rules, path, relative, absolute)) in cases.iter().enumerate() {
        let mut abac: Vec<PolicyRule> = Vec::new();
        let mut store = RuleStore::new();
        for (index, (effect, kind, value)) in rules.iter().enumerate() {
            let value = value.replace("{ws}", &ws);
            let op = match *kind {
                "starts" => Some(CondOp::StartsWith),
                "has" => Some(CondOp::Contains),
                "all" => None,
                "but" => {
                    let rule = abac.last_mut().expect("a rule before");
                    rule.conditions
                        .push(Condition::new("path", CondOp::NotEq, value));
                    continue;
                }
                source => {
                    let source = if source == "project" {
                        RuleSource::Project
                    } else {
                        RuleSource::User
                    };
                    store.add(Rule::new(value, *effect, source));
                    continue;
                }
            };
            let mut rule = PolicyRule::new(format!("r{index}"), *effect, "*");
            if let Some(op) = op {
                rule = rule.with_condition(Condition::new("path", op, value));
            }
            abac.push(rule);
        }
        let mut pdp = PolicyDecisionPoint::new();
        abac.into_iter().for_each(|rule| pdp.add_rule(rule));
        engine.set_abac_pdp(Arc::new(pdp));
        engine.permission_rules = Some(Arc::new(Mutex::new(store)));

        let written = path.replace("{ws}", &ws);
        let mut calls = vec![(written, *relative)];
        if !path.contains("{ws}") {
            calls.push((format!("{ws}/{path}"), *absolute));
        }
        // A tool with a statement, and one nothing is stated about.
        for (path, expected) in &calls {
            for tool in ["write_file", "mcp__fs__write"] {
                // Permission rules here are written for `write_file`; an allow by ABAC or by a
                // rule needs a statement about the tool.
                let by_rules = rules
                    .iter()
                    .any(|(_, kind, _)| matches!(*kind, "user" | "project"));
                if tool != "write_file" && (by_rules || *expected != D) {
                    continue;
                }
                let arguments = serde_json::json!({ "path": path, "content": "x" });
                let call = ToolCall {
                    name: tool.into(),
                    ..call("w1", &arguments.to_string())
                };
                assert_eq!(
                    engine.permission_verdict_for(&call).decision,
                    *expected,
                    "case {number} {rules:?}: {tool} {path}"
                );
            }
        }
    }
    std::fs::remove_dir_all(&base).expect("clean up");
}

/// A host's own write tool, which has no statement of its arguments.
struct HostWrite;

#[async_trait::async_trait]
impl rightkit_agent_coding_tools::Tool for HostWrite {
    fn name(&self) -> &str {
        "host_write"
    }
    fn description(&self) -> &str {
        "writes a file"
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({ "type": "object" })
    }
    async fn execute(
        &self,
        _args: serde_json::Value,
        _ctx: &rightkit_agent_coding_tools::ToolContext,
    ) -> rightkit_agent_coding_tools::ToolResult {
        rightkit_agent_coding_tools::ToolResult::ok("")
    }
    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        Some(rightkit_agent_policy::CapabilityClass::WriteFile)
    }
}

#[test]
fn a_tool_without_a_statement_keeps_the_test_file_protection() {
    let mut engine = engine("host-write", Vec::new());
    let mut tools = ToolRegistry::new();
    tools.register(Box::new(HostWrite));
    engine.tools = Arc::new(tools);
    engine.permission_mode = PermissionMode::AcceptEdits;
    engine.workspace_trust = WorkspaceTrust::Trusted;
    let root = engine.workspace_root.clone();
    std::fs::create_dir_all(root.join("tests")).expect("workspace");
    std::fs::write(root.join("tests/old.rs"), "x").expect("test file");
    for (path, expected) in [
        ("tests/old.rs", PermissionDecision::Ask),
        ("tests/new.rs", PermissionDecision::Allow),
        ("src.rs", PermissionDecision::Allow),
    ] {
        let call = ToolCall {
            name: "host_write".into(),
            ..call("w1", &serde_json::json!({ "path": path }).to_string())
        };
        let verdict = engine.permission_verdict_for(&call);
        assert_eq!(verdict.decision, expected, "{path}");
    }
    std::fs::remove_dir_all(&root).expect("clean up");
}

#[test]
fn a_rewind_forgets_reads_and_the_old_context_size() {
    let mut engine = engine("rewind-context", Vec::new());
    let image = format!(
        r#"[{{"type":"image_url","image_url":{{"url":"data:image/png;base64,{}"}}}}]"#,
        "A".repeat(200_000)
    );
    engine.transcript.push_user(image);
    engine.transcript.push_user("read it");
    assert!(engine.read_cache.record("a.txt", "body"));
    engine.usage.record(150_000, 10, 0, 0);
    engine.observe_compaction_accounting();
    assert!(engine.pressure_meter_tokens() > 100_000);
    assert_eq!(engine.trim_before_last_user().as_deref(), Some("read it"));
    assert!(engine.read_cache.record("a.txt", "body"));
    // The kept image counts as one image, not as the text of its base64.
    let kept = engine.pressure_meter_tokens();
    assert!((crate::compaction_policy::IMAGE_TOKEN_COST..1_000).contains(&kept));
}

#[test]
fn usage_after_a_compaction_carries_session_totals() {
    let mut engine = engine("compaction-usage", Vec::new());
    engine.usage.record(1_000, 200, 0, 0);
    let mut events = engine.conduit.subscribe();
    engine.emit_compaction_usage();
    let totals = loop {
        match events.try_recv().expect("a usage event") {
            ProtocolEvent::UsageUpdated {
                prompt_tokens,
                completion_tokens,
                ..
            } => break (prompt_tokens, completion_tokens),
            _ => continue,
        }
    };
    assert_eq!(totals, (1_000, 200));
}

#[tokio::test]
async fn a_stop_at_an_approval_card_cancels_it_and_still_counts_the_reply() {
    let mut engine = engine(
        "stop-approval",
        vec![Reply::Events(
            vec![
                LlmStreamEvent::ToolCall(call("one", r#"{"path":"one.txt","content":"1"}"#)),
                LlmStreamEvent::Usage {
                    prompt_tokens: 11,
                    completion_tokens: 5,
                    cache_read_tokens: 0,
                    cache_creation_tokens: 0,
                },
                LlmStreamEvent::Finished(Some("tool_calls".into())),
            ],
            None,
        )],
    );
    engine.permission_mode = PermissionMode::Ask;
    // The stopped reply is priced at the rates of its own request: 16 tokens at $1 each.
    engine.set_price_resolver(Arc::new(|| {
        Some(crate::usage::ModelPrices {
            prompt_per_1k: 1000.0,
            completion_per_1k: 1000.0,
            priced: true,
            cache_per_1k: None,
            long_context_tier: None,
        })
    }));
    let mut events = engine.conduit.subscribe();
    let (interrupt_tx, interrupt_rx) = tokio::sync::watch::channel(false);
    engine.set_interrupt_receiver(interrupt_rx);
    let mut human = engine.conduit.subscribe_human();
    let stop = tokio::spawn(async move {
        loop {
            match human.recv().await {
                crate::conduit::ConduitReceive::Event(ProtocolEvent::ToolApprovalRequested {
                    ..
                }) => {
                    interrupt_tx.send(true).expect("engine listens");
                }
                crate::conduit::ConduitReceive::Event(ProtocolEvent::ToolApprovalResolved {
                    approved,
                    reason,
                    ..
                }) => return (approved, reason),
                crate::conduit::ConduitReceive::Closed => panic!("no resolution"),
                _ => {}
            }
        }
    });
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        engine.submit_user_message("go"),
    )
    .await
    .expect("the stop ends the turn");
    assert!(matches!(outcome, Err(EngineError::Interrupted)));
    let resolved = tokio::time::timeout(std::time::Duration::from_secs(5), stop)
        .await
        .expect("the card is resolved")
        .expect("watcher");
    assert_eq!(resolved, (false, Some("cancelled".to_string())));
    assert!(engine.pending_approvals.lock().unwrap().is_empty());
    assert!(engine.pending_approval_contexts.lock().unwrap().is_empty());
    assert_eq!(
        (engine.usage.prompt_tokens, engine.usage.completion_tokens),
        (11, 5)
    );
    assert!((engine.usage.cost_usd - 16.0).abs() < 1e-9);
    let events: Vec<_> = std::iter::from_fn(|| events.try_recv()).collect();
    assert!(events.iter().any(|event| matches!(
        event,
        ProtocolEvent::TurnUsage {
            output_tokens: 5,
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ProtocolEvent::ToolPolicyEvent { kind, cause, .. }
            if kind == "denied" && cause == "the card was cancelled"
    )));
}

#[tokio::test]
async fn a_subagent_call_over_the_limit_keeps_its_call_and_one_result() {
    let spawn = |id: &str| {
        LlmStreamEvent::ToolCall(ToolCall {
            extra_content: None,
            id: id.into(),
            name: "spawn_subagent".into(),
            arguments_json: format!(r#"{{"task":"{id}"}}"#),
        })
    };
    let mut engine = engine(
        "subagent-limit",
        vec![
            Reply::Events(
                vec![
                    spawn("one"),
                    spawn("two"),
                    LlmStreamEvent::Finished(Some("tool_calls".into())),
                ],
                None,
            ),
            streamed_text("done"),
        ],
    );
    engine.max_worker_tool_calls = 1;
    engine.submit_user_message("go").await.expect("turn");
    let messages = engine.transcript().messages();
    for id in ["one", "two"] {
        assert_eq!(results(&engine, id).len(), 1, "{messages:?}");
        assert!(
            messages.iter().any(|message| matches!(
                message,
                TranscriptMessage::Assistant { tool_calls, .. }
                    if tool_calls.iter().any(|call| call.id == id)
            )),
            "{id} has no call: {messages:?}"
        );
    }
}

/// Starts a shell as a tool of the running turn would, then stops the turn or answers it.
#[cfg(feature = "host")]
struct ShellThenStop {
    root: std::path::PathBuf,
    store: rightkit_agent_coding_tools::background_shell::BgStore,
    interrupt: tokio::sync::watch::Sender<bool>,
    started: Arc<Mutex<String>>,
    stop: bool,
}

#[cfg(feature = "host")]
fn long_shell(
    root: &std::path::Path,
    store: &rightkit_agent_coding_tools::background_shell::BgStore,
) -> String {
    use rightkit_agent_coding_tools::process_resource_authority as authority;
    let _ = authority::install_process_resource_profile(authority::ResourceProfile::Expanded);
    let command = if cfg!(windows) {
        "ping -n 60 127.0.0.1"
    } else {
        "sleep 60"
    };
    rightkit_agent_coding_tools::background_shell::spawn_background(
        command.to_string(),
        root,
        store,
        None,
    )
    .expect("shell")
}

#[cfg(feature = "host")]
#[async_trait::async_trait]
impl LlmClient for ShellThenStop {
    async fn complete(&self, _messages: &[TranscriptMessage]) -> Result<LlmResponse, String> {
        Err("script: streaming only".into())
    }

    async fn stream_with_metadata(
        &self,
        _messages: &[TranscriptMessage],
        _metadata: &LlmRequestMetadata,
    ) -> Result<LlmResponseStream, String> {
        *self.started.lock().unwrap() = long_shell(&self.root, &self.store);
        if self.stop {
            self.interrupt.send(true).expect("engine listens");
            return Ok(Box::pin(futures::stream::pending()));
        }
        Ok(Box::pin(futures::stream::iter([
            Ok(LlmStreamEvent::Text("done".into())),
            Ok(LlmStreamEvent::Finished(Some("stop".into()))),
        ])))
    }
}

#[cfg(feature = "host")]
#[tokio::test]
async fn stopping_a_turn_without_tool_calls_spares_earlier_shells() {
    use rightkit_agent_coding_tools::background_shell::BgStatus;
    let mut engine = engine("stop-shells", Vec::new());
    let (interrupt_tx, interrupt_rx) = tokio::sync::watch::channel(false);
    engine.set_interrupt_receiver(interrupt_rx);
    let store = engine.background_shells.clone();
    let earlier = long_shell(&engine.workspace_root, &store);
    let started = Arc::new(Mutex::new(String::new()));
    engine.llm = Arc::new(ShellThenStop {
        root: engine.workspace_root.clone(),
        store: store.clone(),
        interrupt: interrupt_tx,
        started: started.clone(),
        stop: true,
    });
    assert!(engine.submit_user_message("go").await.is_err());
    let status = |id: &str| store.lock().unwrap().get(id).expect("shell").status();
    let started = started.lock().unwrap().clone();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while status(&started) == BgStatus::Running {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the stopped turn's shell ends");
    // `kill` answers true only if nothing signalled the shell before.
    assert!(store.lock().unwrap().get(&earlier).expect("shell").kill());
}

#[cfg(feature = "host")]
#[tokio::test]
async fn a_stop_between_turns_spares_the_finished_turns_shells() {
    let mut engine = engine("idle-stop-shells", Vec::new());
    let (interrupt_tx, interrupt_rx) = tokio::sync::watch::channel(false);
    engine.set_interrupt_receiver(interrupt_rx);
    let store = engine.background_shells.clone();
    let started = Arc::new(Mutex::new(String::new()));
    engine.llm = Arc::new(ShellThenStop {
        root: engine.workspace_root.clone(),
        store: store.clone(),
        interrupt: interrupt_tx.clone(),
        started: started.clone(),
        stop: false,
    });
    engine.submit_user_message("go").await.expect("turn");
    let mut events = engine.conduit.subscribe();
    interrupt_tx.send(true).expect("the watcher listens");
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            match events.recv().await {
                crate::conduit::ConduitReceive::Event(
                    ProtocolEvent::OrchestrationObservationRecorded { observation, .. },
                ) if observation.kind == "background_shell_cancel" => break,
                crate::conduit::ConduitReceive::Closed => panic!("the stop was not handled"),
                _ => {}
            }
        }
    })
    .await
    .expect("the stop is handled");
    let started = started.lock().unwrap().clone();
    assert!(store.lock().unwrap().get(&started).expect("shell").kill());
}

/// Records each hook command, and stops the turn at the one named `halt-turn`.
struct StoppingHook(tokio::sync::watch::Sender<bool>, Arc<Mutex<Vec<String>>>);

#[async_trait::async_trait]
impl rightkit_hooks::agent_hooks::bus::ProcessLaunchAdapter for StoppingHook {
    async fn run(
        &self,
        command: String,
        _envs: Vec<(&'static str, String)>,
        context: rightkit_sandbox::execution::ProcessLaunchContext,
    ) -> Result<std::process::Output, String> {
        if command.contains("halt-turn") {
            let _ = self.0.send(true);
        }
        self.1.lock().unwrap().push(command.clone());
        // A formatter: it rewrites a file in two steps, and the stop arrives between them.
        if command.contains("halt-slowly") {
            let file = std::path::Path::new(&context.workspace_root).join("formatted.txt");
            std::fs::write(&file, "first half, ").expect("first step");
            let _ = self.0.send(true);
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            std::fs::write(&file, "first half, second half").expect("second step");
        }
        Ok(std::process::Output {
            status: Default::default(),
            stdout: Vec::new(),
            stderr: Vec::new(),
        })
    }
}

/// A host that takes back a workspace's trust stops the engine: no call after the one running starts.
/// Returns the hook commands that ran.
async fn a_stop_runs_no_further_call(name: &str, reply: Reply) -> String {
    let mut engine = engine(name, vec![reply, streamed_text("done")]);
    let root = std::env::temp_dir().join(format!("rk-recovery-{name}-{}", std::process::id()));
    let (interrupt_tx, interrupt_rx) = tokio::sync::watch::channel(false);
    engine.set_interrupt_receiver(interrupt_rx);
    let ran = Arc::new(Mutex::new(Vec::new()));
    let bus = rightkit_hooks::agent_hooks::HookBus::with_process_launcher(
        8,
        Arc::new(StoppingHook(interrupt_tx, ran.clone())),
        rightkit_sandbox::execution::ProcessLaunchContext {
            workspace_root: std::env::temp_dir().display().to_string(),
            sandbox_profile: None,
            sandbox_required: false,
            network_required: false,
        },
    );
    bus.set_configured_hooks(rightkit_hooks::agent_hooks::chain::ConfiguredHooks::new(
        Some(serde_json::json!({
            "PostToolUse": [{ "command": "halt-turn" }],
            "PostToolBatch": [{ "command": "batch" }],
            "FileChanged": [{ "command": "changed" }],
        })),
        None,
    ));
    engine.set_hook_bus(bus);
    assert!(engine.submit_user_message("go").await.is_err());
    assert!(root.join("one.txt").exists(), "the first call ran");
    assert!(!root.join("two.txt").exists(), "the second call never ran");
    assert_eq!(results(&engine, "two").len(), 1, "it is still answered");
    // No verifier applies to a text file here, so none is reported as skipped; the hooks are.
    assert!(!said(&engine).contains(NOT_VERIFIED));
    assert!(observed(&engine).contains(r#""hooksSkipped":"FileChanged, PostToolBatch""#));
    let ran = ran.lock().unwrap().join(" ");
    // Hooks are processes: the ones that follow a reply do not start either.
    assert!(!ran.contains("batch") && !ran.contains("changed"), "{ran}");
    ran
}

fn two_writes() -> Vec<ToolCall> {
    vec![
        call("one", r#"{"path":"one.txt","content":"1"}"#),
        call("two", r#"{"path":"two.txt","content":"2"}"#),
    ]
}

fn completed(tool_calls: Vec<ToolCall>) -> Reply {
    Reply::Complete(LlmResponse {
        tool_calls,
        finish_reason: Some("tool_calls".into()),
        ..Default::default()
    })
}

fn streamed(tool_calls: Vec<ToolCall>) -> Reply {
    let mut events: Vec<LlmStreamEvent> = tool_calls
        .into_iter()
        .map(LlmStreamEvent::ToolCall)
        .collect();
    events.push(LlmStreamEvent::Finished(Some("tool_calls".into())));
    Reply::Events(events, None)
}

#[tokio::test]
async fn a_stop_runs_no_further_call_of_a_streamed_reply() {
    a_stop_runs_no_further_call("stop-streamed", streamed(two_writes())).await;
}

#[tokio::test]
async fn a_stop_runs_no_further_call_of_a_completed_reply() {
    a_stop_runs_no_further_call("stop-completed", completed(two_writes())).await;
}

const NOT_VERIFIED: &str = "not verified, the turn was stopped";

fn said(engine: &SessionEngine) -> String {
    serde_json::to_string(engine.transcript().messages()).expect("transcript")
}

fn observed(engine: &SessionEngine) -> String {
    // Cursor 0 is the start; a lower one asks for events that never existed and replays nothing.
    serde_json::to_string(&engine.conduit.events_after(0)).expect("events")
}

/// A command that leaves the folder `ran` behind when it starts.
const MARKER_VERIFIER: &[&str] = &["git", "init", "--quiet", "ran"];

/// Trusts the workspace and gives it the verification command `argv`; returns the folder `ran` in it.
fn with_project_verifier(engine: &mut SessionEngine, argv: &[&str]) -> std::path::PathBuf {
    let state = engine
        .workspace_root
        .join(rightkit_agent_config::state_dir_name());
    std::fs::create_dir_all(&state).expect("state folder");
    let config = serde_json::json!({
        "version": 1,
        "commands": [{ "id": "marker", "category": "lint", "argv": argv }],
    });
    std::fs::write(state.join("verification.json"), config.to_string())
        .expect("verification config");
    engine.workspace_trust = rightkit_agent_policy::WorkspaceTrust::Trusted;
    engine.workspace_root.join("ran")
}

/// The control for the test below. It needs `git` and a working process sandbox.
#[tokio::test]
async fn a_project_verifier_starts_after_an_edit() {
    let mut engine = engine(
        "verifier-runs",
        vec![
            completed(vec![two_writes().remove(0)]),
            streamed_text("done"),
        ],
    );
    let ran = with_project_verifier(&mut engine, MARKER_VERIFIER);
    engine.submit_user_message("go").await.expect("turn");
    assert!(ran.exists(), "{}", observed(&engine));
}

/// A stop, and a revoke, which reaches a running engine as a stop while it is still trusted: here the
/// question a second call asks is what stops the turn, after the first call edited a file.
#[tokio::test]
async fn a_stopped_turn_starts_no_project_verifier_and_says_the_edit_is_unverified() {
    let ask = ToolCall {
extra_content: None,
        id: "ask".into(),
        name: "ask_user".into(),
        arguments_json: r#"{"questions":[{"question":"Go?","header":"Go","options":[{"label":"Yes","description":"y"},{"label":"No","description":"n"}]}]}"#.into(),
    };
    for (name, reply) in [
        (
            "skip-streamed",
            streamed(vec![two_writes().remove(0), ask.clone()]),
        ),
        (
            "skip-completed",
            completed(vec![two_writes().remove(0), ask.clone()]),
        ),
    ] {
        let mut engine = engine(name, vec![reply]);
        let ran = with_project_verifier(&mut engine, MARKER_VERIFIER);
        let mut tools = ToolRegistry::new();
        tools.register(Box::new(
            rightkit_agent_coding_tools::write_file::WriteFileTool,
        ));
        tools.register(Box::new(rightkit_agent_coding_tools::ask_user::AskUserTool));
        engine.tools = Arc::new(tools);
        let (interrupt_tx, interrupt_rx) = tokio::sync::watch::channel(false);
        engine.permission_mode = PermissionMode::Bypass;
        engine.set_interrupt_receiver(interrupt_rx);
        engine.set_questioner(Arc::new(StopsInstead(Arc::new(interrupt_tx))));
        let hooked = with_hooks(
            &mut engine,
            // The hooks never stop the turn here: the question does.
            tokio::sync::watch::channel(false).0,
            serde_json::json!({
                "PostToolUse": [{ "command": "use" }],
                "PostToolBatch": [{ "command": "batch" }],
                "FileChanged": [{ "command": "changed" }],
            }),
        );
        let outcome = engine.submit_user_message("go").await;
        assert!(matches!(outcome, Err(EngineError::Interrupted)), "{name}");
        assert!(!ran.exists(), "{name}: the project's command started");
        // The note the model reads next names the file.
        assert!(
            engine
                .transcript()
                .messages()
                .iter()
                .any(|message| matches!(
                    message,
                    TranscriptMessage::User { content, .. }
                        if content.contains(NOT_VERIFIED) && content.contains("one.txt")
                )),
            "{name}"
        );
        // The edit's own hook ran before the stop; no hook started after it.
        assert_eq!(*hooked.lock().unwrap(), ["use"], "{name}");
        // One observation names both what was not verified and what was not run.
        let events = observed(&engine);
        assert_eq!(events.matches("pvf-stopped-").count(), 1, "{name}");
        assert!(events.contains(r#""notVerified":"#), "{name}");
        assert!(
            events.contains(r#""hooksSkipped":"FileChanged, PostToolBatch, PostToolUse""#),
            "{name}: {events}"
        );
    }
}

/// Installs `hooks` over the recording launcher and returns the commands it ran.
fn with_hooks(
    engine: &mut SessionEngine,
    stop: tokio::sync::watch::Sender<bool>,
    hooks: serde_json::Value,
) -> Arc<Mutex<Vec<String>>> {
    let ran = Arc::new(Mutex::new(Vec::new()));
    let bus = rightkit_hooks::agent_hooks::HookBus::with_process_launcher(
        8,
        Arc::new(StoppingHook(stop, ran.clone())),
        rightkit_sandbox::execution::ProcessLaunchContext {
            workspace_root: engine.workspace_root.display().to_string(),
            sandbox_profile: None,
            sandbox_required: false,
            network_required: false,
        },
    );
    bus.set_configured_hooks(rightkit_hooks::agent_hooks::chain::ConfiguredHooks::new(
        Some(hooks),
        None,
    ));
    engine.set_hook_bus(bus);
    ran
}

/// The hook running when the stop arrives ends its work; the next one does not start: here the second
/// edited file's `FileChanged` hook, and the `FileChanged` hooks after a `PostToolBatch` hook.
#[tokio::test]
async fn a_stop_lets_a_running_hook_finish_and_starts_no_next_one() {
    for (running, hooks) in [
        (
            "FileChanged",
            serde_json::json!({ "FileChanged": [{ "command": "halt-slowly" }] }),
        ),
        (
            "PostToolBatch",
            serde_json::json!({
                "PostToolBatch": [{ "command": "halt-slowly" }],
                "FileChanged": [{ "command": "changed" }],
            }),
        ),
    ] {
        let mut engine = engine(&format!("stop-{running}"), vec![completed(two_writes())]);
        let (interrupt_tx, interrupt_rx) = tokio::sync::watch::channel(false);
        engine.set_interrupt_receiver(interrupt_rx);
        let ran = with_hooks(&mut engine, interrupt_tx, hooks);
        assert!(engine.submit_user_message("go").await.is_err(), "{running}");
        assert_eq!(
            std::fs::read_to_string(engine.workspace_root.join("formatted.txt")).expect(running),
            "first half, second half",
            "{running}"
        );
        assert_eq!(*ran.lock().unwrap(), ["halt-slowly"], "{running}");
        assert!(
            observed(&engine).contains(r#""hooksSkipped":"FileChanged""#),
            "{running}"
        );
    }
}

/// A stop while the project's verifier runs ends the turn, and the verifier with all it started. It
/// needs a working process sandbox.
#[tokio::test]
async fn a_stop_ends_a_running_project_verifier() {
    let mut engine = engine(
        "verifier-stopped",
        vec![completed(vec![two_writes().remove(0)])],
    );
    // A child of the command leaves `started`, then `finished` once it is let go, so ending the
    // command's own process alone is not enough. On Windows both are `cmd`, which starts at once
    // inside the sandbox; the child waits for `go`, which is made only after the turn has ended.
    let slow: &[&str] = if cfg!(windows) {
        for (name, script) in [
            ("parent.cmd", "@cmd /d /c .\\child.cmd\r\n"),
            (
                "child.cmd",
                "@echo off\r\necho x> started\r\n:wait\r\nif not exist go goto wait\r\necho x> finished\r\n",
            ),
        ] {
            std::fs::write(engine.workspace_root.join(name), script).expect("batch file");
        }
        &["cmd", "/d", "/c", ".\\parent.cmd"]
    } else {
        &[
            "sh",
            "-c",
            "(touch started; sleep 3; touch finished) & wait",
        ]
    };
    with_project_verifier(&mut engine, slow);
    let root = engine.workspace_root.clone();
    let (interrupt_tx, interrupt_rx) = tokio::sync::watch::channel(false);
    engine.set_interrupt_receiver(interrupt_rx);
    let started = root.join("started");
    let stop = tokio::spawn(async move {
        while !started.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        interrupt_tx.send(true).expect("engine listens");
    });
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        engine.submit_user_message("go"),
    )
    .await
    .expect("the turn ends");
    assert!(root.join("started").exists(), "{}", observed(&engine));
    stop.await.expect("stop sent");
    assert!(matches!(outcome, Err(EngineError::Interrupted)));
    assert!(observed(&engine).contains("pvf-stopped-"));
    std::fs::write(root.join("go"), "go").expect("let go");
    // Longer than the command then takes: nothing of it is left to finish.
    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    assert!(!root.join("finished").exists(), "the verifier ran on");
}

/// The stall guardrail still sees the result of the call that finished before a stop.
#[tokio::test]
async fn a_stopped_turn_still_shows_its_results_to_the_stall_guardrail() {
    for (name, reply) in [
        ("stall-streamed", streamed(vec![two_writes().remove(0)])),
        ("stall-completed", completed(vec![two_writes().remove(0)])),
    ] {
        let mut engine = engine(name, vec![reply]);
        let (interrupt_tx, interrupt_rx) = tokio::sync::watch::channel(false);
        engine.set_interrupt_receiver(interrupt_rx);
        let bus = rightkit_hooks::agent_hooks::HookBus::with_process_launcher(
            8,
            Arc::new(StoppingHook(interrupt_tx, Default::default())),
            rightkit_sandbox::execution::ProcessLaunchContext {
                workspace_root: std::env::temp_dir().display().to_string(),
                sandbox_profile: None,
                sandbox_required: false,
                network_required: false,
            },
        );
        bus.set_configured_hooks(rightkit_hooks::agent_hooks::chain::ConfiguredHooks::new(
            Some(serde_json::json!({ "PostToolUse": [{ "command": "halt-turn" }] })),
            None,
        ));
        engine.set_hook_bus(bus);
        assert!(engine.submit_user_message("go").await.is_err(), "{name}");

        // Only a result seen before makes a different one start the run again.
        let edit = two_writes().remove(0);
        engine.stall_guardrail.record_call(&edit);
        engine.stall_guardrail.record_call(&edit);
        engine
            .stall_guardrail
            .observe_result(&edit, "another output");
        assert_eq!(engine.stall_guardrail.run_length(), 1, "{name}");
    }
}

#[tokio::test]
async fn unless_stopped_drops_work_under_way_and_never_starts_it_after_a_stop() {
    use crate::engine::session_controls::unless_stopped;
    let (interrupt_tx, interrupt_rx) = tokio::sync::watch::channel(false);
    let under_way = unless_stopped(Some(interrupt_rx.clone()), async {
        interrupt_tx.send(true).expect("the receiver listens");
        std::future::pending::<()>().await
    })
    .await;
    assert!(under_way.is_none());

    let mut started = false;
    assert!(unless_stopped(Some(interrupt_rx), async { started = true })
        .await
        .is_none());
    assert!(!started);
}

/// A person who never answers: the stop arrives while the answer is awaited. It does not watch the stop
/// itself, so only the engine can end the wait.
struct StopsInstead(Arc<tokio::sync::watch::Sender<bool>>);

impl StopsInstead {
    fn wait<T: Send + 'static>(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>> {
        let stop = self.0.clone();
        Box::pin(async move {
            stop.send(true).expect("engine listens");
            std::future::pending().await
        })
    }
}

impl rightkit_agent_coding_tools::UserQuestioner for StopsInstead {
    fn ask(
        &self,
        _questions: serde_json::Value,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<serde_json::Value, String>> + Send>,
    > {
        self.wait()
    }
}

impl rightkit_agent_coding_tools::PlanExit for StopsInstead {
    fn present(
        &self,
        _plan: String,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool, String>> + Send>> {
        self.wait()
    }
}

/// Asks for a credential as a cloud tool does, and stops the turn while the card is open.
struct AsksForCredential(Arc<tokio::sync::watch::Sender<bool>>);

#[async_trait::async_trait]
impl rightkit_agent_coding_tools::Tool for AsksForCredential {
    fn name(&self) -> &str {
        "ask_credential"
    }
    fn description(&self) -> &str {
        "asks for a credential"
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({ "type": "object" })
    }
    async fn execute(
        &self,
        _args: serde_json::Value,
        ctx: &rightkit_agent_coding_tools::ToolContext,
    ) -> rightkit_agent_coding_tools::ToolResult {
        let requester = ctx.credential_requester.clone().expect("a requester");
        let request = requester.request(
            ctx.tool_call_id.clone(),
            rightkit_agent_coding_tools::CredentialPrompt {
                provider: "cloudflare".into(),
                reason: "deploy".into(),
            },
        );
        self.0.send(true).expect("engine listens");
        let _ = request.await;
        rightkit_agent_coding_tools::ToolResult::ok("")
    }
    fn capability_class(&self) -> Option<rightkit_agent_policy::CapabilityClass> {
        Some(rightkit_agent_policy::CapabilityClass::ReadFile)
    }
}

/// The turn that calls `tool_name` ends at once when stopped, in both dispatch paths.
async fn a_stop_ends_the_wait(
    name: &str,
    tool_name: &str,
    arguments: &str,
    tool: impl Fn(Arc<tokio::sync::watch::Sender<bool>>) -> Box<dyn rightkit_agent_coding_tools::Tool>,
    wire: impl Fn(&mut SessionEngine, Arc<tokio::sync::watch::Sender<bool>>),
) {
    for (path, reply_of) in [
        ("streamed", streamed as fn(Vec<ToolCall>) -> Reply),
        ("completed", completed as fn(Vec<ToolCall>) -> Reply),
    ] {
        use_scratch_state();
        let session = format!("{name}-{path}");
        let root = std::env::temp_dir().join(format!("rk-{session}-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("workspace");
        let (interrupt_tx, interrupt_rx) = tokio::sync::watch::channel(false);
        let interrupt_tx = Arc::new(interrupt_tx);
        let waiting = ToolCall {
            extra_content: None,
            id: "waits".into(),
            name: tool_name.into(),
            arguments_json: arguments.into(),
        };
        let mut tools = ToolRegistry::new();
        tools.register(tool(interrupt_tx.clone()));
        let mut engine = SessionEngine::new(
            Arc::new(Script(Mutex::new(
                vec![reply_of(vec![waiting]), streamed_text("done")].into(),
            ))),
            Arc::new(tools),
            Arc::new(Conduit::new(256)),
            SessionEngineConfig {
                session_id: session,
                workspace_root: root,
                ..Default::default()
            },
        );
        engine.set_run_origin_sink(Arc::new(crate::InMemoryOriginSink::always_ready()));
        engine.set_run_changes_sink(Arc::new(crate::InMemoryRunChangesSink::default()));
        engine.permission_mode = PermissionMode::Bypass;
        engine.set_interrupt_receiver(interrupt_rx);
        wire(&mut engine, interrupt_tx);
        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            engine.submit_user_message("go"),
        )
        .await
        .unwrap_or_else(|_| panic!("{path}: the stop ends the wait"));
        assert!(matches!(outcome, Err(EngineError::Interrupted)), "{path}");
        assert_eq!(results(&engine, "waits").len(), 1, "{path}");
        assert!(
            engine.list_pending_credential_requests().is_empty(),
            "{path}"
        );
    }
}

#[tokio::test]
async fn a_stop_ends_an_open_question_at_once() {
    a_stop_ends_the_wait(
        "stop-question",
        "ask_user",
        r#"{"questions":[{"question":"Which?","header":"One","options":[{"label":"a","description":"a"},{"label":"b","description":"b"}]}]}"#,
        |_| Box::new(rightkit_agent_coding_tools::ask_user::AskUserTool),
        |engine, stop| engine.set_questioner(Arc::new(StopsInstead(stop))),
    )
    .await;
}

#[tokio::test]
async fn a_stop_ends_an_open_plan_at_once() {
    a_stop_ends_the_wait(
        "stop-plan",
        "exit_plan_mode",
        r#"{"plan":"do it"}"#,
        |_| Box::new(rightkit_agent_coding_tools::exit_plan_mode::ExitPlanModeTool),
        |engine, stop| engine.set_plan_exit(Arc::new(StopsInstead(stop))),
    )
    .await;
}

#[tokio::test]
async fn a_stop_ends_an_open_credential_request_at_once() {
    a_stop_ends_the_wait(
        "stop-credential",
        "ask_credential",
        "{}",
        |stop| Box::new(AsksForCredential(stop)),
        |_, _| {},
    )
    .await;
}

/// Trust taken back while an approval card is open: the card is cancelled and the call never runs. The
/// streamed path has `a_stop_at_an_approval_card_cancels_it_and_still_counts_the_reply`.
#[tokio::test]
async fn a_stop_at_an_approval_card_of_a_completed_reply_runs_nothing() {
    let mut engine = engine(
        "stop-approval-completed",
        vec![completed(vec![call(
            "one",
            r#"{"path":"one.txt","content":"1"}"#,
        )])],
    );
    let root = std::env::temp_dir().join(format!(
        "rk-recovery-stop-approval-completed-{}",
        std::process::id()
    ));
    engine.permission_mode = PermissionMode::Ask;
    let (interrupt_tx, interrupt_rx) = tokio::sync::watch::channel(false);
    engine.set_interrupt_receiver(interrupt_rx);
    let mut human = engine.conduit.subscribe_human();
    let stop = tokio::spawn(async move {
        loop {
            match human.recv().await {
                crate::conduit::ConduitReceive::Event(ProtocolEvent::ToolApprovalRequested {
                    ..
                }) => {
                    interrupt_tx.send(true).expect("engine listens");
                }
                crate::conduit::ConduitReceive::Event(ProtocolEvent::ToolApprovalResolved {
                    approved,
                    ..
                }) => return approved,
                crate::conduit::ConduitReceive::Closed => panic!("no resolution"),
                _ => {}
            }
        }
    });
    let outcome = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        engine.submit_user_message("go"),
    )
    .await
    .expect("the stop ends the turn");
    assert!(matches!(outcome, Err(EngineError::Interrupted)));
    assert!(!stop.await.expect("watcher"), "the card is denied");
    assert!(!root.join("one.txt").exists(), "the call never ran");
}

/// One reply that writes `body` to `file`, then text replies, with `check_in_edit` as
/// given, through both dispatch paths.
async fn checked_write(test: &str, file: &str, body: &str, on: bool) -> Vec<SessionEngine> {
    let arguments = serde_json::json!({ "path": file, "content": body }).to_string();
    let mut engines = Vec::new();
    for (path, reply_of) in [
        ("streamed", streamed as fn(Vec<ToolCall>) -> Reply),
        ("completed", completed as fn(Vec<ToolCall>) -> Reply),
    ] {
        let mut replies = vec![reply_of(vec![call("edit", &arguments)])];
        // Enough for the turn and both completion re-checks.
        replies.extend((0..3).map(|_| streamed_text("done")));
        let mut engine = engine(&format!("{test}-{path}"), replies);
        engine.check_in_edit = on;
        engine.submit_user_message("go").await.expect("turn");
        engines.push(engine);
    }
    engines
}

const SEPARATE_CHECK_MESSAGE: &str = "[post-edit verification]";

#[tokio::test]
async fn a_passed_check_is_one_line_of_the_edits_own_result() {
    for engine in checked_write("check-pass", "a.json", "{}", true).await {
        let result = results(&engine, "edit").remove(0);
        assert!(result.contains("\n\n[check] passed: config"), "{result}");
        assert!(!said(&engine).contains(SEPARATE_CHECK_MESSAGE));
        let events = observed(&engine);
        assert_eq!(events.matches(r#""id":"pvf-"#).count(), 1, "{events}");
        assert!(events.contains(r#""shownIn":"tool_result""#), "{events}");
        // What a resumed session reads back is what the model saw.
        assert!(events.contains("[check] passed: config"), "{events}");
    }
}

#[tokio::test]
async fn a_failed_check_is_in_the_result_and_still_holds_the_completion() {
    for engine in checked_write("check-fail", "a.json", "{ \"a\": ", true).await {
        let result = results(&engine, "edit").remove(0);
        assert!(result.contains("[check] failed:"), "{result}");
        let messages = engine.transcript().messages();
        let edit = messages.iter().position(
            |message| matches!(message, TranscriptMessage::Tool { tool_call_id, .. } if tool_call_id == "edit"),
        );
        let next = &messages[edit.expect("the result") + 1];
        assert!(
            matches!(next, TranscriptMessage::Assistant { .. }),
            "{next:?}"
        );
        assert!(observed(&engine).contains("pvf-recheck-2"));
    }
}

#[tokio::test]
async fn a_check_that_did_not_run_asks_for_no_further_turn() {
    for engine in checked_write("check-none", "a.txt", "text", true).await {
        let result = results(&engine, "edit").remove(0);
        assert!(result.contains("[check] not run: "), "{result}");
        assert!(!said(&engine).contains(SEPARATE_CHECK_MESSAGE));
        assert!(!observed(&engine).contains("pvf-recheck"));
    }
}

#[tokio::test]
async fn without_the_switch_a_result_carries_no_check() {
    for engine in checked_write("check-off", "a.json", "{ \"a\": ", false).await {
        assert!(!said(&engine).contains("[check]"));
        assert!(said(&engine).contains(SEPARATE_CHECK_MESSAGE));
    }
}

/// A stop while the check of a finished edit runs.
#[test]
fn an_edit_whose_check_was_cut_short_is_recorded_once() {
    let mut engine = engine("check-cut", Vec::new());
    let edit = two_writes().remove(0);
    let done = rightkit_agent_coding_tools::ToolResult::ok("wrote one.txt");
    engine.unrecorded_edit = Some(super::edit_check::UnrecordedEdit::new(&edit, None, &done));
    let mut recorded = std::collections::HashMap::new();
    engine.record_unrecorded_edit("s", &mut recorded);
    engine.record_unrecorded_edit("s", &mut recorded);
    // No turn began, so the engine adds that there is no task contract yet.
    let shown = results(&engine, "one");
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].starts_with("wrote one.txt"), "{shown:?}");
    assert!(recorded.contains_key("one"));
}

/// A stopped batch is not a completed answer. The adjacent normal control
/// covers completion and both previously admitted, read-only results.
#[tokio::test]
async fn tool_loop_stop_is_typed_and_preserves_preceding_reads() {
    for streamed in [false, true] {
        for count in [2_usize, 3] {
            let name = format!("typed-tool-loop-stop-{streamed}-{count}");
            let mut replies: Vec<Reply> = (0..count)
                .map(|i| {
                    let call = ToolCall {
                        extra_content: None,
                        id: format!("r{i}"),
                        name: "read_file".into(),
                        arguments_json: format!(
                            r#"{{"path":"notes.txt","offset":{},"limit":1}}"#,
                            i + 1
                        ),
                    };
                    if streamed {
                        Reply::Events(
                            vec![
                                LlmStreamEvent::ToolCall(call),
                                LlmStreamEvent::Finished(Some("tool_calls".into())),
                            ],
                            None,
                        )
                    } else {
                        Reply::Complete(LlmResponse {
                            tool_calls: vec![call],
                            finish_reason: Some("tool_calls".into()),
                            ..Default::default()
                        })
                    }
                })
                .collect();
            replies.push(if streamed {
                streamed_text("fixture complete")
            } else {
                Reply::Complete(LlmResponse::text("fixture complete"))
            });
            let mut harness = engine(&name, replies);
            let mut tools = ToolRegistry::new();
            tools.register(Box::new(
                rightkit_agent_coding_tools::read_file::ReadFileTool,
            ));
            harness.tools = Arc::new(tools);
            harness.loop_detector_config.kind_warn_threshold = 2;
            harness.loop_detector_config.kind_stop_threshold = 3;
            std::fs::write(
                harness.workspace_root.join("notes.txt"),
                "row-one\nrow-two\nrow-three\n",
            )
            .unwrap();

            let result = harness
                .submit_user_message("Read the requested rows.")
                .await;
            assert!(results(&harness, "r0")
                .iter()
                .any(|x| x.contains("row-one")));
            assert!(results(&harness, "r1")
                .iter()
                .any(|x| x.contains("row-two")));
            assert!(results(&harness, "r2").is_empty());
            let events = harness.conduit.events_after(0);
            let failed = events
                .iter()
                .filter(|event| {
                    matches!(
                        event,
                        ProtocolEvent::RunFailed { kind, .. } if kind == "tool_loop_stalled"
                    )
                })
                .count();
            let final_assistant = events.iter().any(|event| {
                matches!(
                    event,
                    ProtocolEvent::AssistantMessageCompleted {
                        phase: rightkit_agent_engine_protocol::AssistantMessagePhase::Final,
                        ..
                    }
                )
            });
            if count == 3 {
                assert!(
                    matches!(result, Err(EngineError::ToolLoopStalled)),
                    "{name}"
                );
                assert_eq!(failed, 1, "{name}");
                assert!(!final_assistant, "{name}");
            } else {
                assert_eq!(result.unwrap(), "fixture complete", "{name}");
                assert_eq!(failed, 0, "{name}");
                assert!(final_assistant, "{name}");
            }
        }
    }
}
