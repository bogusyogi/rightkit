//! End to end: on Windows a hook command that quotes a path with spaces reaches `cmd` intact.
#![cfg(all(windows, feature = "agent_hooks"))]

use rightkit_hooks::agent_hooks::{ConfiguredHooks, HookBus};

#[tokio::test]
async fn a_quoted_path_with_spaces_runs() {
    let dir = std::env::temp_dir().join(format!("rk hooks quotes {}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("my hook.cmd");
    std::fs::write(&script, "@echo %~1> \"%~dp0out.txt\"\r\n").unwrap();

    let bus = HookBus::new(8);
    let command = format!("\"{}\" \"two words\"", script.display());
    bus.set_configured_hooks(ConfiguredHooks::new(
        Some(serde_json::json!({ "SessionEnd": [{ "command": command }] })),
        None,
    ));
    let report = bus
        .run_event_hooks("SessionEnd", "s1", None, None, &[])
        .await;

    let out = std::fs::read_to_string(dir.join("out.txt"));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        out.unwrap_or_else(|error| panic!("{error}: {:?}", report.errors))
            .trim(),
        "two words"
    );
}
