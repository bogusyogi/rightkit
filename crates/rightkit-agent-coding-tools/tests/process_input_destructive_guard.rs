//! Typed input to a background shell passes the same destructive guard as a shell command. The
//! shell reads typed text as a command, so a refused line must not reach the process.
#![cfg(all(unix, feature = "host"))]

use rightkit_agent_coding_tools::background_shell::{spawn_background, BgStore, ProcessTool};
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
    let _ = install_process_resource_profile(ResourceProfile::Expanded);
    let root = test_root(name);
    std::fs::create_dir_all(&root).unwrap();
    let store = BgStore::default();
    // `cat` stays open on its stdin, so only the guard can stop the typed line.
    let process_id = spawn_background("cat".into(), &root, &store, None).unwrap();
    let ctx = ToolContext::new(
        "process-input-guard",
        &root,
        PermissionMode::Bypass,
        WorkspaceTrust::Trusted,
    )
    .with_background_shells(store.clone())
    .with_durable_write_approval(true);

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
async fn editing_keys_mixed_with_text_are_refused() {
    for (name, input) in [
        ("backspace", "rm -rf /x\u{7f}\n"),
        ("kill-word", "rm -rf /x\u{17}\n"),
        ("insert", "m -rf /\u{1}r\n"),
    ] {
        assert_refused(name, input, "line-editing keys").await;
    }
}

#[tokio::test]
async fn ordinary_interactive_input_reaches_the_process() {
    // Answers, Ctrl-C, Escape, arrows, a lone erase key, and end of input after a line.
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
    let _ = install_process_resource_profile(ResourceProfile::Expanded);
    let root = test_root(name);
    std::fs::create_dir_all(&root).unwrap();
    let store = BgStore::default();
    let process_id = spawn_background("cat".into(), &root, &store, None).unwrap();
    let ctx = ToolContext::new(
        "process-input-guard",
        &root,
        PermissionMode::Bypass,
        WorkspaceTrust::Trusted,
    )
    .with_background_shells(store.clone())
    .with_durable_write_approval(true);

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
    let _ = std::fs::remove_dir_all(&root);
    results
}

#[tokio::test]
async fn a_command_split_over_calls_is_refused_before_its_last_part_is_sent() {
    let cases: [(&str, &[&str], &str); 8] = [
        ("split", &["rm -rf ", "/\n"], "Blocked by destructive guard"),
        (
            "split-backspace",
            &["rm -rf /x", "\u{7f}\n"],
            "Blocked by destructive guard",
        ),
        (
            "split-kill-line",
            &["echo ", "\u{15}rm -rf ", "/\n"],
            "Blocked by destructive guard",
        ),
        (
            "split-kill-word",
            &["rm -rf /x", "\u{17}\n"],
            "Blocked by destructive guard",
        ),
        (
            "split-continued",
            &["rm -rf \\\n", "/\n"],
            "Blocked by destructive guard",
        ),
        (
            "split-quote",
            &["echo \"\n", "\"; rm -rf /\n"],
            "Blocked by destructive guard",
        ),
        (
            "split-insert",
            &["m -rf /", "\u{1}", "r\n"],
            "line-editing keys",
        ),
        (
            "split-kill-all",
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
async fn ordinary_split_input_reaches_the_process() {
    let cases: [&[&str]; 7] = [
        &["ec", "ho hi\n"],
        &["rm -rf ", "build\n"],
        &["ls /", "\n"],
        &["hel", "\u{7f}", "lp\n"],
        &["rm -rf \\\n", "build\n"],
        &["rm -rf x\n", "cd /\n"],
        &["it's done\n", "\u{4}"],
    ];
    for (index, chunks) in cases.into_iter().enumerate() {
        for result in type_in_calls(&format!("split-ordinary-{index}"), chunks).await {
            assert!(!result.is_error, "{chunks:?}: {}", result.content);
        }
    }
}
