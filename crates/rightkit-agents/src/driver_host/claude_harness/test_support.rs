//! Shared test scaffolding for the Claude harness (cfg(test) only).
//!
//! The supervisor boots real child processes, so the scripted vendor is a small shell
//! script: it prints the scripted stdout lines, closes stdout (the reader then sees end of
//! stream) and appends everything written to its stdin to a file the test reads back.

use std::path::{Path, PathBuf};

use crate::driver_host::cli_runtime::adapter::CliLaunchSpec;
use crate::driver_host::cli_runtime::ids::{CliProviderId, CliTransportKind};
use crate::driver_host::{ClaudeLaunchOptions, RUN_SCOPED_POLICY};

#[cfg(unix)]
pub use scripted::ScriptedVendor;

#[cfg(unix)]
mod scripted {
    use std::path::PathBuf;
    use std::process::Stdio;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use crate::driver_host::claude_harness::supervisor::HarnessSpawner;
    use crate::driver_host::cli_runtime::adapter::CliLaunchSpec;

    const SCRIPT: &str = r#"cat "$1"; exec >&-; exec cat >> "$2""#;

    /// Scripted vendor process for harness tests. It records every launch spec it was
    /// given, so tests can assert the runtime finalized the spec before spawning.
    pub struct ScriptedVendor {
        dir: tempfile::TempDir,
        launched: Arc<Mutex<Vec<CliLaunchSpec>>>,
    }

    impl ScriptedVendor {
        pub fn new(lines: Vec<String>) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let script: String = lines.iter().map(|line| format!("{line}\n")).collect();
            std::fs::write(dir.path().join("stdout.jsonl"), script).unwrap();
            std::fs::write(dir.path().join("stdin.jsonl"), "").unwrap();
            Self {
                dir,
                launched: Arc::new(Mutex::new(Vec::new())),
            }
        }

        fn stdin_file(&self) -> PathBuf {
            self.dir.path().join("stdin.jsonl")
        }

        pub fn harness_spawner(&self) -> HarnessSpawner {
            let stdout_file = self.dir.path().join("stdout.jsonl");
            let stdin_file = self.stdin_file();
            let launched = self.launched.clone();
            Box::new(move |launch| {
                launched.lock().unwrap().push(launch.clone());
                let mut command = rightkit_child_process::command_std("/bin/sh");
                command
                    .arg("-c")
                    .arg(SCRIPT)
                    .arg("sh")
                    .arg(&stdout_file)
                    .arg(&stdin_file)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null());
                Ok(rightkit_child_process::OwnedCommand::from_command(command))
            })
        }

        pub fn launched(&self) -> Vec<CliLaunchSpec> {
            self.launched.lock().unwrap().clone()
        }

        /// Lines written to the vendor, without the `initialize` request every new process
        /// is sent. Waits (bounded) until at least `count` such lines have arrived.
        pub fn written(&self, count: usize) -> Vec<String> {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let text = std::fs::read_to_string(self.stdin_file()).unwrap();
                let lines: Vec<String> = text
                    .split_inclusive('\n')
                    .filter(|line| line.ends_with('\n'))
                    .map(|line| line.trim_end().to_string())
                    .filter(|line| !line.contains(r#""subtype":"initialize""#))
                    .collect();
                if lines.len() >= count || Instant::now() >= deadline {
                    return lines;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

/// Build the adapter-shaped launch spec the runtime expects: derived
/// from the legacy `ClaudeLaunchOptions::launch_spec` exactly like
/// `ClaudeAdapter::build_launch` does, with the session workspace as
/// the trust-checked cwd.
pub fn claude_launch_for_workspace(workspace_root: &Path) -> CliLaunchSpec {
    let options = ClaudeLaunchOptions {
        executable: PathBuf::from("/usr/local/bin/claude"),
        cwd: workspace_root.to_path_buf(),
        mcp_config: r#"{"mcpServers":{"host":{"command":"/usr/local/bin/host-mcp","args":[]}}}"#
            .to_string(),
        session_id: Some("550e8400-e29b-41d4-a716-446655440000".to_string()),
        resume_session_id: None,
        model: None,
    };
    let legacy = options.launch_spec().expect("baseline launch spec");
    CliLaunchSpec {
        provider_id: CliProviderId::new("claude"),
        transport: CliTransportKind::ClaudeStreamJson,
        executable: legacy.program,
        argv: legacy.args,
        env_keep: Vec::new(),
        env_remove: legacy.env_remove.into_iter().collect(),
        env: legacy.env.into_iter().collect(),
        cwd: workspace_root.to_path_buf(),
        mcp_server: None,
        profile_hash: "profile-hash".into(),
        session_id: "550e8400-e29b-41d4-a716-446655440000".into(),
    }
}

/// Helper assertion: the baseline launch carries the run-scoped
/// policy verbatim (byte-equivalence anchor from the frozen argv
/// snapshot lineage).
pub fn baseline_launch_carries_run_scoped_policy(launch: &CliLaunchSpec) -> bool {
    launch.argv.contains(&RUN_SCOPED_POLICY.to_string())
}
