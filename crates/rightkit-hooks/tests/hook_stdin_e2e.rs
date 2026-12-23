//! End to end through `HookBus`: the event JSON reaches the launcher as stdin in Claude Code's field
//! names, arguments too large for the environment go only to a hook that declares `"stdin": true`,
//! and a hook's answer about a finished call comes back as feedback.
#![cfg(feature = "agent_hooks")]

use rightkit_hooks::agent_hooks::{
    ConfiguredHooks, HookBus, HookOutcome, PostToolUseCall, PreToolUseOutcome, ProcessLaunchAdapter,
};
use std::sync::{Arc, Mutex};

type Call = (Vec<String>, serde_json::Value);

/// Records each launch and prints the hook's own command line as its answer.
#[derive(Default)]
struct Recorder(Mutex<Vec<Call>>);

#[async_trait::async_trait]
impl ProcessLaunchAdapter for Recorder {
    async fn run(
        &self,
        _: String,
        _: Vec<(&'static str, String)>,
        _: rightkit_sandbox::execution::ProcessLaunchContext,
    ) -> Result<std::process::Output, String> {
        Err("stdin launch expected".into())
    }

    fn accepts_stdin(&self) -> bool {
        true
    }

    async fn run_with_stdin(
        &self,
        command: String,
        envs: Vec<(&'static str, String)>,
        _: rightkit_sandbox::execution::ProcessLaunchContext,
        stdin: Vec<u8>,
    ) -> Result<std::process::Output, String> {
        let names = envs.into_iter().map(|(name, _)| name.to_string()).collect();
        let payload = serde_json::from_slice(&stdin).map_err(|error| error.to_string())?;
        self.0.lock().unwrap().push((names, payload));
        Ok(std::process::Output {
            status: Default::default(),
            stdout: command.into_bytes(),
            stderr: Vec::new(),
        })
    }
}

fn bus(recorder: &Arc<Recorder>, workspace: &str, hooks: serde_json::Value) -> HookBus {
    let bus = HookBus::with_process_launcher(
        8,
        recorder.clone(),
        rightkit_sandbox::execution::ProcessLaunchContext {
            workspace_root: workspace.into(),
            sandbox_profile: None,
            sandbox_required: false,
            network_required: false,
        },
    );
    bus.set_configured_hooks(ConfiguredHooks::new(Some(hooks), None));
    bus
}

#[tokio::test]
async fn large_arguments_reach_only_a_hook_that_reads_stdin() {
    let recorder = Arc::new(Recorder::default());
    let bus = bus(&recorder, ".", serde_json::json!({}));
    let input = serde_json::json!({ "content": "x".repeat(200 * 1024) });

    bus.set_configured_hooks(ConfiguredHooks::new(
        Some(serde_json::json!({ "PreToolUse": [{ "command": "check", "stdin": true }] })),
        None,
    ));
    let report = bus
        .run_event_hooks("PreToolUse", "s1", Some("write_file"), Some(&input), &[])
        .await;
    assert!(!report.is_denied(), "{:?}", report.reason);
    {
        let calls = recorder.0.lock().unwrap();
        let (envs, payload) = &calls[0];
        assert!(!envs.iter().any(|name| name.ends_with("HOOK_ARGS_JSON")));
        assert_eq!(payload["hook_event_name"], "PreToolUse");
        assert_eq!(payload["tool_name"], "write_file");
        assert_eq!(payload["tool_input"], input);
    }

    bus.set_configured_hooks(ConfiguredHooks::new(
        Some(serde_json::json!({ "PreToolUse": [{ "command": "check" }] })),
        None,
    ));
    let report = bus
        .run_event_hooks("PreToolUse", "s1", Some("write_file"), Some(&input), &[])
        .await;
    assert!(
        report.is_denied(),
        "an environment-only hook is still refused"
    );
    assert_eq!(recorder.0.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_finished_call_reaches_the_hook_whole_and_its_answer_comes_back() {
    let recorder = Arc::new(Recorder::default());
    let block = r#"{"decision":"block","reason":"run the formatter"}"#;
    let context =
        r#"{"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":"see docs"}}"#;
    let bus = bus(
        &recorder,
        r"\\?\D:\work",
        serde_json::json!({
            "PostToolUse": [{ "matcher": "write_file", "hooks": [
                { "type": "command", "command": block },
                { "type": "command", "command": context },
            ] }],
            "PostToolUseFailure": [{ "command": "{}" }],
        }),
    );
    let input = serde_json::json!({ "path": "a.rs", "content": "x".repeat(200 * 1024) });
    let mut call = PostToolUseCall {
        session_id: "s1",
        tool: "write_file",
        tool_use_id: "call-1",
        tool_input: &input,
        content: "written",
        is_error: false,
    };
    let report = bus.run_post_tool_use(call).await;
    assert_eq!(report.feedback, ["run the formatter", "see docs"]);
    assert_eq!(report.content, None, "only a rewrite hook changes the text");
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    {
        let calls = recorder.0.lock().unwrap();
        assert_eq!(calls.len(), 2);
        let payload = &calls[0].1;
        assert_eq!(payload["session_id"], "s1");
        assert_eq!(payload["hook_event_name"], "PostToolUse");
        assert_eq!(payload["cwd"], r"D:\work");
        assert_eq!(payload["tool_name"], "write_file");
        assert_eq!(payload["tool_use_id"], "call-1");
        assert_eq!(payload["tool_input"], input);
        assert_eq!(payload["tool_response"]["content"], "written");
        assert_eq!(payload["tool_response"]["isError"], false);
    }

    call.is_error = true;
    bus.run_post_tool_use(call).await;
    let calls = recorder.0.lock().unwrap();
    let failure = &calls.last().unwrap().1;
    assert_eq!(failure["hook_event_name"], "PostToolUseFailure");
    assert_eq!(failure["error"], "written");
}

#[tokio::test]
async fn stop_and_prompt_hooks_read_claude_fields() {
    let recorder = Arc::new(Recorder::default());
    let bus = bus(
        &recorder,
        "/work",
        serde_json::json!({
            "Stop": [{ "command": "{}" }],
            "UserPromptSubmit": [{ "command": "{}" }],
        }),
    );
    for blocks in [0, 1] {
        let outcome = bus
            .run_blocking_stop_event_for_role("Stop", "s1", "done", blocks, None, "All done.")
            .await;
        assert_eq!(outcome, HookOutcome::Proceed);
    }
    bus.run_event_hooks_with_fields(
        "UserPromptSubmit",
        "s1",
        None,
        None,
        &[],
        &serde_json::json!({ "prompt": "fix it" }),
    )
    .await;
    let calls = recorder.0.lock().unwrap();
    assert_eq!(calls[0].1["stop_hook_active"], false);
    assert_eq!(calls[1].1["stop_hook_active"], true);
    assert_eq!(calls[1].1["last_assistant_message"], "All done.");
    assert_eq!(calls[2].1["prompt"], "fix it");
    assert_eq!(calls[2].1["cwd"], "/work");
}

#[tokio::test]
async fn an_event_specific_deny_outranks_a_deprecated_approve() {
    let recorder = Arc::new(Recorder::default());
    let answer = r#"{"decision":"approve","hookSpecificOutput":{"permissionDecision":"deny","permissionDecisionReason":"no"}}"#;
    let bus = bus(
        &recorder,
        ".",
        serde_json::json!({ "PreToolUse": [{ "command": answer }] }),
    );
    let outcome = bus
        .run_pre_tool_use("s1", "shell", "call-1", &serde_json::json!({}))
        .await;
    assert_eq!(outcome, PreToolUseOutcome::Deny("no".into()));
    assert_eq!(recorder.0.lock().unwrap()[0].1["tool_use_id"], "call-1");
}
