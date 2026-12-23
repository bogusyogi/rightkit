//! Launch options (rightkit#2418): each reaches the argv and is checked for shape.
#![cfg(feature = "claude")]

use rightkit_agents::claude::{build_args_with, ClaudeExtras, ClaudeOptions};

fn argv(extras: &ClaudeExtras) -> Result<String, String> {
    build_args_with(&ClaudeOptions::default(), extras).map(|args| args.join(" "))
}

#[test]
fn options_reach_argv() {
    let extras = ClaudeExtras {
        agents: Some(r#"{"reviewer":{"prompt":"review"}}"#.into()),
        agent: Some("reviewer".into()),
        betas: vec!["beta-1".into()],
        sandbox: Some(r#"{"enabled":true}"#.into()),
        setting_sources: Some(vec!["project".into()]),
        plugin_dirs: vec!["plugins".into()],
        continue_session: true,
        no_session_persistence: true,
        task_budget: Some(5000),
        debug: true,
        debug_file: Some("debug.log".into()),
        ..ClaudeExtras::default()
    };
    let args = argv(&extras).unwrap();
    for flag in [
        r#"--agents {"reviewer":{"prompt":"review"}}"#,
        "--agent reviewer",
        "--betas beta-1",
        r#"--settings {"sandbox":{"enabled":true}}"#,
        "--setting-sources project",
        "--plugin-dir plugins",
        "--continue",
        "--no-session-persistence",
        "--task-budget 5000",
        "--debug",
        "--debug-file debug.log",
    ] {
        assert!(args.contains(flag), "missing {flag}");
    }
}

#[test]
fn misshapen_options_are_refused() {
    let refused: [fn(&mut ClaudeExtras); 7] = [
        |e| e.agents = Some(r#"{"a":{"permissionMode":"bypassPermissions"}}"#.into()),
        |e| e.agent = Some("-x".into()),
        |e| e.betas = vec!["a b".into()],
        |e| e.sandbox = Some("[]".into()),
        |e| e.setting_sources = Some(vec!["managed".into()]),
        |e| e.task_budget = Some(0),
        |e| e.debug_file = Some("--x".into()),
    ];
    for (index, set) in refused.iter().enumerate() {
        let mut extras = ClaudeExtras::default();
        set(&mut extras);
        assert!(argv(&extras).is_err(), "case {index} was accepted");
    }
}
