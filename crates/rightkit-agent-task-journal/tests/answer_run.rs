#![cfg(feature = "cli-run")]

use std::path::PathBuf;

use rightkit_agent_task_journal::agent_cli::{self, CliWords};
use rightkit_agent_task_journal::answer_run::{
    answer_once, ask_claude, ask_codex, claude_program, AnswerHost, AnswerRules, Places,
};
use rightkit_agent_task_journal::breaker::RunBreaker;
use rightkit_agent_task_journal::routes::Route;
use rightkit_agent_task_journal::TaskError;
use serde_json::{Map, Value};

static WORDS: CliWords = CliWords {
    not_installed: "not installed",
    not_signed_in: "not signed in",
    timed_out: "timed out",
    output_too_large: "too large",
};

static RULES: AnswerRules = AnswerRules {
    claude: Route {
        id: "claude-code",
        label: "Claude Code",
    },
    codex: Route {
        id: "codex-exec",
        label: "Codex",
    },
    primary_key: "route",
    fallback_key: "fallback",
    claude_path_key: "cliPath",
    cli: &WORDS,
    tools_not_off: "tools not off",
    settings_unreadable: "settings unreadable",
    claude_path_not_executable: "path not executable",
    claude_not_found: "claude not found",
    codex_not_found: "codex not found",
    preamble: "preamble",
    speech_preamble: "speech",
};

/// Settings that cannot be read, on a computer with no program anywhere.
struct Host {
    stopped: bool,
}

impl AnswerHost for Host {
    fn rules(&self) -> &'static AnswerRules {
        &RULES
    }
    fn protected_settings(&self) -> Option<Map<String, Value>> {
        None
    }
    fn places(&self) -> Places {
        Places {
            home: std::env::temp_dir().join("no-such-home"),
            appdata: None,
            search_path: None,
        }
    }
    fn scratch_root(&self) -> PathBuf {
        std::env::temp_dir().join("no-such-scratch")
    }
    fn scratch_removed(&self) -> fn(std::io::Result<()>) {
        |_| {}
    }
    fn require_switch(&self) -> Result<(), TaskError> {
        Ok(())
    }
    fn require_not_stopped(&self) -> Result<(), TaskError> {
        if self.stopped {
            Err(TaskError::new("automation_stopped", "stopped"))
        } else {
            Ok(())
        }
    }
    fn attempts_unrecorded(&self) {}
}

fn no_project_files(env: &[(String, String)]) -> bool {
    env.iter()
        .any(|(name, value)| name == "CLAUDE_CODE_DISABLE_CLAUDE_MDS" && value == "1")
}

// The whole argument list is compared, so that a preset change that gives a run a tool is seen.
#[test]
fn claude_is_launched_with_every_tool_off() {
    let spec = agent_cli::answer_only_spec(PathBuf::from("claude")).expect("tools off");
    assert_eq!(
        spec.args,
        [
            "-p",
            "--output-format",
            "json",
            "--no-session-persistence",
            "--disable-slash-commands",
            "--strict-mcp-config",
            "--setting-sources",
            "local",
            "--disallowedTools",
            "*",
            "--tools",
            "",
        ]
    );
    assert_eq!(spec.model_args, ["--model", "{model}"]);
    assert!(no_project_files(&spec.env_set));
}

#[test]
fn codex_is_launched_with_its_tools_off_in_a_read_only_sandbox() {
    let spec = agent_cli::codex_no_tools_spec(PathBuf::from("codex"));
    assert_eq!(
        spec.args,
        [
            "exec",
            "--disable",
            "shell_tool",
            "--disable",
            "unified_exec",
            "--disable",
            "view_image",
            "--disable",
            "apps",
            "--disable",
            "plugins",
            "--disable",
            "browser_use",
            "--disable",
            "computer_use",
            "--disable",
            "multi_agent",
            "--sandbox",
            "read-only",
            "--skip-git-repo-check",
            "--ephemeral",
            "--ignore-user-config",
            "--ignore-rules",
            "--color",
            "never",
            "-",
        ]
    );
}

#[test]
fn a_stopped_computer_runs_neither_program() {
    let host = Host { stopped: true };
    for run in [
        ask_claude(&host, "system", "question", ""),
        ask_codex(&host, "system", "question"),
    ] {
        assert_eq!(run.err().expect("refused").code, "automation_stopped");
    }
}

#[test]
fn unreadable_settings_find_no_claude_program() {
    let error = claude_program(&Host { stopped: false }).expect_err("refused");
    assert_eq!(error.code, "agent_not_installed");
    assert_eq!(error.message, "settings unreadable");
}

#[test]
fn a_blank_or_oversized_question_is_refused_before_any_run() {
    let host = Host { stopped: false };
    for question in ["  ", "12345"] {
        let (code, _) = answer_once(&host, question, 4).expect_err("refused");
        assert_eq!(code, "invalid_params");
    }
}

#[test]
fn a_tripped_breaker_stays_tripped_until_reset() {
    let dir = std::env::temp_dir().join(format!("answer-run-breaker-{}", std::process::id()));
    let path = dir.join("breaker.json");
    let breaker = RunBreaker::new(2, 10);
    breaker.reset(&path).expect("fresh state");
    for _ in 0..2 {
        breaker.admit_run(&path, "paused").expect("admitted");
    }
    let error = breaker.admit_run(&path, "paused").expect_err("tripped");
    assert_eq!(error.code, "breaker_open");
    assert!(RunBreaker::new(2, 10).tripped(&path));
    breaker.reset(&path).expect("reset");
    assert!(!breaker.tripped(&path));
    let _ = std::fs::remove_dir_all(&dir);
}
