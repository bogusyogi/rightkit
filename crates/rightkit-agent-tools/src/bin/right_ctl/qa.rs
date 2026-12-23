//! `right-ctl qa open|do|restart|close`: one agent session on an app's private dev entry point
//! (docs/design/SUITE-QA-ARCHITECTURE.md section 6). It is eyes and hands: it starts the dev app,
//! passes orders to it and closes it. It judges nothing, and it reads no result as pass or fail.
//!
//! The dev app itself refuses to start while the live app runs or a recovery is pending, takes the
//! snapshot before it opens anything when started with [`SESSION_FLAG`], and restores it once it has
//! ended; started with [`RESTORE_FLAG`] it reports whether that restore is verified. A restart is
//! asked for with [`RESTART_FLAG`] before the app is stopped, then [`AGAIN_FLAG`] starts it on the
//! same session data.
use rightkit_agent_tools::ToolError;
use rightkit_child_process::{AdoptedIdentity, OwnedChild, OwnedCommand, StartToken};
use rightkit_daemon::{read_live_record, stop_identity, Client, StopOptions, Suite};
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
const SESSION_FLAG: &str = "--qa-session";
const RESTORE_FLAG: &str = "--qa-restore";
const RESTART_FLAG: &str = "--qa-restart";
const AGAIN_FLAG: &str = "--qa-session-again";
const RESTART_WAIT: Duration = Duration::from_secs(20);
const OPEN_WAIT: Duration = Duration::from_secs(120);
const ORDER_WAIT: Duration = Duration::from_secs(60);
const READY_WAIT: Duration = Duration::from_secs(20);
const STOP_GRACE: Duration = Duration::from_secs(10);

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
    #[serde(default)]
    visible: bool,
}

struct Request {
    app: String,
    exe: Option<PathBuf>,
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
    Ok(Request { app, exe, visible })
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

    /// Stops the dev app whether or not its door ever opened.
    fn stop(&self) -> Result<(), ToolError> {
        let process = self.process();
        let gone = || process.confirmed_gone().unwrap_or(false);
        let options = StopOptions::new(STOP_GRACE).expected_exe(&self.exe);
        if gone() {
            return Ok(());
        }
        stop_identity(&process, &options, || Ok(()), gone)
            .map(drop)
            .map_err(|e| failed(format!("the dev app did not stop: {e}")))
    }
}

/// One `open`, `restart` or `close` at a time for an app.
fn alone(dir: &Path) -> Result<std::fs::File, ToolError> {
    let file = std::fs::File::create(dir.join("lock"))
        .map_err(|e| failed(format!("cannot open the session lock: {e}")))?;
    file.try_lock()
        .map_err(|_| failed("another qa open, restart or close is running for this app"))?;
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
    client.call(method, params).map_err(|e| ToolError {
        retryable: e.retryable,
        ..failed(format!("{method}: {e}"))
    })
}

fn connect(suite: &Suite, app: &str) -> Result<Client, ToolError> {
    Client::connect_with(suite, &door(app), TESTER, Some(ORDER_WAIT))
        .map_err(|e| failed(format!("cannot reach the dev app: {e}")))
}

fn log_tail(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let lines: Vec<&str> = text.lines().rev().take(6).collect();
    lines.into_iter().rev().collect::<Vec<_>>().join(" | ")
}

/// Starts the dev app detached and with no handle of ours but its log. On Windows a plain spawn
/// also hands down this program's own output pipe, so a caller that captures the output of
/// `qa open` would wait until the dev app ends.
fn start_app(
    exe: &Path,
    flag: &str,
    token_file: &Path,
    log: std::fs::File,
) -> std::io::Result<OwnedChild> {
    let mut command = Command::new(exe);
    command
        .arg(flag)
        .env(TOKEN_ENV, token_file)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    #[cfg(not(windows))]
    {
        command.stderr(log);
        OwnedCommand::from_command(command).spawn_uncontained_detached()
    }
    #[cfg(windows)]
    {
        let mut owned = OwnedCommand::from_command(command);
        owned
            .windows_spawn_config(rightkit_child_process::WindowsSpawnConfig {
                stdin: rightkit_child_process::WindowsStdio::Null,
                stdout: rightkit_child_process::WindowsStdio::Null,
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
    let dir = session_dir(suite, &req.app)?;
    let _alone = alone(&dir)?;
    if read_session(&dir)?.is_some() {
        return Err(failed(format!(
            "a session for {} is already recorded; run `right-ctl qa close --app {}` first",
            req.app, req.app
        )));
    }
    launch(suite, &req.app, &dir, exe, req.visible, SESSION_FLAG)
}

/// Starts the dev app with `flag`, records it as the session's app and waits for its door.
fn launch(
    suite: &Suite,
    app: &str,
    dir: &Path,
    exe: &Path,
    visible: bool,
    flag: &str,
) -> Result<Value, ToolError> {
    let token = mint()?;
    let token_file = dir.join("launch.token");
    let hidden = u8::from(!visible);
    let tester = std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_err(|e| failed(format!("cannot name this program: {e}")))?;
    let launch = format!(
        "{token}\nhidden={hidden}\nmute=1\ntester={}\n",
        tester.display()
    );
    write_private_text(&token_file, &launch)
        .map_err(|e| failed(format!("cannot write the launch token: {e}")))?;
    let log = dir.join("app.log");
    let sink =
        std::fs::File::create(&log).map_err(|e| failed(format!("cannot open the log: {e}")))?;
    let mut child = start_app(exe, flag, &token_file, sink)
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
        visible,
    };
    let text = serde_json::to_string(&session).map_err(|e| failed(e.to_string()))?;
    let recorded = write_private_text(&dir.join("session.json"), &text);
    if let Err(e) = recorded {
        let _ = child.terminate_tree();
        return Err(failed(format!("cannot record the session: {e}")));
    }
    let deadline = Instant::now() + OPEN_WAIT;
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            let _ = std::fs::remove_file(&token_file);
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
                    json!({"open": true, "pid": session.pid, "hidden": !visible, "health": health}),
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
    let session = read_session(&dir)?.ok_or_else(|| failed("no session is open"))?;
    if !session.door_is_open(suite, &req.app) {
        return Err(failed("the dev app of this session is not running"));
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

/// Quits the dev app and starts it again on the data the session has now. The app's restore guard
/// is told first, so it waits for the new start; if that never comes, the guard restores the data.
fn restart(suite: &Suite, req: &Request) -> Result<Value, ToolError> {
    let dir = session_dir(suite, &req.app)?;
    let _alone = alone(&dir)?;
    let session = read_session(&dir)?.ok_or_else(|| failed("no session is open"))?;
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
    session.stop()?;
    launch(
        suite,
        &req.app,
        &dir,
        &session.exe,
        session.visible,
        AGAIN_FLAG,
    )
}

fn last_json(text: &str) -> Option<Value> {
    text.lines()
        .rev()
        .find_map(|line| serde_json::from_str(line).ok())
}

fn close(suite: &Suite, req: &Request) -> Result<Value, ToolError> {
    let dir = session_dir(suite, &req.app)?;
    let _alone = alone(&dir)?;
    let session = read_session(&dir)?.ok_or_else(|| failed("no session is open"))?;
    session.stop()?;
    let output = Command::new(&session.exe)
        .arg(RESTORE_FLAG)
        .env_remove(TOKEN_ENV)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| failed(format!("cannot start the restore: {e}")))?;
    let report = last_json(&String::from_utf8_lossy(&output.stdout)).unwrap_or_else(
        || json!({"verified": false, "error": String::from_utf8_lossy(&output.stderr).trim()}),
    );
    if !output.status.success() || report["verified"] != json!(true) {
        return Err(failed(format!("the restore is not verified: {report}")));
    }
    for name in ["session.json", "launch.token"] {
        match std::fs::remove_file(dir.join(name)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(failed(format!("cannot clear {name}: {e}"))),
        }
    }
    Ok(json!({"closed": true, "restore": report}))
}

pub fn run(
    suite: &Suite,
    args: &[String],
    steps: impl FnOnce() -> Option<Value>,
) -> Result<Value, ToolError> {
    let (verb, rest) = args
        .split_first()
        .ok_or_else(|| bad("qa needs open, do, restart or close"))?;
    let req = request(rest)?;
    match verb.as_str() {
        "open" => open(suite, &req),
        "restart" => restart(suite, &req),
        "close" => close(suite, &req),
        "do" => match steps() {
            Some(Value::Array(steps)) => drive(suite, &req, &steps),
            _ => Err(bad("qa do reads a JSON array of {method, params} on stdin")),
        },
        other => Err(bad(format!(
            "unknown qa verb {other}; use open, do, restart or close"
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
    fn options_are_checked_before_anything_starts() {
        assert!(request(&args("--exe /x")).is_err());
        assert!(request(&args("--app ../x")).is_err());
        assert!(request(&args("--app heardright --eval 1")).is_err());
        assert!(request(&args("--app heardright --exe")).is_err());
        let req = request(&args("--app heardright --exe /x --visible")).unwrap();
        assert!(req.visible && req.exe.is_some());
    }

    #[test]
    fn without_a_session_nothing_is_driven_or_closed() {
        let root = tempfile::tempdir().unwrap();
        let suite = Suite::at(root.path().canonicalize().unwrap()).unwrap();
        let app = args("do --app heardright");
        assert!(run(&suite, &app, || Some(json!([]))).is_err());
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
            visible: false,
        };
        let reaper = std::thread::spawn(move || child.wait().unwrap());
        session.stop().unwrap();
        assert!(!reaper.join().unwrap().success());
        session.stop().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_dev_app_that_exits_is_reported_and_close_needs_a_verified_restore() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let suite = Suite::at(root.clone()).unwrap();
        let exe = root.join("dev-app");
        let script = |restore: &str| {
            let text = format!("#!/bin/sh\nif [ \"$1\" = --qa-restore ]; then echo '{restore}'; exit 0; fi\necho 'live app is running' >&2\nexit 3\n");
            std::fs::write(&exe, text).unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        };
        script(r#"{"verified":false}"#);
        let open = args(&format!("open --app heardright --exe {}", exe.display()));
        let error = run(&suite, &open, || None).unwrap_err();
        assert!(
            error.message.contains("live app is running"),
            "{}",
            error.message
        );
        assert!(run(&suite, &open, || None)
            .unwrap_err()
            .message
            .contains("already recorded"));
        assert!(run(&suite, &args("close --app heardright"), || None).is_err());
        script(r#"{"verified":true}"#);
        assert!(run(&suite, &args("close --app heardright"), || None).is_ok());
        assert!(run(&suite, &args("close --app heardright"), || None).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_restart_stops_the_app_only_after_it_accepts_and_starts_it_on_the_same_session() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let suite = Suite::at(root.clone()).unwrap();
        let restart = args("restart --app heardright");
        assert!(run(&suite, &restart, || None).is_err());

        let exe = root.join("dev-app");
        let script = |accepts: &str| {
            let text = format!("#!/bin/sh\necho \"$1\" >> '{}'\nif [ \"$1\" = --qa-restart ]; then echo '{accepts}'; exit 0; fi\necho 'started again' >&2\nexit 3\n", root.join("flags").display());
            std::fs::write(&exe, text).unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        };
        let mut app = Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let pid = NonZeroU32::new(app.id()).unwrap();
        let started = AdoptedIdentity::capture(pid)
            .unwrap()
            .unwrap()
            .start_token();
        let session = Session {
            pid,
            started: (started.major, started.minor),
            exe: exe.clone(),
            token: String::new(),
            visible: true,
        };
        let dir = session_dir(&suite, "heardright").unwrap();
        let text = serde_json::to_string(&session).unwrap();
        write_private_text(&dir.join("session.json"), &text).unwrap();

        script(r#"{"restart":false,"error":"no session is open"}"#);
        let refused = run(&suite, &restart, || None).unwrap_err();
        assert!(refused.message.contains("not stopped"), "{refused:?}");
        assert!(app.try_wait().unwrap().is_none());

        app.kill().unwrap();
        app.wait().unwrap();
        script(r#"{"restart":true}"#);
        let ended = run(&suite, &restart, || None).unwrap_err();
        assert!(ended.message.contains("started again"), "{ended:?}");
        let flags = std::fs::read_to_string(root.join("flags")).unwrap();
        assert_eq!(flags, "--qa-restart\n--qa-restart\n--qa-session-again\n");
        assert!(read_session(&dir).unwrap().unwrap().visible);
    }
}
