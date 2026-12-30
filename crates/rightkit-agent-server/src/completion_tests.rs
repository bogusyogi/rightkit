//! `run_tests`: before a turn that edited code may end, run the edited package's own tests.
//!
//! The gate is a `Stop` hook the daemon answers itself, so it uses the re-entry, bounds and events
//! the engine already has for `Stop` hooks. A failure goes back to the model once. A second one, or
//! tests that could not run, end the turn with a note in the answer; neither is ever called passed.
//! A sub-agent's turn does not run it; its parent's turn does, for what the parent itself edited.

use crate::api::{lock_recover, now_iso};
use rightkit_agent_coding_tools::check_runner::parse_exit_code;
use rightkit_agent_coding_tools::{Tool, ToolContext};
use rightkit_agent_engine_core::conduit::Conduit;
use rightkit_agent_engine_protocol::{OrchestrationObservation, ProtocolEvent};
use rightkit_agent_policy::{PermissionMode, WorkspaceTrust};
use std::collections::{BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

/// The gate's name in the hook chain. The daemon's hook launcher answers it; no program has it.
pub(crate) const STOP_GATE: &str = "rightkit-internal:completion-tests";

/// The hook chain's own ceiling for one hook, in seconds.
const HOOK_TIMEOUT_SECS: u64 = 600;
/// Time all commands of one check share: below the hook's ceiling, so the gate reports a timeout itself.
const BUDGET: Duration = Duration::from_secs(240);
/// The longest one foreground shell command may be given.
const MAX_COMMAND_MS: u64 = 300_000;
/// Packages checked in one go; the rest are named as not run.
const MAX_PACKAGES: usize = 3;
/// Characters of a failing run's output the model gets.
const MAX_REPORT_CHARS: usize = 4_000;

const CODE_EXTENSIONS: &[&str] = &[
    "rs", "py", "js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts", "vue", "svelte", "go",
];

/// What the gate reads of a live session.
pub(crate) struct Watched {
    pub(crate) workspace: PathBuf,
    pub(crate) trust: WorkspaceTrust,
    pub(crate) mode: tokio::sync::watch::Receiver<PermissionMode>,
    /// `true` once the user stopped the turn.
    pub(crate) stop: tokio::sync::watch::Receiver<bool>,
    pub(crate) conduit: Weak<Conduit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Verdict {
    Passed(String),
    Failed(String),
    NotRun(String),
}

pub(crate) struct Session {
    watched: Watched,
    /// Start of the running turn; edits since then are what it is judged by.
    turn_started: String,
    sent_back: bool,
    /// What was last tested (commands and file contents) and what came out.
    last: Option<(String, Verdict)>,
}

pub(crate) fn sessions() -> &'static Mutex<HashMap<String, Session>> {
    static SESSIONS: OnceLock<Mutex<HashMap<String, Session>>> = OnceLock::new();
    SESSIONS.get_or_init(Default::default)
}

pub(crate) fn watch_session(session_id: &str, watched: Watched) {
    lock_recover(sessions(), "completion_tests.sessions").insert(
        session_id.to_string(),
        Session {
            watched,
            turn_started: now_iso(),
            sent_back: false,
            last: None,
        },
    );
}

pub(crate) fn begin_turn(session_id: &str) {
    if let Some(session) = lock_recover(sessions(), "completion_tests.sessions").get_mut(session_id)
    {
        session.turn_started = now_iso();
        session.sent_back = false;
    }
}

pub(crate) fn forget_session(session_id: &str) {
    lock_recover(sessions(), "completion_tests.sessions").remove(session_id);
}

/// `configured`, the user's `[hooks]` table, with the gate as the last `Stop` hook.
pub(crate) fn with_stop_gate(configured: Option<serde_json::Value>) -> Option<serde_json::Value> {
    let gate = serde_json::json!({"command": STOP_GATE, "timeoutSecs": HOOK_TIMEOUT_SECS});
    let mut hooks = configured.unwrap_or_else(|| serde_json::json!({}));
    // A table or list of another shape is the user's mistake to hear about, not ours to replace.
    if let Some(table) = hooks.as_object_mut() {
        if let Some(stop) = table
            .entry("Stop")
            .or_insert_with(|| serde_json::json!([]))
            .as_array_mut()
        {
            stop.push(gate);
        }
    }
    Some(hooks)
}

/// The gate's answer to one `Stop` event, as the output of a hook program: exit 0 lets the turn
/// end, 2 sends the text back to the model, 1 ends the turn with the text in the answer.
pub(crate) async fn answer_stop(event: &[u8]) -> std::process::Output {
    let session_id = serde_json::from_slice::<serde_json::Value>(event)
        .ok()
        .and_then(|event| event["session_id"].as_str().map(str::to_string))
        .unwrap_or_default();
    let (code, text) = judge(&session_id).await;
    hook_output(code, text)
}

fn hook_output(code: u8, text: String) -> std::process::Output {
    #[cfg(unix)]
    let status = std::os::unix::process::ExitStatusExt::from_raw(i32::from(code) << 8);
    #[cfg(windows)]
    let status = std::os::windows::process::ExitStatusExt::from_raw(u32::from(code));
    std::process::Output {
        status,
        stdout: Vec::new(),
        stderr: text.into_bytes(),
    }
}

async fn judge(session_id: &str) -> (u8, String) {
    let Some((workspace, turn_started, sent_back, last)) =
        lock_recover(sessions(), "completion_tests.sessions")
            .get(session_id)
            .map(|session| {
                (
                    session.watched.workspace.clone(),
                    session.turn_started.clone(),
                    session.sent_back,
                    session.last.clone(),
                )
            })
    else {
        return (0, String::new());
    };
    let session = session_id.to_string();
    let edited = tokio::task::spawn_blocking(move || {
        let edits = crate::api_run_changes::shared_run_changes_store()
            .session_entries_since(&session, &turn_started);
        let edits: BTreeSet<PathBuf> = edits
            .into_iter()
            .flat_map(|(_, entry)| {
                let root = PathBuf::from(entry.workspace_root);
                [Some(entry.path), entry.original_path]
                    .into_iter()
                    .flatten()
                    .map(move |path| root.join(path))
            })
            .filter(|path| is_code(path))
            .collect();
        let plan = plan(&workspace, &edits);
        let state = state_of(&edits, &plan);
        (edits, plan, state)
    })
    .await;
    let Ok((edits, plan, state)) = edited else {
        return (0, String::new());
    };
    if edits.is_empty() {
        return (0, String::new());
    }
    // The same files with the same content were tested before: the answer stands.
    let verdict = match last.filter(|(tested, _)| *tested == state) {
        Some((_, verdict)) => verdict,
        None => {
            let verdict = run(session_id, &plan).await;
            tell(session_id, &plan, &verdict);
            verdict
        }
    };
    let answer = answer_for(&verdict, sent_back);
    if let Some(session) = lock_recover(sessions(), "completion_tests.sessions").get_mut(session_id)
    {
        session.sent_back |= answer.0 == 2;
        session.last = Some((state, verdict));
    }
    answer
}

/// The hook's exit code and text for `verdict`.
fn answer_for(verdict: &Verdict, sent_back: bool) -> (u8, String) {
    match verdict {
        Verdict::Passed(_) => (0, String::new()),
        Verdict::Failed(report) if !sent_back => (
            2,
            format!(
                "The tests of the package you edited fail, so the work is not finished.\n{report}"
            ),
        ),
        Verdict::Failed(report) => (
            1,
            format!("[tests] FAILED: the tests of the edited package still fail.\n{report}"),
        ),
        Verdict::NotRun(reason) => (
            1,
            format!(
                "[tests] NOT RUN: {reason}. The change is not confirmed by the project's tests."
            ),
        ),
    }
}

fn is_code(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| CODE_EXTENSIONS.contains(&extension))
}

/// The commands to run, or why there is none.
type Plan = Result<Vec<String>, String>;

fn plan(workspace: &Path, edited: &BTreeSet<PathBuf>) -> Plan {
    let mut commands = BTreeSet::new();
    let mut without: BTreeSet<String> = BTreeSet::new();
    for file in edited {
        // Entries carry the resolved root, the session may name it through a link.
        let root = std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
        match test_command(&root, file) {
            Ok(command) => {
                commands.insert(command);
            }
            Err(reason) => {
                without.insert(reason);
            }
        }
    }
    if commands.is_empty() {
        return Err(without.into_iter().collect::<Vec<_>>().join("; "));
    }
    Ok(commands.into_iter().collect())
}

/// The test command of the package that owns `file`: the nearest manifest at or above it, never
/// above the workspace.
fn test_command(workspace: &Path, file: &Path) -> Result<String, String> {
    let inside = file
        .strip_prefix(workspace)
        .map_err(|_| "an edited file is outside the workspace".to_string())?;
    let mut folder = inside.parent();
    while let Some(relative) = folder {
        let absolute = workspace.join(relative);
        if let Some(command) = command_in(&absolute, relative, inside) {
            return command;
        }
        folder = relative.parent();
    }
    Err(format!("no test setup was found for {}", inside.display()))
}

/// `None` when `folder` holds no manifest of the file's language, so the search goes on above it.
fn command_in(folder: &Path, relative: &Path, file: &Path) -> Option<Result<String, String>> {
    let extension = file.extension()?.to_str()?;
    let has = |name: &str| folder.join(name).is_file();
    let at = || shell_path(relative);
    match extension {
        "rs" => {
            let manifest = std::fs::read_to_string(folder.join("Cargo.toml")).ok()?;
            // A workspace root without a package of its own does not own the file.
            manifest
                .parse::<toml::Table>()
                .ok()?
                .contains_key("package")
                .then(|| {
                    at().map(|at| match at.as_str() {
                        "." => "cargo test".to_string(),
                        at => format!("cargo test --manifest-path {at}/Cargo.toml"),
                    })
                })
        }
        "go" => has("go.mod").then(|| {
            let package = file
                .parent()
                .and_then(|parent| parent.strip_prefix(relative).ok())
                .unwrap_or(Path::new(""));
            Ok(format!(
                "go -C {} test ./{}",
                at()?,
                shell_path(package)?.trim_start_matches('.')
            ))
        }),
        "py" => (has("pyproject.toml")
            || has("setup.py")
            || has("setup.cfg")
            || has("pytest.ini")
            || has("tox.ini")
            || folder.join("tests").is_dir())
        .then(|| {
            at().map(|at| match at.as_str() {
                "." if uses_only_unittest(folder) => {
                    "python3 -m unittest discover tests".to_string()
                }
                at => format!("python3 -m pytest -q {at}"),
            })
        }),
        _ => {
            let manifest = std::fs::read_to_string(folder.join("package.json")).ok()?;
            let manifest: serde_json::Value = serde_json::from_str(&manifest).ok()?;
            let script = manifest["scripts"]["test"].as_str().unwrap_or_default();
            Some(
                if script.trim().is_empty() || script.contains("no test specified") {
                    Err(format!(
                        "{} has no test script",
                        relative.join("package.json").display()
                    ))
                } else {
                    at().map(|at| {
                        if has("pnpm-lock.yaml") {
                            format!("pnpm --dir {at} test")
                        } else if has("yarn.lock") {
                            format!("yarn --cwd {at} test")
                        } else {
                            format!("npm --prefix {at} test")
                        }
                    })
                },
            )
        }
    }
}

/// Whether the project's own test setup runs `unittest discover` on `tests` and never names
/// pytest. Pytest may refuse to collect such a suite, which says nothing about the edit.
fn uses_only_unittest(folder: &Path) -> bool {
    if folder.join("pytest.ini").is_file()
        || folder.join("conftest.py").is_file()
        || folder.join("tests/conftest.py").is_file()
        || !folder.join("tests").is_dir()
    {
        return false;
    }
    let setup: String = [
        "tox.ini",
        "makefile",
        "Makefile",
        "setup.cfg",
        "pyproject.toml",
        "noxfile.py",
    ]
    .iter()
    .filter_map(|name| std::fs::read_to_string(folder.join(name)).ok())
    .collect();
    setup.contains("unittest discover") && !setup.contains("pytest")
}

/// `relative` as one word of a shell command, `.` for the workspace itself. A name that would need
/// quoting is refused: the command is judged by the same policy as any other, as plain words.
fn shell_path(relative: &Path) -> Result<String, String> {
    let mut parts = Vec::new();
    for part in relative.components() {
        let plain = match part {
            Component::Normal(name) => name.to_str().filter(|name| {
                !name.starts_with('-')
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@'))
            }),
            _ => None,
        };
        parts.push(plain.ok_or_else(|| {
            format!(
                "the folder name {} cannot be used in a command",
                relative.display()
            )
        })?);
    }
    Ok(if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    })
}

/// What a verdict holds for: the commands and the edited files' contents.
fn state_of(edited: &BTreeSet<PathBuf>, plan: &Plan) -> String {
    let mut digest = rightkit_fs::digest::Sha256Hasher::new();
    let commands = match plan {
        Ok(commands) => commands.join("\n"),
        Err(reason) => reason.clone(),
    };
    digest.update(commands.as_bytes());
    for file in edited {
        digest.update(b"\0");
        digest.update(file.to_string_lossy().as_bytes());
        digest.update(b"\0");
        let content = std::fs::read(file)
            .map(|bytes| rightkit_fs::digest::sha256_bytes(&bytes))
            .unwrap_or_else(|_| "gone".to_string());
        digest.update(content.as_bytes());
    }
    digest.finalize()
}

async fn run(session_id: &str, plan: &Plan) -> Verdict {
    let commands = match plan {
        Ok(commands) => commands,
        Err(reason) => return Verdict::NotRun(reason.clone()),
    };
    let Some((context, mut stop)) = lock_recover(sessions(), "completion_tests.sessions")
        .get(session_id)
        .map(|session| {
            let watched = &session.watched;
            // The session's own mode: the gate runs nothing the agent would have to ask for.
            let context = ToolContext::new(
                session_id,
                watched.workspace.clone(),
                *watched.mode.borrow(),
                watched.trust,
            )
            .with_cancel_rx(watched.stop.clone());
            (context, watched.stop.clone())
        })
    else {
        return Verdict::NotRun("the session ended".to_string());
    };
    let deadline = Instant::now() + BUDGET;
    let mut passed = Vec::new();
    for (index, command) in commands.iter().enumerate() {
        if index >= MAX_PACKAGES {
            return Verdict::NotRun(format!(
                "{} packages were edited; only {} were tested",
                commands.len(),
                passed.join(", ")
            ));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left < Duration::from_secs(1) {
            return Verdict::NotRun(format!("no time was left for `{command}`"));
        }
        let arguments = serde_json::json!({
            "command": command,
            "timeout_ms": u64::try_from(left.as_millis()).map_or(MAX_COMMAND_MS, |ms| ms.min(MAX_COMMAND_MS)),
        });
        let result = tokio::select! {
            // Also ends when the session is gone.
            () = async { let _ = stop.wait_for(|stopped| *stopped).await; } => {
                return Verdict::NotRun("the turn was stopped".to_string());
            }
            result = rightkit_agent_coding_tools::shell::ShellTool.execute(arguments, &context) => result,
        };
        match read_result(command, &result.content, result.is_error) {
            Verdict::Passed(what) => passed.push(what),
            other => return other,
        }
    }
    Verdict::Passed(passed.join(", "))
}

/// Read one command's result. Only a clean exit is a pass, and a run that never got to the tests is
/// not a failure of the tests.
fn read_result(command: &str, output: &str, is_error: bool) -> Verdict {
    let exited = output.contains("[exit ");
    let code = parse_exit_code(output);
    if !is_error && (!exited || code == 0) {
        return if output.contains("no tests ran") || output.contains("Ran 0 tests") {
            Verdict::NotRun(format!("`{command}` found no tests"))
        } else {
            Verdict::Passed(format!("`{command}`"))
        };
    }
    let first_line = output.lines().map(str::trim).find(|line| !line.is_empty());
    if !exited {
        // Refused by policy, not started, or past its time.
        return Verdict::NotRun(format!(
            "`{command}` did not run to its end: {}",
            clip(first_line.unwrap_or("no reason given"), 300)
        ));
    }
    let unusable = [
        (
            code == 126 || code == 127,
            "the program could not be started",
        ),
        (
            code == 5 && command.contains("python3"),
            "it found no tests",
        ),
        (
            output.contains("No module named pytest"),
            "pytest is not installed",
        ),
        (
            output.contains("could not execute process")
                && output.contains("No such file or directory"),
            "a program it needs is not installed",
        ),
        (
            output.contains("could not execute process")
                || output.contains("Operation not permitted"),
            "the sandbox did not let it work",
        ),
        (
            output.contains("Could not resolve host")
                || output.contains("failed to download")
                || output.contains("failed to get `")
                || output.contains("Unable to update registry"),
            "it needs packages from the network",
        ),
    ];
    if let Some((_, why)) = unusable.iter().find(|(applies, _)| *applies) {
        return Verdict::NotRun(format!("`{command}`: {why}"));
    }
    Verdict::Failed(format!(
        "`{command}` exited with {code}:\n{}",
        report(output)
    ))
}

fn clip(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_string(),
    }
}

/// The failing run's end, where the test runners put their summary, within [`MAX_REPORT_CHARS`].
fn report(output: &str) -> String {
    let total = output.chars().count();
    if total <= MAX_REPORT_CHARS {
        return output.trim().to_string();
    }
    let tail: String = output.chars().skip(total - MAX_REPORT_CHARS).collect();
    let tail = tail
        .split_once('\n')
        .map_or(tail.as_str(), |(_, rest)| rest);
    format!("[the first part of the output was cut]\n{}", tail.trim())
}

/// Store what the check found, passed or not, where a client and an audit can read it.
fn tell(session_id: &str, plan: &Plan, verdict: &Verdict) {
    let Some(conduit) = lock_recover(sessions(), "completion_tests.sessions")
        .get(session_id)
        .and_then(|session| session.watched.conduit.upgrade())
    else {
        return;
    };
    let (status, detail) = match verdict {
        Verdict::Passed(what) => ("passed", what),
        Verdict::Failed(what) => ("failed", what),
        Verdict::NotRun(what) => ("not_run", what),
    };
    let commands = plan.as_ref().map(|commands| commands.join("; "));
    conduit.emit(|seq| ProtocolEvent::OrchestrationObservationRecorded {
        session_id: session_id.to_string(),
        seq,
        created_at: now_iso(),
        observation: OrchestrationObservation {
            id: format!("completion-tests-{seq}"),
            kind: "completion_tests".to_string(),
            subject: session_id.to_string(),
            summary: format!("tests {status}: {}", clip(detail, 300)),
            fields: HashMap::from([
                ("status".to_string(), status.to_string()),
                ("commands".to_string(), commands.unwrap_or_default()),
            ]),
            created_at: now_iso(),
        },
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edited(root: &Path, files: &[&str]) -> BTreeSet<PathBuf> {
        files
            .iter()
            .map(|file| {
                let path = root.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, "x").unwrap();
                path
            })
            .collect()
    }

    fn workspace() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        (dir, root)
    }

    #[test]
    fn the_nearest_package_is_tested_and_not_the_whole_workspace() {
        let (_dir, root) = workspace();
        let files = edited(
            &root,
            &["crates/a/src/lib.rs", "web/src/x.ts", "svc/pkg/m.go"],
        );
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers=[\"crates/a\"]",
        )
        .unwrap();
        std::fs::write(root.join("crates/a/Cargo.toml"), "[package]\nname=\"a\"").unwrap();
        std::fs::write(
            root.join("web/package.json"),
            r#"{"scripts":{"test":"vitest run"}}"#,
        )
        .unwrap();
        std::fs::write(root.join("svc/go.mod"), "module svc").unwrap();
        assert_eq!(
            plan(&root, &files).unwrap(),
            [
                "cargo test --manifest-path crates/a/Cargo.toml",
                "go -C svc test ./pkg",
                "npm --prefix web test"
            ]
        );
    }

    #[test]
    fn a_package_without_tests_or_with_an_unsafe_name_is_not_run() {
        let (_dir, root) = workspace();
        let files = edited(&root, &["web/x.js"]);
        std::fs::write(root.join("web/package.json"), "{}").unwrap();
        assert!(plan(&root, &files).unwrap_err().contains("no test script"));

        let (_dir, root) = workspace();
        let files = edited(&root, &["a; rm b/x.py"]);
        std::fs::write(root.join("a; rm b/setup.py"), "").unwrap();
        assert!(plan(&root, &files).unwrap_err().contains("cannot be used"));

        let (_dir, root) = workspace();
        let files = edited(&root, &["loose.py"]);
        assert!(plan(&root, &files).unwrap_err().contains("no test setup"));
    }

    #[test]
    fn a_project_that_names_only_unittest_is_tested_with_unittest() {
        let (_guard, root) = workspace();
        std::fs::create_dir_all(root.join("tests")).unwrap();
        std::fs::write(root.join("app.py"), "x = 1\n").unwrap();
        std::fs::write(root.join("pyproject.toml"), "[project]\nname = \"a\"\n").unwrap();
        let command = || test_command(&root, &root.join("app.py"));
        assert_eq!(command().unwrap(), "python3 -m pytest -q .");
        std::fs::write(
            root.join("tox.ini"),
            "commands = python -m unittest discover tests\n",
        )
        .unwrap();
        assert_eq!(command().unwrap(), "python3 -m unittest discover tests");
        std::fs::write(root.join("makefile"), "test:\n\tpytest\n").unwrap();
        assert_eq!(command().unwrap(), "python3 -m pytest -q .");
    }

    #[test]
    fn only_a_clean_exit_is_a_pass() {
        let ok = "running 1 test\ntest result: ok. 1 passed; 0 failed";
        assert!(matches!(
            read_result("cargo test", ok, false),
            Verdict::Passed(_)
        ));
        let failed = "[exit 101]\ntest result: FAILED. 0 passed; 1 failed";
        assert!(matches!(
            read_result("cargo test", failed, true),
            Verdict::Failed(_)
        ));
        for (command, output) in [
            ("cargo test", "Permission denied: approval is required"),
            ("cargo test", "Command timed out after 1000ms: cargo test"),
            ("cargo test", "[exit 127]\nsh: cargo: not found"),
            ("python3 -m pytest -q .", "[exit 1]\nNo module named pytest"),
            ("python3 -m pytest -q .", "[exit 5]\nno tests ran in 0.01s"),
            (
                "python3 -m unittest discover tests",
                "[exit 5]\nNO TESTS RAN",
            ),
        ] {
            assert!(
                matches!(read_result(command, output, true), Verdict::NotRun(_)),
                "{output}"
            );
        }
    }

    #[test]
    fn a_failure_goes_back_once_and_is_never_called_passed() {
        let failed = Verdict::Failed("`cargo test` exited with 101".to_string());
        let (first, text) = answer_for(&failed, false);
        assert_eq!(first, 2);
        assert!(text.contains("exited with 101"));
        let (second, text) = answer_for(&failed, true);
        assert_eq!(second, 1);
        assert!(text.contains("FAILED"));
        let (not_run, text) = answer_for(&Verdict::NotRun("no cargo".to_string()), false);
        assert_eq!(not_run, 1);
        assert!(text.contains("NOT RUN: no cargo"));
        assert_eq!(answer_for(&Verdict::Passed(String::new()), false).0, 0);
    }

    #[test]
    fn a_verdict_holds_only_for_the_content_it_was_reached_with() {
        let (_dir, root) = workspace();
        let files = edited(&root, &["a.rs"]);
        let commands: Plan = Ok(vec!["cargo test".to_string()]);
        let before = state_of(&files, &commands);
        assert_eq!(state_of(&files, &commands), before);
        std::fs::write(root.join("a.rs"), "y").unwrap();
        assert_ne!(state_of(&files, &commands), before);
    }

    #[test]
    fn the_gate_joins_the_users_stop_hooks() {
        let theirs = serde_json::json!({"Stop": [{"command": "mine.sh"}], "PreCommit": []});
        let hooks = with_stop_gate(Some(theirs)).unwrap();
        assert_eq!(hooks["Stop"][0]["command"], "mine.sh");
        assert_eq!(hooks["Stop"][1]["command"], STOP_GATE);
        assert_eq!(
            with_stop_gate(None).unwrap()["Stop"][0]["command"],
            STOP_GATE
        );
    }

    #[test]
    fn a_long_failure_keeps_its_end() {
        let output = format!("{}\ntest result: FAILED", "noise line\n".repeat(2_000));
        let text = report(&output);
        assert!(text.chars().count() < MAX_REPORT_CHARS + 100);
        assert!(text.ends_with("test result: FAILED"));
    }

    #[tokio::test]
    async fn a_session_the_gate_does_not_watch_ends_freely() {
        let output = answer_stop(br#"{"session_id":"completion-unknown"}"#).await;
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
    }
}
