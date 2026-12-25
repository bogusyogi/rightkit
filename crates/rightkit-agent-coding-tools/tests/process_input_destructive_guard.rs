//! Typed input to a background shell passes the same destructive guard as a shell command. The
//! shell reads typed text as a command, so a refused line must not reach the process.
#![cfg(all(unix, feature = "host"))]

use std::sync::Arc;

use rightkit_agent_coding_tools::background_shell::{
    spawn_background, BgShell, BgStatus, BgStore, ProcessTool,
};
use rightkit_agent_coding_tools::context::ToolContext;
use rightkit_agent_coding_tools::process_resource_authority::install_process_resource_profile;
use rightkit_agent_coding_tools::tool_trait::{Tool, ToolResult};
use rightkit_agent_engine_runtime_resources::ResourceProfile;
use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};

fn test_root(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("rk-process-input-{name}-{}", std::process::id()))
}

async fn assert_refused(name: &str, input: &str, refusal: &str) {
    let result = type_into_background_shell(name, input).await;
    assert!(result.is_error, "{input:?}: {}", result.content);
    assert!(
        result.content.contains(refusal),
        "{input:?}: {}",
        result.content
    );
}

/// Types `input` into a live `cat` process in Bypass mode and returns the tool's answer.
async fn type_into_background_shell(name: &str, input: &str) -> ToolResult {
    let root = test_root(name);
    let (cat, process_id, ctx) = cat_in(&root);

    let result = ProcessTool
        .execute(
            serde_json::json!({
                "operation": "input",
                "process_id": process_id,
                "input": input,
                "lease_epoch": 1,
                "input_sequence": 0,
            }),
            &ctx,
        )
        .await;
    cat.stop().await;
    let _ = std::fs::remove_dir_all(&root);
    result
}

#[tokio::test]
async fn typed_input_with_a_catastrophic_command_is_refused_in_bypass() {
    let result = type_into_background_shell("plain", "rm -rf /\n").await;
    assert!(result.is_error, "{}", result.content);
    assert!(
        result.content.contains("Blocked by destructive guard"),
        "{}",
        result.content
    );
}

#[tokio::test]
async fn control_keys_before_a_catastrophic_command_do_not_hide_it() {
    // Ctrl-C ahead of the line: the shell still runs the command, so the guard must see it.
    let result = type_into_background_shell("control", "\u{3}rm -rf /\n").await;
    assert!(result.is_error, "{}", result.content);
    assert!(
        result.content.contains("Blocked by destructive guard"),
        "{}",
        result.content
    );
}

#[tokio::test]
async fn typed_input_that_stops_the_owning_process_is_refused() {
    let stop = format!("{} stop\n", rightkit_agent_policy::protected_process_name());
    for (name, input) in [
        ("kill-all", "kill -9 -1\n"),
        ("kill-group", "kill 0\n"),
        ("stop", stop.as_str()),
    ] {
        assert_refused(name, input, "owning-process-protection").await;
    }
}

#[tokio::test]
async fn keys_that_join_words_do_not_hide_a_catastrophic_command() {
    for (name, input) in [
        ("joined", "x\u{3}rm -rf /\n"),
        ("arrow", "\u{1b}[Crm -rf /\n"),
        ("arrow-application", "\u{1b}OCrm -rf /\n"),
        ("pipe-escape", "\u{1b}[;rm -rf /\n"),
        ("open-quote", "echo \"\u{3}rm -rf /\n"),
        ("open-quote-end", "echo \"\n\u{4}rm -rf /\n"),
    ] {
        assert_refused(name, input, "Blocked by destructive guard").await;
    }
}

#[tokio::test]
async fn erase_and_home_keys_do_not_hide_a_catastrophic_command() {
    for (name, input) in [
        ("backspace", "rm -rf /x\u{7f}\n"),
        ("kill-word", "rm -rf /x\u{17}\n"),
        ("insert", "m -rf /\u{1}r\n"),
    ] {
        assert_refused(name, input, "Blocked by destructive guard").await;
    }
}

#[tokio::test]
async fn ordinary_interactive_input_reaches_the_process() {
    // Answers, Ctrl-C, Escape, arrows, editor and pager keys, and end of input after a line.
    let inputs = [
        "y\n",
        "yes\r",
        "\u{3}",
        "\u{1b}",
        "\u{1b}[A",
        "\u{1b}[B\n",
        "\u{1b}OA",
        "\u{1b}[D\u{1b}[D",
        "\u{7f}",
        "\u{15}",
        "\u{15}ls\n",
        "\u{7f}yes\n",
        "hello\n\u{4}",
        "\u{1b}:wq\r",
        "\u{19}",
        "jj\u{1b}[D\u{2}\u{b}",
    ];
    for (index, input) in inputs.into_iter().enumerate() {
        let result = type_into_background_shell(&format!("ordinary-{index}"), input).await;
        assert!(!result.is_error, "{input:?}: {}", result.content);
    }
}

#[tokio::test]
async fn typed_input_that_runs_a_catastrophic_script_is_refused() {
    rightkit_agent_coding_tools::shell::set_shell_exec_boundary_guard(true);
    let root = test_root("script");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("x.sh"), "rm -rf /\n").unwrap();
    assert_refused("script", "sh x.sh\n", "runs a file").await;

    // A link that leaves the workspace is never read, as in the shell tool.
    let outside = test_root("outside-target");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("x.sh"), "rm -rf /\n").unwrap();
    let root = test_root("outside-link");
    std::fs::create_dir_all(&root).unwrap();
    std::os::unix::fs::symlink(outside.join("x.sh"), root.join("link.sh")).unwrap();
    let result = type_into_background_shell("outside-link", "sh link.sh\n").await;
    let _ = std::fs::remove_dir_all(&outside);
    assert!(!result.is_error, "{}", result.content);
}

/// Types each chunk into one live `cat` process, one call each, and returns every answer.
async fn type_in_calls(name: &str, chunks: &[&str]) -> Vec<ToolResult> {
    let root = test_root(name);
    let (cat, process_id, ctx) = cat_in(&root);

    let mut results = Vec::new();
    // A refused call writes nothing, so it does not use up its sequence number.
    let mut sequence = 0;
    for chunk in chunks {
        let result = ProcessTool
            .execute(
                serde_json::json!({
                    "operation": "input",
                    "process_id": process_id,
                    "input": chunk,
                    "lease_epoch": 1,
                    "input_sequence": sequence,
                }),
                &ctx,
            )
            .await;
        sequence += u64::from(!result.is_error);
        results.push(result);
    }
    cat.stop().await;
    let _ = std::fs::remove_dir_all(&root);
    results
}

#[tokio::test]
async fn the_guard_reads_what_was_typed_since_the_last_line_end() {
    let cases: [(&str, &[&str], &str); 9] = [
        ("line", &["rm -rf ", "/\n"], "Blocked by destructive guard"),
        (
            "line-backspace",
            &["rm -rf /x", "\u{7f}\n"],
            "Blocked by destructive guard",
        ),
        (
            "line-kill-line",
            &["echo ", "\u{15}rm -rf ", "/\n"],
            "Blocked by destructive guard",
        ),
        (
            "line-kill-word",
            &["rm -rf /x", "\u{17}\n"],
            "Blocked by destructive guard",
        ),
        (
            "line-quote",
            &["echo \"\n", "\"; rm -rf /\n"],
            "Blocked by destructive guard",
        ),
        (
            "line-continued",
            &["rm -rf \\\n", "/\n"],
            "Blocked by destructive guard",
        ),
        (
            "line-insert",
            &["m -rf /", "\u{1}", "r\n"],
            "Blocked by destructive guard",
        ),
        (
            "line-sudo",
            &["sudo ", "reboot\n"],
            "Blocked by destructive guard",
        ),
        (
            "line-kill-all",
            &["kill -9 ", "-1\n"],
            "owning-process-protection",
        ),
    ];
    for (name, chunks, refusal) in cases {
        let results = type_in_calls(name, chunks).await;
        let (last, earlier) = results.split_last().unwrap();
        for result in earlier {
            assert!(!result.is_error, "{chunks:?}: {}", result.content);
        }
        assert!(last.is_error, "{chunks:?}: {}", last.content);
        assert!(
            last.content.contains(refusal),
            "{chunks:?}: {}",
            last.content
        );
    }
}

#[tokio::test]
async fn an_unfinished_line_that_passes_the_guard_reaches_the_process() {
    let cases: [&[&str]; 9] = [
        &["ec", "ho hi\n"],
        &["rm -rf ", "build\n"],
        &["ls /", "\n"],
        &["hel", "\u{7f}", "lp\n"],
        &["rm -rf \\\n", "build\n"],
        &["rm -rf x\n", "cd /\n"],
        &["it's done\n", "\u{4}"],
        &["We reboot the server on Monday.\n"],
        &["fn shutdown() {\n"],
    ];
    for (index, chunks) in cases.into_iter().enumerate() {
        for result in type_in_calls(&format!("line-passes-{index}"), chunks).await {
            assert!(!result.is_error, "{chunks:?}: {}", result.content);
        }
    }
}

/// One `process` call of `operation` in Bypass mode.
async fn process_call(ctx: &ToolContext, mut args: serde_json::Value, sequence: u64) -> ToolResult {
    args["lease_epoch"] = serde_json::json!(1);
    args["input_sequence"] = serde_json::json!(sequence);
    ProcessTool.execute(args, ctx).await
}

/// The `cat` of one case. It holds a process admission slot until it has exited, so every case
/// stops it; dropping this asks it to stop when an assertion fails first.
struct Cat(Arc<BgShell>);

impl Cat {
    /// Stops the process and waits until it has been reaped, which is when its slot is free.
    async fn stop(self) {
        self.0.kill();
        let ended = tokio::time::timeout(std::time::Duration::from_secs(30), async {
            while matches!(self.0.status(), BgStatus::Running) {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await;
        let status = self.0.status();
        assert!(
            ended.is_ok() && matches!(status, BgStatus::Killed),
            "cat was not stopped: {status:?}"
        );
    }
}

impl Drop for Cat {
    fn drop(&mut self) {
        self.0.kill();
    }
}

/// A live `cat` on a pipe in `root` and the context that types into it.
fn cat_in(root: &std::path::Path) -> (Cat, String, ToolContext) {
    let _ = install_process_resource_profile(ResourceProfile::Expanded);
    std::fs::create_dir_all(root).unwrap();
    let store = BgStore::default();
    let process_id = spawn_background("cat".into(), root, &store, None).unwrap();
    let ctx = ToolContext::new(
        "process-input-guard",
        root,
        PermissionMode::Bypass,
        WorkspaceTrust::Trusted,
    )
    .with_background_shells(store.clone())
    .with_durable_write_approval(true);
    let shell = store.lock().unwrap().get(&process_id).cloned().unwrap();
    (Cat(shell), process_id, ctx)
}

#[tokio::test]
async fn end_of_input_is_judged_with_what_was_typed() {
    let root = test_root("eof");
    let (cat, process_id, ctx) = cat_in(&root);
    for (sequence, input) in ["rm -rf ", "/"].into_iter().enumerate() {
        let typed =
            serde_json::json!({"operation": "input", "process_id": process_id, "input": input});
        let result = process_call(&ctx, typed, sequence as u64).await;
        assert!(!result.is_error, "{input:?}: {}", result.content);
    }
    let eof = serde_json::json!({"operation": "eof", "process_id": process_id});
    let result = process_call(&ctx, eof, 2).await;
    assert!(result.is_error, "{}", result.content);
    assert!(
        result.content.contains("send the command as one line"),
        "{}",
        result.content
    );
    cat.stop().await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn held_input_is_judged_again_when_it_is_written() {
    rightkit_agent_coding_tools::shell::set_shell_exec_boundary_guard(true);
    let root = test_root("held");
    let (cat, process_id, ctx) = cat_in(&root);
    std::fs::write(root.join("held.sh"), "echo ok\n").unwrap();
    let shell = Arc::clone(&cat.0);
    shell.set_human_attached(true);
    shell.note_human_input();

    let typed = serde_json::json!({"operation": "input", "process_id": process_id, "input": "sh held.sh\n"});
    let result = process_call(&ctx, typed, 0).await;
    assert!(!result.is_error, "{}", result.content);
    assert!(result.content.contains("queued"), "{}", result.content);
    // The file the held line runs changes before the line is written.
    std::fs::write(root.join("held.sh"), "rm -rf /\n").unwrap();

    let mut failures = Vec::new();
    for _ in 0..200 {
        failures = shell.take_input_failures();
        if !failures.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(
        failures
            .iter()
            .any(|failure| failure.contains("Blocked by destructive guard")),
        "{failures:?}"
    );
    cat.stop().await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn held_input_is_judged_after_the_input_held_before_it() {
    let root = test_root("held-split");
    let (cat, process_id, ctx) = cat_in(&root);
    let shell = Arc::clone(&cat.0);
    shell.set_human_attached(true);
    shell.note_human_input();

    let first =
        serde_json::json!({"operation": "input", "process_id": process_id, "input": "rm -rf "});
    let result = process_call(&ctx, first, 0).await;
    assert!(!result.is_error, "{}", result.content);
    let second =
        serde_json::json!({"operation": "input", "process_id": process_id, "input": "~\n"});
    let result = process_call(&ctx, second, 1).await;
    assert!(result.is_error, "{}", result.content);
    cat.stop().await;
    let _ = std::fs::remove_dir_all(&root);
}
