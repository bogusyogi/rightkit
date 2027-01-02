//! `right-ctl qa open|do|restart|second|close`: one agent session on an app's private dev entry point
//! (docs/design/SUITE-QA-ARCHITECTURE.md section 6). It is eyes and hands: it starts the dev app,
//! passes orders to it and closes it. It judges nothing, and it reads no result as pass or fail.
//!
//! A session has its own suite folder and a dev entry that works on a folder of its own; any other is refused before it is
//! started. Started with [`RESTORE_FLAG`] the dev app says which cleanup applies, so that a session an earlier version
//! opened on the owner's data can still be closed and restored. A restart is
//! asked for with [`RESTART_FLAG`] before the app is stopped, then [`AGAIN_FLAG`] starts it on the
//! same session data. [`SECOND_FLAG`] starts it once more beside the running one, which is the start a
//! single-instance app hands over and ends.
use rightkit_agent_tools::ToolError;
use rightkit_child_process::{
    AdoptedIdentity, CloseRequest, NoWindow, OwnedChild, OwnedCommand, StartToken,
};
use rightkit_daemon::{read_live_record, stop_identity, Client, ServiceError, StopOptions, Suite};
use rightkit_fs::private::write_private_text;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const TOKEN_ENV: &str = "RIGHTKIT_QA_CONTROL_TOKEN_FILE";
const TOKEN_PARAM: &str = "rkAuth";
const TESTER: &str = "right-qa";
/// What a dev entry on a folder of its own answers to [`RESTORE_FLAG`] (`rightkit_qa_host::isolated::RESTORE_ANSWER`).
/// Only such an entry has this text in its program, so it is known before the program is ever started.
const ISOLATED_ANSWER: &str = r#"{"mode":"isolated","restore_required":false,"pending":false}"#;
const SESSION_FLAG: &str = "--qa-session";
const RESTORE_FLAG: &str = "--qa-restore";
const RESTART_FLAG: &str = "--qa-restart";
const AGAIN_FLAG: &str = "--qa-session-again";
const SECOND_FLAG: &str = "--qa-session-second";
/// How long a second start may take to hand over to the running app and end.
const SECOND_WAIT: Duration = Duration::from_secs(30);
const RESTART_WAIT: Duration = Duration::from_secs(20);
const OPEN_WAIT: Duration = Duration::from_secs(120);
const ORDER_WAIT: Duration = Duration::from_secs(60);
const READY_WAIT: Duration = Duration::from_secs(20);
/// How long an app may take to say that no restore is pending, before a session is opened.
const ASK_WAIT: Duration = Duration::from_secs(20);
const STOP_GRACE: Duration = Duration::from_secs(10);
/// How long what the app started may live after it. A WebView2 browser took 30 s to close on a loaded
/// computer (18 s for its main process); the wait ends as soon as nothing is left.
const HELPER_GRACE: Duration = Duration::from_secs(60);
/// Each further wait for an app that did not quit when asked, or has no window to ask.
const FORCE_GRACE: Duration = Duration::from_secs(2);

/// Orders the app applies under its input lease; each needs the lease epoch and the next sequence.
const INPUT_ORDERS: &[&str] = &[
    "click",
    "move",
    "drag",
    "pointer",
    "wheel",
    "key",
    "type",
    "native_input",
];

#[derive(Serialize, Deserialize)]
struct Session {
    pid: NonZeroU32,
    started: (u64, u64),
    exe: PathBuf,
    token: String,
    /// The SHA-256 the session's program was opened with. Empty in the record of an earlier version.
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    visible: bool,
    /// The processes the app had started when it was last stopped. None may outlive the session.
    #[serde(default)]
    helpers: Vec<Helper>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Helper {
    pid: NonZeroU32,
    started: (u64, u64),
    exe: Option<PathBuf>,
}

impl Helper {
    fn is_gone(&self) -> bool {
        let (major, minor) = self.started;
        AdoptedIdentity::from_recorded(self.pid, StartToken { major, minor }, None)
            .confirmed_gone()
            .unwrap_or(false)
    }

    fn name(&self) -> String {
        let file = self.exe.as_deref().and_then(Path::file_name);
        let file = file.map_or("unnamed".into(), |name| name.to_string_lossy());
        format!("{file} ({})", self.pid)
    }
}

struct Request {
    app: String,
    exe: Option<PathBuf>,
    sha256: Option<String>,
    visible: bool,
}

fn bad(message: impl Into<String>) -> ToolError {
    ToolError::new(rightkit_agent_tools::ERR_INVALID_ARGS, message.into())
}

fn failed(message: impl Into<String>) -> ToolError {
    ToolError::new("qa_session", message.into())
}

fn request(args: &[String]) -> Result<Request, ToolError> {
    let mut app = None;
    let mut exe = None;
    let mut sha256 = None;
    let mut visible = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let mut value = || {
            rest.next()
                .ok_or_else(|| bad(format!("{arg} needs a value")))
        };
        match arg.as_str() {
            "--app" => app = Some(value()?.clone()),
            "--exe" => exe = Some(PathBuf::from(value()?)),
            "--sha256" => sha256 = Some(value()?.clone()),
            "--visible" => visible = true,
            other => return Err(bad(format!("unknown option {other}"))),
        }
    }
    let app = app.ok_or_else(|| bad("--app <name> is required"))?;
    if app.is_empty()
        || !app
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(bad(
            "--app is the app's lowercase control name, such as heardright",
        ));
    }
    Ok(Request {
        app,
        exe,
        sha256,
        visible,
    })
}

fn door(app: &str) -> String {
    format!("control-{app}-owner")
}

fn session_dir(suite: &Suite, app: &str) -> Result<PathBuf, ToolError> {
    suite
        .private_service_subdir(&door(app), "session")
        .map_err(|e| failed(format!("cannot make the session folder: {e}")))
}

fn read_session(dir: &Path) -> Result<Option<Session>, ToolError> {
    match std::fs::read_to_string(dir.join("session.json")) {
        Ok(text) => serde_json::from_str(&text)
            .map(Some)
            .map_err(|e| failed(format!("the session record is unreadable: {e}"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(failed(format!("cannot read the session record: {e}"))),
    }
}

impl Session {
    fn process(&self) -> AdoptedIdentity {
        let (major, minor) = self.started;
        AdoptedIdentity::from_recorded(self.pid, StartToken { major, minor }, None)
    }

    /// Is the app's door open, and is it the process this session started?
    fn door_is_open(&self, suite: &Suite, app: &str) -> bool {
        read_live_record(suite, &door(app)).is_some_and(|record| record.pid == self.pid.get())
    }

    /// Records the processes the app has now, before it is stopped: afterwards nothing leads to them.
    fn note_helpers(&mut self, dir: &Path) -> Result<(), ToolError> {
        let found = self
            .process()
            .descendants()
            .map_err(|e| failed(format!("cannot list the dev app's processes: {e}")))?;
        for process in found {
            let (Some(pid), started) = (NonZeroU32::new(process.pid()), process.start_token())
            else {
                continue;
            };
            let helper = Helper {
                pid,
                started: (started.major, started.minor),
                exe: process.exe().map(Path::to_path_buf),
            };
            // The same process keeps its pid and start time across `exec`; only its path changes.
            match self
                .helpers
                .iter_mut()
                .find(|known| known.pid == helper.pid && known.started == helper.started)
            {
                Some(known) => known.exe = helper.exe.or(known.exe.take()),
                None => self.helpers.push(helper),
            }
        }
        self.record(dir)
    }

    fn record(&self, dir: &Path) -> Result<(), ToolError> {
        let text = serde_json::to_string(self).map_err(|e| failed(e.to_string()))?;
        write_private_text(&dir.join("session.json"), &text)
            .map_err(|e| failed(format!("cannot record the session: {e}")))
    }

    /// The helpers still alive after `grace`.
    fn left_over(&self, grace: Duration) -> Vec<String> {
        let deadline = Instant::now() + grace;
        loop {
            let alive: Vec<String> = self
                .helpers
                .iter()
                .filter(|helper| !helper.is_gone())
                .map(Helper::name)
                .collect();
            if alive.is_empty() || Instant::now() >= deadline {
                return alive;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Stops the dev app whether or not its door ever opened.
    fn stop(&self) -> Result<(), ToolError> {
        let process = self.process();
        let gone = || process.confirmed_gone().unwrap_or(false);
        let options = StopOptions::new(FORCE_GRACE).expected_exe(&self.exe);
        if gone() {
            return Ok(());
        }
        // The app is asked at once: a wait before the request is time lost at every restart and close.
        let ask = || {
            if matches!(process.request_close()?, CloseRequest::Requested { .. }) {
                process.wait_confirmed_gone(STOP_GRACE)?;
            }
            Ok(())
        };
        stop_identity(&process, &options, ask, gone)
            .map(drop)
            .map_err(|e| failed(format!("the dev app did not stop: {e}")))
    }
}

/// Is `exe` still the file with digest `sha256`? Asked before every start of it, for it is all that says which program runs.
fn is_file_with(exe: &Path, sha256: &str) -> Result<(), ToolError> {
    let found = rightkit_fs::digest::sha256_file(exe)
        .map_err(|e| failed(format!("cannot read {}: {e}", exe.display())))?;
    if sha256.is_empty() || found != sha256 {
        return Err(bad(
            "the dev entry is not the file this session was given, so it was not started",
        ));
    }
    Ok(())
}

/// Refuses a session that could reach the owner's data, before anything is started or written: one in the user's own
/// suite folder, one of a program the caller did not name by digest, and one of a dev entry that would work on a copy of
/// that data (Adrian, 2 January 2027). The text in the program is no proof by itself: the caller vouches for the file.
fn refuse_owner_data(suite: &Suite, exe: &Path, sha256: &str) -> Result<(), ToolError> {
    if private_suite(suite)?.is_none() {
        return Err(bad(
            "a session needs its own folder: name it with `right-ctl --suite-root <absolute folder>`",
        ));
    }
    is_file_with(exe, sha256)?;
    let program =
        std::fs::read(exe).map_err(|e| failed(format!("cannot read {}: {e}", exe.display())))?;
    let answer = ISOLATED_ANSWER.as_bytes();
    if !program.windows(answer.len()).any(|part| part == answer) {
        return Err(bad(
            "this dev entry has no folder of its own, so it would open the owner's data; QA may not read that",
        ));
    }
    Ok(())
}

/// How long a held session lock is waited for. A command holds it far longer; a lock gone within this is the copy of the
/// descriptor that a child forked by this process has until it execs.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// One `open`, `restart`, `second` or `close` at a time for an app.
fn alone(dir: &Path) -> Result<std::fs::File, ToolError> {
    let file = std::fs::File::create(dir.join("lock"))
        .map_err(|e| failed(format!("cannot open the session lock: {e}")))?;
    let until = Instant::now() + LOCK_WAIT;
    while file.try_lock().is_err() {
        if Instant::now() >= until {
            return Err(failed(
                "another qa open, restart, second or close is running for this app",
            ));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(file)
}

fn mint() -> Result<String, ToolError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| failed(format!("no random source: {e}")))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn order(
    client: &Client,
    token: &str,
    method: &str,
    mut params: Value,
) -> Result<Value, ToolError> {
    if params.is_null() {
        params = json!({});
    }
    let map = params
        .as_object_mut()
        .ok_or_else(|| bad(format!("the params of {method} must be an object")))?;
    map.insert(TOKEN_PARAM.into(), json!(token));
    client.call(method, params).map_err(|e| told(method, &e))
}

/// An error of the door as this command answers it, with the door's own code: a tester shows the code alone.
fn told(what: &str, e: &ServiceError) -> ToolError {
    ToolError {
        retryable: e.retryable,
        ..ToolError::new(e.code.clone(), format!("{what}: {e}"))
    }
}

fn connect(suite: &Suite, app: &str) -> Result<Client, ToolError> {
    Client::connect_with(suite, &door(app), TESTER, Some(ORDER_WAIT))
        .map_err(|e| told("cannot reach the dev app", &e))
}

fn log_tail(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().rev().take(6).collect();
    lines.into_iter().rev().collect::<Vec<_>>().join(" | ")
}

/// The log of everything the dev app prints. A restart adds to it, so it covers the whole session.
fn open_log(path: &Path, flag: &str) -> std::io::Result<std::fs::File> {
    if flag != SESSION_FLAG {
        return std::fs::File::options()
            .create(true)
            .append(true)
            .open(path);
    }
    std::fs::File::create(path)
}

/// The suite folder of a private session: the one named with `--suite-root`, `None` when it is the user's own.
fn private_suite(suite: &Suite) -> Result<Option<&Path>, ToolError> {
    let users = Suite::resolve().map_err(|e| failed(format!("no suite folder: {e}")))?;
    Ok((suite.root() != users.root()).then(|| suite.root()))
}

/// Starts the dev app detached and with no handle of ours but its log, which takes both its outputs. On Windows a plain spawn
/// also hands down this program's own output pipe, so a caller that captures the output of
/// `qa open` would wait until the dev app ends.
fn start_app(
    exe: &Path,
    flag: &str,
    token_file: &Path,
    own_suite: Option<&Path>,
    log: std::fs::File,
) -> std::io::Result<OwnedChild> {
    let printed = log.try_clone()?;
    let mut command = Command::new(exe);
    command
        .arg(flag)
        .env(TOKEN_ENV, token_file)
        .stdin(Stdio::null());
    if let Some(root) = own_suite {
        command.env("RIGHTKIT_SUITE_ROOT", root);
    }
    #[cfg(not(windows))]
    {
        command.stdout(printed).stderr(log);
        OwnedCommand::from_command(command).spawn_uncontained_detached()
    }
    #[cfg(windows)]
    {
        let mut owned = OwnedCommand::from_command(command);
        owned
            .windows_spawn_config(rightkit_child_process::WindowsSpawnConfig {
                stdin: rightkit_child_process::WindowsStdio::Null,
                stdout: rightkit_child_process::WindowsStdio::Handle(printed.into()),
                stderr: rightkit_child_process::WindowsStdio::Handle(log.into()),
                ..Default::default()
            })
            .inherit_handles_only([]);
        owned.spawn_uncontained_detached()
    }
}

fn open(suite: &Suite, req: &Request) -> Result<Value, ToolError> {
    let exe = req
        .exe
        .as_deref()
        .ok_or_else(|| bad("open needs --exe <absolute path of the dev app's executable>"))?;
    if !exe.is_absolute() || !exe.is_file() {
        return Err(bad(format!(
            "no executable at the absolute path {}",
            exe.display()
        )));
    }
    let sha256 = req.sha256.as_deref().ok_or_else(|| {
        bad("open needs --sha256 <digest of the dev app's executable>, as Gate stored it")
    })?;
    refuse_owner_data(suite, exe, sha256)?;
    let dir = session_dir(suite, &req.app)?;
    let _alone = alone(&dir)?;
    if read_session(&dir)?.is_some() {
        return Err(failed(format!(
            "a session for {} is already recorded; run `right-ctl qa close --app {}` first",
            req.app, req.app
        )));
    }
    launch(
        suite,
        &req.app,
        &dir,
        (exe, sha256),
        req.visible,
        SESSION_FLAG,
        Vec::new(),
    )
}

/// Writes the one-time launch file `name` that admits the next start of the dev app. Returns its token and path.
fn write_launch(
    dir: &Path,
    name: &str,
    visible: bool,
    own_suite: Option<&Path>,
) -> Result<(String, PathBuf), ToolError> {
    let token = mint()?;
    let file = dir.join(name);
    let hidden = u8::from(!visible);
    let tester = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_err(|e| failed(format!("cannot name this program: {e}")))?;
    let suite_line =
        own_suite.map_or_else(String::new, |root| format!("suite={}\n", root.display()));
    let launch = format!(
        "{token}\nhidden={hidden}\nmute=1\ntester={}\n{suite_line}",
        tester.display()
    );
    write_private_text(&file, &launch)
        .map_err(|e| failed(format!("cannot write the launch token: {e}")))?;
    Ok((token, file))
}

/// Starts the dev app with `flag`, records it as the session's app and waits for its door. `helpers` are those of the
/// session's earlier app.
fn launch(
    suite: &Suite,
    app: &str,
    dir: &Path,
    (exe, sha256): (&Path, &str),
    visible: bool,
    flag: &str,
    helpers: Vec<Helper>,
) -> Result<Value, ToolError> {
    refuse_owner_data(suite, exe, sha256)?;
    let own_suite = private_suite(suite)?;
    let (token, token_file) = write_launch(dir, "launch.token", visible, own_suite)?;
    let log = dir.join("app.log");
    let sink = open_log(&log, flag).map_err(|e| failed(format!("cannot open the log: {e}")))?;
    let mut child = start_app(exe, flag, &token_file, own_suite, sink)
        .map_err(|e| failed(format!("cannot start {}: {e}", exe.display())))?;
    let started = NonZeroU32::new(child.id())
        .and_then(|pid| AdoptedIdentity::capture(pid).ok().flatten())
        .map(|process| process.start_token());
    let (Some(pid), Some(started)) = (NonZeroU32::new(child.id()), started) else {
        let _ = child.terminate_tree();
        return Err(failed("cannot identify the started dev app"));
    };
    let session = Session {
        pid,
        started: (started.major, started.minor),
        exe: exe.to_path_buf(),
        token,
        sha256: sha256.to_string(),
        visible,
        helpers,
    };
    if let Err(e) = session.record(dir) {
        let _ = child.terminate_tree();
        return Err(e);
    }
    let deadline = Instant::now() + OPEN_WAIT;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            let _ = std::fs::remove_file(&token_file);
            // An app the system kills at its start, such as one macOS refuses for its signature, could not restore either, and
            // its session could never be closed. Only then is it asked here: the question ends a restart that a session of
            // another suite folder waits for.
            if flag == SESSION_FLAG
                && killed(status)
                && matches!(ask_restore(suite, exe, Some(ASK_WAIT)), Ok((_, None, _)))
            {
                clear_session(dir)?;
                return Err(failed(format!(
                    "the dev app cannot run: it ended with {status} and gave no answer to {RESTORE_FLAG}; no session is recorded"
                )));
            }
            let restore = "run `right-ctl qa close` to restore and clear the session";
            return Err(failed(format!(
                "the dev app exited with {status} before its door opened ({}); {restore}",
                log_tail(&log)
            )));
        }
        if session.door_is_open(suite, app) {
            let health =
                connect(suite, app).and_then(|c| order(&c, &session.token, "health", Value::Null));
            if let Ok(health) = health {
                return Ok(
                    json!({"open": true, "pid": session.pid, "hidden": !visible, "log": log, "health": health}),
                );
            }
        }
        if Instant::now() >= deadline {
            return Err(failed(format!(
                "the dev app's door did not open in {} s ({}); run `right-ctl qa close`",
                OPEN_WAIT.as_secs(),
                log_tail(&log)
            )));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Runs `[{"method","params"}]` in order on one connection and stops at the first failure.
fn drive(suite: &Suite, req: &Request, steps: &[Value]) -> Result<Value, ToolError> {
    let dir = session_dir(suite, &req.app)?;
    let session =
        read_session(&dir)?.ok_or_else(|| ToolError::new("qa_no_session", "no session is open"))?;
    if !session.door_is_open(suite, &req.app) {
        return Err(if session.process().confirmed_gone().unwrap_or(false) {
            ToolError::new("qa_app_ended", "the dev app of this session has ended")
        } else {
            ToolError::new(
                "qa_door_closed",
                "the dev app of this session runs, but its door is closed",
            )
        });
    }
    let client = connect(suite, &req.app)?;
    let call = |method: &str, params: Value| order(&client, &session.token, method, params);
    let method_of = |step: &Value| step["method"].as_str().unwrap_or_default().to_string();
    let needs_lease = steps
        .iter()
        .any(|step| INPUT_ORDERS.contains(&method_of(step).as_str()));
    let mut lease = None;
    if needs_lease {
        let grant = call("lease_acquire", Value::Null)?;
        let number = |key: &str| {
            grant[key]
                .as_u64()
                .ok_or_else(|| failed(format!("the lease reply has no {key}")))
        };
        lease = Some((number("leaseEpoch")?, number("nextInputSequence")?));
    }
    let mut results = Vec::new();
    for step in steps {
        let method = method_of(step);
        let mut params = match &step["params"] {
            Value::Null => json!({}),
            given => given.clone(),
        };
        if INPUT_ORDERS.contains(&method.as_str()) {
            if let (Some((epoch, next)), Some(map)) = (lease.as_mut(), params.as_object_mut()) {
                map.insert("leaseEpoch".into(), json!(*epoch));
                map.insert("inputSequence".into(), json!(*next));
                *next += 1;
            }
        }
        let started = Instant::now();
        let mut outcome = call(&method, params.clone());
        // An input order is never sent twice: its sequence number may already be used.
        while !INPUT_ORDERS.contains(&method.as_str())
            && started.elapsed() < READY_WAIT
            && matches!(&outcome, Err(e) if e.retryable)
        {
            std::thread::sleep(Duration::from_millis(200));
            outcome = call(&method, params.clone());
        }
        match outcome {
            Ok(result) => results.push(json!({"ok": true, "result": result})),
            Err(e) => {
                results.push(json!({"ok": false, "error": e.to_value()}));
                break;
            }
        }
    }
    if let Some((epoch, _)) = lease {
        let _ = call("lease_release", json!({"leaseEpoch": epoch}));
    }
    Ok(json!(results))
}

/// Whether an answer of `qa do` holds a step that failed. Every step is printed either way.
pub fn a_step_failed(answer: &Value) -> bool {
    answer
        .as_array()
        .is_some_and(|steps| steps.iter().any(|step| step["ok"] == json!(false)))
}

/// Quits the dev app and starts it again on the data the session has now. The app's restore guard
/// is told first, so it waits for the new start; if that never comes, the guard restores the data.
fn restart(suite: &Suite, req: &Request) -> Result<Value, ToolError> {
    let dir = session_dir(suite, &req.app)?;
    let _alone = alone(&dir)?;
    let mut session = read_session(&dir)?.ok_or_else(|| failed("no session is open"))?;
    refuse_owner_data(suite, &session.exe, &session.sha256)?;
    let answer = rightkit_child_process::run(
        &session.exe,
        [RESTART_FLAG],
        &rightkit_child_process::RunOptions::new(RESTART_WAIT),
    )
    .map_err(|e| failed(format!("cannot ask for the restart: {e}")))?;
    let report: Value =
        last_json(&String::from_utf8_lossy(&answer.stdout.bytes)).unwrap_or(Value::Null);
    if !answer.status.success() || report["restart"] != json!(true) {
        return Err(failed(format!(
            "the dev app did not accept a restart, so it was not stopped: {report}"
        )));
    }
    session.note_helpers(&dir)?;
    session.stop()?;
    launch(
        suite,
        &req.app,
        &dir,
        (&session.exe, &session.sha256),
        session.visible,
        AGAIN_FLAG,
        session.helpers,
    )
}

/// Starts the app a second time while the session's app runs, and answers how that start ended. The session stays as it
/// is. A start that has not ended in time is stopped: it would be a second app on the session's data.
fn second(suite: &Suite, req: &Request) -> Result<Value, ToolError> {
    let dir = session_dir(suite, &req.app)?;
    let _alone = alone(&dir)?;
    let session = read_session(&dir)?.ok_or_else(|| failed("no session is open"))?;
    if session.process().confirmed_gone().unwrap_or(true) {
        return Err(failed(
            "the session's app does not run, so a second start would be its first",
        ));
    }
    refuse_owner_data(suite, &session.exe, &session.sha256)?;
    let own_suite = private_suite(suite)?;
    let (_, token_file) = write_launch(&dir, "second.token", session.visible, own_suite)?;
    let log = open_log(&dir.join("app.log"), SECOND_FLAG)
        .map_err(|e| failed(format!("cannot open the log: {e}")))?;
    let started = start_app(&session.exe, SECOND_FLAG, &token_file, own_suite, log);
    let ended = started
        .map_err(|e| failed(format!("cannot start {}: {e}", session.exe.display())))
        .and_then(|mut child| ended_in(&mut child, SECOND_WAIT));
    // The app takes the file at its admission; one that never got there leaves it.
    let _ = std::fs::remove_file(&token_file);
    let status = ended?;
    let first_runs = !session.process().confirmed_gone().unwrap_or(true);
    Ok(json!({"second": {"code": status.code()}, "pid": session.pid, "running": first_runs}))
}

fn ended_in(child: &mut OwnedChild, wait: Duration) -> Result<std::process::ExitStatus, ToolError> {
    let until = Instant::now() + wait;
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|e| failed(format!("cannot watch the second start: {e}")))?
        {
            return Ok(status);
        }
        if Instant::now() >= until {
            let stopped = child.terminate_tree();
            return Err(failed(format!(
                "the second start did not end in {} s, so it was stopped ({})",
                wait.as_secs(),
                stopped.map_or_else(|e| e.to_string(), |_| "it is gone".to_string())
            )));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether the system ended the app: a signal, or on Windows an error status, which reads as a negative code.
fn killed(status: std::process::ExitStatus) -> bool {
    status.code().is_none_or(|code| code < 0)
}

fn clear_session(dir: &Path) -> Result<(), ToolError> {
    for name in ["session.json", "launch.token", "second.token"] {
        match std::fs::remove_file(dir.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(failed(format!("cannot clear {name}: {e}"))),
        }
    }
    Ok(())
}

fn last_json(text: &str) -> Option<Value> {
    text.lines()
        .rev()
        .find_map(|line| serde_json::from_str(line).ok())
}

// An isolated tester has no snapshot. Its caller must still prove the owner's
// roots did not change. A true boolean alone cannot discharge either policy.
fn terminal_cleanup(report: &Value) -> bool {
    report["pending"] == json!(false)
        && match report["mode"].as_str() {
            Some("snapshot") => {
                report["restore_required"] == json!(true) && report["verified"] == json!(true)
            }
            Some("isolated") => {
                report["restore_required"] == json!(false) && report.get("verified").is_none()
            }
            _ => false,
        }
}

/// What the dev app says of its last session: how it ended, its report and its error output. It changes no data itself: a restore
/// that is pending belongs to the app's guard, which this waits for: at most `limit`, or a session of another suite folder
/// would keep it waiting for ever.
fn ask_restore(
    suite: &Suite,
    exe: &Path,
    limit: Option<Duration>,
) -> Result<(std::process::ExitStatus, Option<Value>, String), ToolError> {
    let cannot_ask =
        |e: std::io::Error| failed(format!("cannot ask the dev app for its restore: {e}"));
    let mut restore = Command::new(exe);
    // A value left in the caller's shell must not make a shared session answer as an isolated one.
    restore.env_remove("RIGHTKIT_SUITE_ROOT");
    if let Some(root) = private_suite(suite)? {
        restore.env("RIGHTKIT_SUITE_ROOT", root);
    }
    let mut asked = restore
        .arg(RESTORE_FLAG)
        .env_remove(TOKEN_ENV)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .no_window()
        .spawn()
        .map_err(cannot_ask)?;
    if let Some(limit) = limit {
        let deadline = Instant::now() + limit;
        while asked.try_wait().map_err(cannot_ask)?.is_none() {
            if Instant::now() >= deadline {
                let _ = asked.kill();
                let _ = asked.wait();
                return Err(failed(format!(
                    "the dev app did not answer {RESTORE_FLAG} in {} s; another session of it may be open",
                    limit.as_secs()
                )));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let output = asked.wait_with_output().map_err(cannot_ask)?;
    let report = last_json(&String::from_utf8_lossy(&output.stdout));
    let printed = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Ok((output.status, report, printed))
}

fn close(suite: &Suite, req: &Request) -> Result<Value, ToolError> {
    let dir = session_dir(suite, &req.app)?;
    let _alone = alone(&dir)?;
    let mut session = read_session(&dir)?.ok_or_else(|| failed("no session is open"))?;
    // A failure to list them must not keep the app running and its data away; it is reported after the restore.
    let listed = session.note_helpers(&dir);
    session.stop()?;
    // An earlier version's session has no digest: its data is still to be put back, and only its program can do that.
    if !session.sha256.is_empty() {
        if let Err(changed) = is_file_with(&session.exe, &session.sha256) {
            // The app is stopped and worked on its own folder, so nothing is left to restore.
            clear_session(&dir)?;
            return Err(changed);
        }
    }
    let (status, report, printed) = ask_restore(suite, &session.exe, None)?;
    let report = report.unwrap_or_else(|| json!({"verified": false, "error": printed}));
    if !status.success() || !terminal_cleanup(&report) {
        let why = report["error"].as_str().unwrap_or("it gave no reason");
        return Err(failed(format!(
            "the session has no verified snapshot or terminal isolation declaration ({status}): {why}"
        )));
    }
    // Asked only now: the app's own restore guard is one of its processes and ends with the restore.
    listed?;
    let alive = session.left_over(HELPER_GRACE);
    if !alive.is_empty() {
        return Err(failed(format!(
            "the restore is verified, but processes the dev app started are still running: {}; end them, then close again",
            alive.join(", ")
        )));
    }
    clear_session(&dir)?;
    Ok(
        json!({"closed": true, "helpers_stopped": true, "helpers": session.helpers.len(), "log": dir.join("app.log"), "restore": report}),
    )
}

pub fn run(
    suite: &Suite,
    args: &[String],
    steps: impl FnOnce() -> Option<Value>,
) -> Result<Value, ToolError> {
    let (verb, rest) = args
        .split_first()
        .ok_or_else(|| bad("qa needs open, do, restart, second or close"))?;
    let req = request(rest)?;
    match verb.as_str() {
        "open" => open(suite, &req),
        "restart" => restart(suite, &req),
        "second" => second(suite, &req),
        "close" => close(suite, &req),
        "do" => match steps() {
            Some(Value::Array(steps)) => drive(suite, &req, &steps),
            _ => Err(bad("qa do reads a JSON array of {method, params} on stdin")),
        },
        other => Err(bad(format!(
            "unknown qa verb {other}; use open, do, restart, second or close"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn only_terminal_cleanup_answers_can_release_a_session() {
        let snapshot =
            json!({"mode":"snapshot","restore_required":true,"pending":false,"verified":true});
        let isolated = json!({"mode":"isolated","restore_required":false,"pending":false});
        assert!(terminal_cleanup(&isolated));
        assert!(terminal_cleanup(&snapshot));
        for mut report in [isolated, snapshot] {
            report["pending"] = json!(true);
            assert!(!terminal_cleanup(&report));
            report["pending"] = json!(false);
            report["mode"] = json!("unknown");
            assert!(!terminal_cleanup(&report));
        }
        assert!(!terminal_cleanup(&json!({"verified":true})));
        assert!(!terminal_cleanup(
            &json!({"mode":"isolated","restore_required":false,"pending":false,"verified":true})
        ));
    }

    #[test]
    fn options_are_checked_before_anything_starts() {
        assert!(request(&args("--exe /x")).is_err());
        assert!(request(&args("--app ../x")).is_err());
        assert!(request(&args("--app heardright --eval 1")).is_err());
        assert!(request(&args("--app heardright --exe")).is_err());
        let req = request(&args("--app heardright --exe /x --visible")).unwrap();
        assert!(req.visible && req.exe.is_some());
    }

    #[test]
    fn a_failed_step_fails_the_command() {
        let good = json!({"ok": true, "result": {"ok": false}});
        assert!(!a_step_failed(&json!([good])));
        assert!(!a_step_failed(&json!({"closed": true})));
        assert!(a_step_failed(&json!([good, {"ok": false, "error": {}}])));
    }

    #[test]
    fn without_a_session_nothing_is_driven_or_closed() {
        let root = tempfile::tempdir().unwrap();
        let suite = Suite::at(root.path().canonicalize().unwrap()).unwrap();
        let app = args("do --app heardright");
        let error = run(&suite, &app, || Some(json!([]))).unwrap_err();
        assert_eq!(error.code, "qa_no_session");
        assert!(run(&suite, &args("close --app heardright"), || None).is_err());
        assert!(run(
            &suite,
            &args("open --app heardright --exe relative"),
            || None
        )
        .is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_dev_app_whose_door_never_opened_is_stopped() {
        let exe = PathBuf::from("/bin/sleep").canonicalize().unwrap();
        let mut child = Command::new(&exe).arg("60").spawn().unwrap();
        let pid = NonZeroU32::new(child.id()).unwrap();
        let started = AdoptedIdentity::capture(pid)
            .unwrap()
            .unwrap()
            .start_token();
        let session = Session {
            pid,
            started: (started.major, started.minor),
            exe,
            token: String::new(),
            sha256: String::new(),
            visible: false,
            helpers: Vec::new(),
        };
        let reaper = std::thread::spawn(move || child.wait().unwrap());
        let asked = Instant::now();
        session.stop().unwrap();
        assert!(
            asked.elapsed() < STOP_GRACE / 2,
            "an app that quits when asked is not waited for"
        );
        assert!(!reaper.join().unwrap().success());
        session.stop().unwrap();
    }

    /// Writes an executable script from a separate process. A test thread that forks while this
    /// process holds a file open for writing hands that descriptor to its child until the child
    /// execs, and Linux refuses to run the file meanwhile ("Text file busy").
    #[cfg(unix)]
    fn write_script(path: &Path, text: &str) {
        let mut writer = Command::new("/bin/sh")
            .args(["-c", "cat > \"$0\" && chmod 700 \"$0\""])
            .arg(path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let text = format!("{text}\n# {ISOLATED_ANSWER}\n");
        std::io::Write::write_all(&mut writer.stdin.take().unwrap(), text.as_bytes()).unwrap();
        assert!(writer.wait().unwrap().success());
    }

    /// The order that opens `exe` as it is now.
    #[cfg(unix)]
    fn opening(exe: &Path) -> Vec<String> {
        let sha256 = rightkit_fs::digest::sha256_file(exe).unwrap();
        args(&format!(
            "open --app heardright --exe {} --sha256 {sha256}",
            exe.display()
        ))
    }

    #[cfg(unix)]
    #[test]
    fn a_dev_app_that_exits_is_reported_and_close_needs_a_verified_restore() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let suite = Suite::at(root.clone()).unwrap();
        let exe = root.join("dev-app");
        // The program stays the file the session was opened with; only its answer changes.
        write_script(&exe, "#!/bin/sh\nif [ \"$1\" = --qa-restore ]; then cat \"$0.answer\"; exit 0; fi\necho 'live app is running' >&2\nexit 3\n");
        let script = |restore: &str| std::fs::write(root.join("dev-app.answer"), restore).unwrap();
        script(r#"{"verified":false}"#);
        let open = opening(&exe);
        let error = run(&suite, &open, || None).unwrap_err();
        assert!(
            error.message.contains("live app is running"),
            "{}",
            error.message
        );
        let again = run(&suite, &open, || None).unwrap_err();
        assert!(
            again.message.contains("already recorded"),
            "{}",
            again.message
        );
        script(r#"{"verified":false,"error":"the restore guard stopped"}"#);
        let refused = run(&suite, &args("close --app heardright"), || None).unwrap_err();
        assert!(
            refused.message.contains("the restore guard stopped"),
            "{}",
            refused.message
        );
        for invalid in [
            r#"{"verified":true}"#,
            r#"{"verified":true,"mode":"isolated","restore_required":false,"pending":false}"#,
            r#"{"verified":true,"mode":"snapshot","restore_required":true,"pending":true}"#,
        ] {
            script(invalid);
            assert!(run(&suite, &args("close --app heardright"), || None).is_err());
        }
        script(r#"{"verified":true,"mode":"snapshot","restore_required":true,"pending":false}"#);
        let closed = run(&suite, &args("close --app heardright"), || None);
        assert!(closed.is_ok(), "{closed:?}");
        let twice = run(&suite, &args("close --app heardright"), || None);
        assert!(twice.is_err(), "{twice:?}");
    }

    /// The question would end a restart that a session of another suite folder waits for.
    #[cfg(unix)]
    #[test]
    fn an_app_that_refuses_to_start_is_not_asked_for_its_restore() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let suite = Suite::at(root.clone()).unwrap();
        let (exe, asked) = (root.join("dev-app"), root.join("asked"));
        let body = format!(
            "#!/bin/sh\nif [ \"$1\" = --qa-restore ]; then touch '{}'; exit 1; fi\nexit 3\n",
            asked.display()
        );
        write_script(&exe, &body);
        let open = opening(&exe);
        assert!(run(&suite, &open, || None).is_err());
        assert!(!asked.exists());
        let dir = session_dir(&suite, "heardright").unwrap();
        assert!(read_session(&dir).unwrap().is_some());
    }

    #[cfg(unix)]
    #[test]
    fn an_app_that_cannot_run_leaves_no_session_behind() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let suite = Suite::at(root.clone()).unwrap();
        let exe = root.join("dev-app");
        // It lives long enough to be identified first.
        write_script(&exe, "#!/bin/sh\nsleep 0.3\nkill -9 $$\n");
        let open = opening(&exe);
        let refused = run(&suite, &open, || None).unwrap_err();
        assert!(
            refused.message.contains("cannot run"),
            "{}",
            refused.message
        );
        let dir = session_dir(&suite, "heardright").unwrap();
        assert!(read_session(&dir).unwrap().is_none());
        write_script(&exe, "#!/bin/sh\nexec sleep 5\n");
        let waited = ask_restore(&suite, &exe, Some(Duration::from_millis(200))).unwrap_err();
        assert!(
            waited.message.contains("did not answer"),
            "{}",
            waited.message
        );
        // An app that runs and refuses is another case: it may have begun a session, so that stays until close.
        write_script(
            &exe,
            "#!/bin/sh\nif [ \"$1\" = --qa-restore ]; then echo '{\"pending\":true,\"verified\":false}'; exit 1; fi\nexit 3\n",
        );
        assert!(run(&suite, &opening(&exe), || None).is_err());
        assert!(read_session(&dir).unwrap().is_some());
        assert!(run(&suite, &args("close --app heardright"), || None).is_err());
        assert!(read_session(&dir).unwrap().is_some());
    }

    #[test]
    fn a_lock_held_for_a_moment_is_waited_for_and_a_held_one_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let held = alone(dir.path()).unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        drop(alone(dir.path()).expect("a moment's lock is waited for"));
        release.join().unwrap();
        let _held = alone(dir.path()).unwrap();
        let error = alone(dir.path()).unwrap_err();
        assert!(
            error.message.contains("another qa open"),
            "{}",
            error.message
        );
    }

    /// A stand-in dev app: it answers the restart and the restore, and `body` is its life.
    #[cfg(unix)]
    fn dev_app(root: &Path, body: &str) -> PathBuf {
        let exe = root.join("dev-app");
        let text = format!(
            "#!/bin/sh\ncase \"$1\" in\n--qa-restore) echo '{{\"mode\":\"snapshot\",\"restore_required\":true,\"pending\":false,\"verified\":true}}'; exit 0;;\n--qa-restart) echo '{{\"restart\":true}}'; exit 0;;\nesac\n{body}\n"
        );
        write_script(&exe, &text);
        exe
    }

    #[cfg(unix)]
    #[test]
    fn the_log_keeps_both_outputs_over_a_restart_and_a_new_session_starts_it_again() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let suite = Suite::at(root.clone()).unwrap();
        let exe = dev_app(&root, "echo \"out $1\"\necho \"err $1\" >&2\nexit 3");
        let open = opening(&exe);
        let log = session_dir(&suite, "heardright").unwrap().join("app.log");
        assert!(run(&suite, &open, || None).is_err());
        assert!(run(&suite, &args("restart --app heardright"), || None).is_err());
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "out --qa-session\nerr --qa-session\nout --qa-session-again\nerr --qa-session-again\n"
        );
        let closed = run(&suite, &args("close --app heardright"), || None).unwrap();
        assert_eq!(closed["log"], json!(log));
        assert!(run(&suite, &open, || None).is_err());
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "out --qa-session\nerr --qa-session\n"
        );
    }

    #[test]
    fn a_second_start_needs_an_open_session() {
        let root = tempfile::tempdir().unwrap();
        let suite = Suite::at(root.path().canonicalize().unwrap()).unwrap();
        let error = run(&suite, &args("second --app heardright"), || None).unwrap_err();
        assert!(error.to_string().contains("no session is open"), "{error}");
    }

    /// A tester shows the code alone, so each cause has its own.
    #[cfg(unix)]
    #[test]
    fn an_order_that_gets_no_answer_says_why_by_its_code() {
        let root = tempfile::tempdir().unwrap();
        let suite = Suite::at(root.path().canonicalize().unwrap()).unwrap();
        let dir = session_dir(&suite, "heardright").unwrap();
        let exe = PathBuf::from("/bin/sleep").canonicalize().unwrap();
        let mut app = Command::new(&exe).arg("60").spawn().unwrap();
        let pid = NonZeroU32::new(app.id()).unwrap();
        let started = AdoptedIdentity::capture(pid)
            .unwrap()
            .unwrap()
            .start_token();
        let session = Session {
            pid,
            started: (started.major, started.minor),
            exe,
            token: String::new(),
            sha256: String::new(),
            visible: false,
            helpers: Vec::new(),
        };
        session.record(&dir).unwrap();
        let code = || {
            run(&suite, &args("do --app heardright"), || Some(json!([])))
                .unwrap_err()
                .code
        };
        assert_eq!(code(), "qa_door_closed");
        app.kill().unwrap();
        app.wait().unwrap();
        assert_eq!(code(), "qa_app_ended");

        let late = told(
            "dom",
            &ServiceError::retryable("request_timeout", "too late"),
        );
        assert_eq!(
            (late.code.as_str(), late.retryable),
            ("request_timeout", true)
        );
        assert!(late.message.starts_with("dom: "), "{}", late.message);
    }

    #[cfg(unix)]
    #[test]
    fn a_second_start_answers_its_exit_code_and_leaves_the_session_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let suite = Suite::at(root.clone()).unwrap();
        // The second start proves it has a launch file of its own, takes it and hands over.
        let exe = dev_app(
            &root,
            "if [ \"$1\" = --qa-session-second ]; then grep -q '^hidden=1$' \"$RIGHTKIT_QA_CONTROL_TOKEN_FILE\" && rm \"$RIGHTKIT_QA_CONTROL_TOKEN_FILE\" && exit 7; exit 9; fi\nexec sleep 60",
        );
        let dir = session_dir(&suite, "heardright").unwrap();
        let mut first = Command::new(&exe).arg("--qa-session").spawn().unwrap();
        let pid = NonZeroU32::new(first.id()).unwrap();
        let started = AdoptedIdentity::capture(pid)
            .unwrap()
            .unwrap()
            .start_token();
        let session = Session {
            pid,
            started: (started.major, started.minor),
            exe,
            token: String::new(),
            sha256: String::new(),
            visible: false,
            helpers: Vec::new(),
        };
        session.record(&dir).unwrap();
        let before = std::fs::read(dir.join("session.json")).unwrap();

        let answer = run(&suite, &args("second --app heardright"), || None).unwrap();
        assert_eq!(
            answer,
            json!({"second": {"code": 7}, "pid": pid, "running": true})
        );
        assert_eq!(std::fs::read(dir.join("session.json")).unwrap(), before);
        assert!(!dir.join("second.token").exists());

        first.kill().unwrap();
        first.wait().unwrap();
        let error = run(&suite, &args("second --app heardright"), || None).unwrap_err();
        assert!(error.to_string().contains("does not run"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_helper_that_outlives_the_app_is_named_until_it_is_gone() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let exe = dev_app(&root, "/bin/sleep 60 &\necho $!\nwait");
        let mut child = Command::new(&exe).stdout(Stdio::piped()).spawn().unwrap();
        let mut line = String::new();
        let mut printed = std::io::BufReader::new(child.stdout.take().unwrap());
        std::io::BufRead::read_line(&mut printed, &mut line).unwrap();
        let helper = line.trim().to_owned();
        // `$!` is printed once the shell forks; until it execs, the helper is still the shell.
        let forked = NonZeroU32::new(helper.parse().unwrap()).unwrap();
        let deadline = Instant::now() + STOP_GRACE;
        loop {
            let seen = AdoptedIdentity::capture(forked)
                .unwrap()
                .and_then(|p| p.exe().map(Path::to_path_buf));
            if seen.as_ref().is_some_and(|exe| exe.ends_with("sleep")) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "the helper is {seen:?}, not sleep"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        let pid = NonZeroU32::new(child.id()).unwrap();
        let app = AdoptedIdentity::capture(pid).unwrap().unwrap();
        let started = app.start_token();
        let mut session = Session {
            pid,
            started: (started.major, started.minor),
            exe,
            token: String::new(),
            sha256: String::new(),
            visible: false,
            helpers: Vec::new(),
        };
        session.note_helpers(&root).unwrap();
        // A helper first seen before it exec'd is the same helper afterwards.
        session.helpers[0].exe = Some(PathBuf::from("/bin/bash"));
        session.note_helpers(&root).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();

        // The app is gone, so only the record still leads to its helper.
        let mut session = read_session(&root).unwrap().unwrap();
        session.note_helpers(&root).unwrap();
        assert_eq!(
            session.left_over(Duration::ZERO),
            [format!("sleep ({helper})")]
        );
        assert!(Command::new("/bin/kill")
            .arg(&helper)
            .status()
            .unwrap()
            .success());
        assert!(session.left_over(STOP_GRACE).is_empty());
    }
}
