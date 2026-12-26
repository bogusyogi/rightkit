//! One command run for the owner, in the owner's signed-in session, after the owner approves the exact text of it (feature
//! `engine`).
//!
//! The host answers every approval question and keeps the audit. This module validates the command, builds the text the owner
//! reads, binds the approval to the program, script, folder, reason and caller, spends the approval once, checks that nothing
//! changed, and runs the command with a fixed environment.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rightkit_child_process::OutputCapture;
use rightkit_fs::digest::sha256_file;
use serde_json::{json, Value};

use crate::peer::home;
use crate::{argument_shows_as_written, bound_digest, shows_as_written, stop_tree, Refusal};

const RUN_MAX: Duration = Duration::from_secs(10 * 60);
const KEEP: Duration = Duration::from_secs(10 * 60);
const OUTPUT_MAX: usize = 256 * 1024;
const OUTPUT_GRACE: Duration = Duration::from_secs(2);
const WAIT_MAX_MS: u64 = 15_000;
const OPEN_MAX: usize = 4;
const DENIAL_WINDOW: Duration = Duration::from_secs(10 * 60);
const DENIAL_MAX: usize = 3;
const ARGS_MAX: usize = 32;
const ARG_BYTES_MAX: usize = 1024;
const ARGV_BYTES_MAX: usize = 4 * 1024;
const REASON_MAX: usize = 300;
const LABEL_MAX: usize = 120;
const DIGEST_SHOWN: usize = 16;
const INTERPRETERS: [&str; 12] = [
    "sh",
    "bash",
    "zsh",
    "dash",
    "python",
    "python3",
    "node",
    "ruby",
    "perl",
    "pwsh",
    "powershell",
    "powershell.exe",
];
const REFUSED_PROGRAMS: [&str; 14] = [
    "env",
    "xargs",
    "nohup",
    "sudo",
    "su",
    "doas",
    "open",
    "osascript",
    "launchctl",
    "runas",
    "start",
    "cmd",
    "cmd.exe",
    "script",
];

#[cfg(unix)]
const SEARCH: [&str; 6] = [
    "/usr/bin",
    "/bin",
    "/usr/sbin",
    "/sbin",
    "/usr/local/bin",
    "/opt/homebrew/bin",
];
#[cfg(unix)]
const KEPT_ENV: [&str; 6] = ["HOME", "USER", "LOGNAME", "TMPDIR", "LANG", "LC_ALL"];
#[cfg(windows)]
const KEPT_ENV: [&str; 10] = [
    "SystemRoot",
    "USERPROFILE",
    "USERNAME",
    "APPDATA",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
    "ProgramData",
    "ProgramFiles",
    "HOMEDRIVE",
];

/// The names and wording that are the host's.
pub struct OwnerWords {
    /// The tool name in the audit lines.
    pub tool: &'static str,
    /// The origin name in the audit lines.
    pub origin: &'static str,
    /// The first part of the approval binding, and of the digest of the arguments alone.
    pub bind_domain: &'static str,
    pub argv_domain: &'static str,
    /// Said when nobody could approve here.
    pub no_approval_channel: &'static str,
}

/// What only the application can answer. Every approval decision is the host's.
pub trait OwnerHost: Send + Sync {
    fn words(&self) -> OwnerWords;
    /// Whether the owner can prove themselves on this computer (a key or a PIN).
    fn local_proof(&self) -> bool;
    /// The longest approval summary the owner can be shown in full.
    fn summary_max(&self) -> usize;
    /// How long a request may wait for an answer.
    fn pending_valid(&self) -> Duration;
    /// Asks the owner to approve one act bound to `bind`, shown as `summary`; answers its id. Asking again for the same
    /// binding and summary answers the same id.
    fn request_approval(&self, bind: &str, summary: &str) -> Result<String, Refusal>;
    /// `approved`, `denied`, `pending`, or another word once it is gone.
    fn approval_state(&self, id: &str) -> Result<String, Refusal>;
    /// Spends exactly the approval `id` for this binding and summary.
    fn take_approval(&self, bind: &str, id: &str, summary: &str) -> Result<(), Refusal>;
    /// Declines a request still waiting, as the caller withdraws it.
    fn decline_approval(&self, bind: &str, id: &str, summary: &str) -> Result<(), Refusal>;
    fn new_id(&self) -> String;
    fn record_security(&self, event: &str, detail: Value);
    fn append_activity(&self, line: &Value);
    fn warn(&self, event: &str, detail: Value);
}

enum State {
    Waiting,
    Running,
    Finished(Done),
    Failed(String, String),
}

struct Done {
    exit_code: Option<i32>,
    stdout: String,
    stderr: String,
    truncated: bool,
    timed_out: bool,
}

struct Request {
    id: String,
    bind: String,
    summary: String,
    argv_hash: String,
    who: String,
    program: PathBuf,
    program_sha: String,
    script: Option<(PathBuf, String)>,
    args: Vec<String>,
    cwd: PathBuf,
    via: Option<String>,
    created: Instant,
    settled: Mutex<Option<Instant>>,
    withdrawn: AtomicBool,
    state: Mutex<State>,
    changed: Condvar,
}

/// The paired computer a call came from, as the host authenticated it.
#[derive(Clone, Copy)]
pub struct Via<'a> {
    pub device_id: &'a str,
    pub name: &'a str,
}

/// The run requests of one application, kept in a `static`.
pub struct OwnerRuns {
    host: &'static dyn OwnerHost,
    requests: Mutex<Vec<Arc<Request>>>,
    denials: Mutex<Vec<Instant>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn refuse(code: &str, message: impl Into<String>) -> Refusal {
    (code.to_string(), message.into())
}

fn now_secs() -> u64 {
    u64::try_from(rightkit_time::unix_millis_now() / 1000).unwrap_or(0)
}

fn search_dirs() -> Vec<PathBuf> {
    #[cfg(unix)]
    {
        SEARCH.iter().map(PathBuf::from).collect()
    }
    #[cfg(windows)]
    {
        let root = rightkit_env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let root = PathBuf::from(root);
        vec![root.join("System32"), root]
    }
}

fn resolve_program(name: &str) -> Result<PathBuf, Refusal> {
    let given = Path::new(name);
    let multi = given.components().count() > 1;
    let found = if given.is_absolute() {
        given.to_path_buf()
    } else if multi {
        return Err(refuse(
            "relative_program",
            "the program must be an absolute path or a bare name found in the fixed search folders",
        ));
    } else {
        search_dirs()
            .into_iter()
            .flat_map(|dir| {
                let plain = dir.join(name);
                let exe = dir.join(format!("{name}.exe"));
                [plain, exe]
            })
            .find(|candidate| candidate.is_file())
            .ok_or_else(|| {
                refuse(
                    "program_not_found",
                    format!("{name} is not in the fixed search folders; give its absolute path"),
                )
            })?
    };
    let real = found
        .canonicalize()
        .map_err(|_| refuse("program_not_found", "that program does not exist"))?;
    if !real.is_file() {
        return Err(refuse("program_not_found", "that program is not a file"));
    }
    Ok(real)
}

fn program_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// The script an interpreter would read, found as the run finds it: from `cwd`.
fn script_of(
    program: &Path,
    args: &[String],
    cwd: &Path,
) -> Result<Option<(PathBuf, String)>, Refusal> {
    let name = program_name(program);
    let stem = name.strip_suffix(".exe").unwrap_or(&name);
    if !INTERPRETERS.contains(&stem) {
        return Ok(None);
    }
    let Some(first) = args.iter().find(|a| !a.starts_with('-')) else {
        return Ok(None);
    };
    if args
        .iter()
        .any(|a| a == "-c" || a == "-e" || a == "-Command")
    {
        return Ok(None);
    }
    let path = cwd.join(first);
    if !path.is_file() {
        return Ok(None);
    }
    let real = path
        .canonicalize()
        .map_err(|_| refuse("script_unreadable", "the script cannot be read"))?;
    let sha =
        sha256_file(&real).map_err(|_| refuse("script_unreadable", "the script cannot be read"))?;
    Ok(Some((real, sha)))
}

fn string_param(params: &Value, key: &str) -> Option<String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.trim().is_empty())
}

fn argv_param(params: &Value) -> Result<Vec<String>, Refusal> {
    let argv: Vec<String> = params
        .get("argv")
        .and_then(Value::as_array)
        .and_then(|items| {
            items
                .iter()
                .map(|item| item.as_str().map(str::to_string))
                .collect::<Option<Vec<String>>>()
        })
        .ok_or_else(|| refuse("bad_request", "`argv` is a list of strings"))?;
    let bytes: usize = argv.iter().map(String::len).sum();
    if argv.is_empty()
        || argv.len() > ARGS_MAX
        || bytes > ARGV_BYTES_MAX
        || argv
            .iter()
            .any(|a| a.len() > ARG_BYTES_MAX || a.contains('\0'))
        || argv[0].is_empty()
    {
        return Err(refuse(
            "bad_request",
            format!(
                "the command needs 1 to {ARGS_MAX} arguments, each at most {ARG_BYTES_MAX} bytes and {ARGV_BYTES_MAX} in all"
            ),
        ));
    }
    if argv.iter().any(|a| !argument_shows_as_written(a)) {
        return Err(refuse(
            "bad_request",
            "an argument holds a control, bidi or invisible character; what the owner reads must be what runs",
        ));
    }
    Ok(argv)
}

fn channels(local: bool, phone: bool) -> Value {
    json!({ "thisComputer": local, "phone": phone })
}

fn short(text: &str) -> String {
    text.chars().take(DIGEST_SHOWN).collect()
}

fn settle(request: &Request, state: State) {
    *lock(&request.state) = state;
    *lock(&request.settled) = Some(Instant::now());
    request.changed.notify_all();
}

enum Verdict {
    Approved,
    Denied,
    Gone,
    Withdrawn,
    Failed(String, String),
}

impl OwnerRuns {
    pub const fn new(host: &'static dyn OwnerHost) -> Self {
        OwnerRuns {
            host,
            requests: Mutex::new(Vec::new()),
            denials: Mutex::new(Vec::new()),
        }
    }

    /// `op` is `submit`, `wait` or `withdraw`. `phone_approver` says a paired phone may approve.
    pub fn serve(
        &'static self,
        params: &Value,
        machine: &str,
        phone_approver: bool,
        via: Option<Via<'_>>,
    ) -> Result<Value, Refusal> {
        match params.get("op").and_then(Value::as_str) {
            Some("submit") => self.submit(params, machine, phone_approver, via),
            Some("wait") => self.wait(params, via),
            Some("withdraw") => self.withdraw(params, via),
            _ => Err(refuse("bad_request", "`op` is submit, wait or withdraw")),
        }
    }

    fn submit(
        &'static self,
        params: &Value,
        machine: &str,
        phone_approver: bool,
        via: Option<Via<'_>>,
    ) -> Result<Value, Refusal> {
        let host = self.host;
        let words = host.words();
        let local = host.local_proof();
        if !local && !phone_approver {
            return Err(refuse("no_approval_channel", words.no_approval_channel));
        }
        let reason = string_param(params, "reason")
            .ok_or_else(|| refuse("bad_request", "`reason` is required"))?;
        if reason.chars().count() > REASON_MAX || !shows_as_written(&reason) {
            return Err(refuse(
                "bad_request",
                format!("`reason` is plain text of at most {REASON_MAX} characters"),
            ));
        }
        let chat = string_param(params, "chat").unwrap_or_else(|| "unknown".to_string());
        let claimed = string_param(params, "agent").unwrap_or_default();
        if chat.chars().count() > LABEL_MAX
            || claimed.chars().count() > LABEL_MAX
            || !shows_as_written(&chat)
            || !shows_as_written(&claimed)
        {
            return Err(refuse("bad_request", "`chat` or `agent` is not plain text"));
        }
        let who = if claimed.is_empty() {
            chat.clone()
        } else {
            format!("{chat} (says: {claimed})")
        };
        let who = match &via {
            Some(via) => format!("{} over the device link: {who}", via.name),
            None => who,
        };

        let argv = argv_param(params)?;
        let program = resolve_program(&argv[0])?;
        if REFUSED_PROGRAMS.contains(&program_name(&program).as_str()) {
            return Err(refuse(
                "program_refused",
                "this program runs what its arguments name, opens a window or asks for more privilege; run the real program directly",
            ));
        }
        let program_sha = sha256_file(&program)
            .map_err(|_| refuse("program_unreadable", "the program cannot be read"))?;
        let args: Vec<String> = argv[1..].to_vec();
        let cwd = match string_param(params, "cwd") {
            Some(dir) => PathBuf::from(dir),
            None => home().ok_or_else(|| refuse("bad_request", "no home folder; pass --cwd"))?,
        };
        let cwd = cwd
            .canonicalize()
            .ok()
            .filter(|p| p.is_dir())
            .ok_or_else(|| refuse("bad_cwd", "--cwd must be an existing absolute folder"))?;
        let script = script_of(&program, &args, &cwd)?;

        self.sweep();
        let now = Instant::now();
        {
            let mut denials = lock(&self.denials);
            denials.retain(|at| now.duration_since(*at) < DENIAL_WINDOW);
            if denials.len() >= DENIAL_MAX {
                return Err(refuse(
                    "rate_limited",
                    "the owner declined or ignored three requests in ten minutes; try again later",
                ));
            }
        }

        let program_text = program.to_string_lossy().into_owned();
        let cwd_text = cwd.to_string_lossy().into_owned();
        let script_text = script
            .as_ref()
            .map(|(p, s)| format!("{}|{s}", p.display()))
            .unwrap_or_default();
        let bind = bound_digest(
            &[
                words.bind_domain,
                machine,
                &cwd_text,
                &program_text,
                &program_sha,
                &script_text,
                &reason,
                &who,
            ],
            &argv,
        );
        let argv_hash = bound_digest(&[words.argv_domain], &argv);
        let argv_json = serde_json::to_string(&argv).unwrap_or_default();
        let script_shown = script
            .as_ref()
            .map(|(p, s)| {
                format!(
                    " | script {} sha256 {}",
                    p.display(),
                    &s[..s.len().min(DIGEST_SHOWN)]
                )
            })
            .unwrap_or_default();
        let summary = format!(
            "Run as you in your signed-in session on {machine}: {argv_json} | in {cwd_text} | program {program_text} sha256 {}{script_shown} | asked by {who} | reason: {reason}",
            &program_sha[..program_sha.len().min(DIGEST_SHOWN)]
        );
        if summary.chars().count() > host.summary_max() {
            return Err(refuse(
                "too_long",
                "the command and reason are too long to show the owner in full; shorten them or use a script file",
            ));
        }

        {
            let table = lock(&self.requests);
            let open = table
                .iter()
                .filter(|r| matches!(*lock(&r.state), State::Waiting | State::Running))
                .count();
            if open >= OPEN_MAX {
                return Err(refuse(
                    "busy",
                    "four run requests are already waiting; let them finish first",
                ));
            }
        }
        let id = host.request_approval(&bind, &summary)?;
        if let Some(existing) = lock(&self.requests).iter().find(|r| r.id == id) {
            return Ok(
                json!({ "id": existing.id, "machine": machine, "digest": short(&existing.bind), "channels": channels(local, phone_approver) }),
            );
        }
        let request = Arc::new(Request {
            id: id.clone(),
            bind: bind.clone(),
            summary,
            argv_hash,
            who,
            program,
            program_sha,
            script,
            args,
            cwd,
            via: via.map(|v| v.device_id.to_string()),
            created: now,
            settled: Mutex::new(None),
            withdrawn: AtomicBool::new(false),
            state: Mutex::new(State::Waiting),
            changed: Condvar::new(),
        });
        lock(&self.requests).push(request.clone());
        host.record_security(
            "owner_run.requested",
            json!({ "id": short(&id), "argvHash": short(&request.argv_hash) }),
        );
        let worker = request.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("owner-run".to_string())
            .spawn(move || self.watch(&worker))
        {
            settle(
                &request,
                State::Failed("spawn_failed".into(), error.to_string()),
            );
        }
        Ok(
            json!({ "id": id, "machine": machine, "digest": short(&bind), "channels": channels(local, phone_approver) }),
        )
    }

    fn sweep(&self) {
        lock(&self.requests).retain(|r| {
            lock(&r.settled).is_none_or(|at| at.elapsed() < KEEP) && r.created.elapsed() < KEEP * 3
        });
    }

    fn find(&self, id: &str, via: Option<Via<'_>>) -> Result<Arc<Request>, Refusal> {
        let via = via.map(|v| v.device_id);
        lock(&self.requests)
            .iter()
            .find(|r| r.id == id && r.via.as_deref() == via)
            .cloned()
            .ok_or_else(|| {
                refuse(
                    "unknown_request",
                    "no such run request (it may have expired)",
                )
            })
    }

    fn wait(&self, params: &Value, via: Option<Via<'_>>) -> Result<Value, Refusal> {
        let id =
            string_param(params, "id").ok_or_else(|| refuse("bad_request", "`id` is required"))?;
        let request = self.find(&id, via)?;
        let ms = params
            .get("waitMs")
            .and_then(Value::as_u64)
            .unwrap_or(WAIT_MAX_MS)
            .min(WAIT_MAX_MS);
        let guard = lock(&request.state);
        let (guard, _) = request
            .changed
            .wait_timeout_while(guard, Duration::from_millis(ms), |s| {
                matches!(s, State::Waiting | State::Running)
            })
            .unwrap_or_else(|e| e.into_inner());
        match &*guard {
            State::Waiting | State::Running => Ok(json!({ "state": "waiting" })),
            State::Finished(done) => Ok(json!({
                "state": "finished",
                "exitCode": done.exit_code,
                "stdout": done.stdout,
                "stderr": done.stderr,
                "truncated": done.truncated,
                "timedOut": done.timed_out,
            })),
            State::Failed(code, message) => Err(refuse(code, message.clone())),
        }
    }

    fn withdraw(&self, params: &Value, via: Option<Via<'_>>) -> Result<Value, Refusal> {
        let id =
            string_param(params, "id").ok_or_else(|| refuse("bad_request", "`id` is required"))?;
        let request = self.find(&id, via)?;
        if matches!(*lock(&request.state), State::Waiting) {
            request.withdrawn.store(true, Ordering::SeqCst);
            if let Err((code, _)) =
                self.host
                    .decline_approval(&request.bind, &request.id, &request.summary)
            {
                self.host
                    .warn("owner_run.withdraw_failed", json!({ "code": code }));
            }
        }
        Ok(json!({ "ok": true }))
    }

    fn watch(&self, request: &Arc<Request>) {
        let host = self.host;
        let deadline = Instant::now() + host.pending_valid() + Duration::from_secs(30);
        let verdict = rightkit_wait::named("the owner's answer to a run request")
            .poll_until(deadline, Duration::from_millis(500), || {
                if request.withdrawn.load(Ordering::SeqCst) {
                    return Some(Verdict::Withdrawn);
                }
                match host.approval_state(&request.id) {
                    Ok(state) => match state.as_str() {
                        "approved" => Some(Verdict::Approved),
                        "denied" => Some(Verdict::Denied),
                        "pending" => None,
                        _ => Some(Verdict::Gone),
                    },
                    Err((code, message)) => Some(Verdict::Failed(code, message)),
                }
            })
            .unwrap_or(Verdict::Gone);
        let failure = match verdict {
            Verdict::Approved => None,
            Verdict::Denied => Some(("denied", "the owner declined this command; nothing ran")),
            Verdict::Gone => Some((
                "expired",
                "nobody approved this command in time; nothing ran",
            )),
            Verdict::Withdrawn => Some(("withdrawn", "the request was withdrawn; nothing ran")),
            Verdict::Failed(code, message) => {
                self.finish_audit(request, &code, None);
                settle(request, State::Failed(code, message));
                return;
            }
        };
        if let Some((code, message)) = failure {
            if code != "withdrawn" {
                lock(&self.denials).push(Instant::now());
            }
            self.finish_audit(request, code, None);
            settle(request, State::Failed(code.into(), message.into()));
            return;
        }
        if let Err((code, message)) =
            host.take_approval(&request.bind, &request.id, &request.summary)
        {
            self.finish_audit(request, &code, None);
            settle(request, State::Failed(code, message));
            return;
        }
        *lock(&request.state) = State::Running;
        match self.execute(request) {
            Ok(done) => {
                let outcome = if done.timed_out { "timed_out" } else { "ran" };
                self.finish_audit(request, outcome, Some(&done));
                settle(request, State::Finished(done));
            }
            Err((code, message)) => {
                self.finish_audit(request, &code, None);
                settle(request, State::Failed(code, message));
            }
        }
    }

    fn finish_audit(&self, request: &Request, outcome: &str, done: Option<&Done>) {
        let words = self.host.words();
        let mut line = json!({
            "v": 1,
            "event_id": self.host.new_id(),
            "at": now_secs(),
            "client": request.who.chars().take(64).collect::<String>(),
            "origin": words.origin,
            "tool": words.tool,
            "outcome": outcome,
            "argvHash": short(&request.argv_hash),
            "digest": short(&request.bind),
            "waitedMs": u64::try_from(request.created.elapsed().as_millis()).unwrap_or(u64::MAX),
        });
        if let Some(done) = done {
            line["exitCode"] = json!(done.exit_code);
            line["truncated"] = json!(done.truncated);
            line["timedOut"] = json!(done.timed_out);
        }
        self.host.append_activity(&line);
    }

    fn execute(&self, request: &Request) -> Result<Done, Refusal> {
        let changed = |why: &str| {
            (
                "changed_since_approval".to_string(),
                format!("{why} changed after the owner approved it; nothing ran"),
            )
        };
        if sha256_file(&request.program).ok().as_deref() != Some(request.program_sha.as_str()) {
            return Err(changed("the program"));
        }
        if request
            .script
            .as_ref()
            .is_some_and(|(path, sha)| sha256_file(path).ok().as_deref() != Some(sha.as_str()))
        {
            return Err(changed("the script"));
        }
        let mut command = rightkit_child_process::command_std(&request.program);
        command
            .args(&request.args)
            .env_clear()
            .current_dir(&request.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let path = std::env::join_paths(search_dirs()).unwrap_or_default();
        command.env("PATH", path);
        for name in KEPT_ENV {
            if let Some(value) = rightkit_env::var_os(name) {
                command.env(name, value);
            }
        }
        let mut child = command.spawn().map_err(|e| {
            (
                "spawn_failed".to_string(),
                format!("the command could not start: {e}"),
            )
        })?;
        let mut out = child
            .stdout
            .take()
            .map(|s| OutputCapture::capture(s, OUTPUT_MAX));
        let mut err = child
            .stderr
            .take()
            .map(|s| OutputCapture::capture(s, OUTPUT_MAX));
        let started = Instant::now();
        let waited = rightkit_wait::named("the approved command to exit").poll_until(
            started + RUN_MAX,
            Duration::from_millis(50),
            || match child.try_wait() {
                Ok(Some(status)) => Some(Some(status)),
                Ok(None) => None,
                Err(_) => Some(None),
            },
        );
        let (status, timed_out) = match waited {
            Some(status) => (status, false),
            None => {
                stop_tree(&mut child, |error| {
                    self.host.warn(
                        "owner_run.kill_failed",
                        json!({ "error": error.to_string() }),
                    )
                });
                (child.wait().ok(), true)
            }
        };
        let take = |capture: &mut Option<OutputCapture>| {
            capture
                .as_mut()
                .map(|c| c.finish_within(OUTPUT_GRACE))
                .unwrap_or_default()
        };
        let out = take(&mut out);
        let err = take(&mut err);
        Ok(Done {
            exit_code: status.and_then(|s| s.code()),
            stdout: String::from_utf8_lossy(&out.bytes).into_owned(),
            stderr: String::from_utf8_lossy(&err.bytes).into_owned(),
            truncated: out.truncated || err.truncated,
            timed_out,
        })
    }
}

#[cfg(test)]
mod relative_script_tests {
    use super::*;

    struct Host {
        shown: Mutex<Vec<String>>,
    }

    impl OwnerHost for Host {
        fn words(&self) -> OwnerWords {
            OwnerWords {
                tool: "t",
                origin: "o",
                bind_domain: "b",
                argv_domain: "a",
                no_approval_channel: "none",
            }
        }
        fn local_proof(&self) -> bool {
            true
        }
        fn summary_max(&self) -> usize {
            10_000
        }
        fn pending_valid(&self) -> Duration {
            Duration::from_secs(60)
        }
        fn request_approval(&self, _: &str, summary: &str) -> Result<String, Refusal> {
            lock(&self.shown).push(summary.to_string());
            Ok("approval".into())
        }
        fn approval_state(&self, _: &str) -> Result<String, Refusal> {
            Ok("pending".into())
        }
        fn take_approval(&self, _: &str, _: &str, _: &str) -> Result<(), Refusal> {
            Ok(())
        }
        fn decline_approval(&self, _: &str, _: &str, _: &str) -> Result<(), Refusal> {
            Ok(())
        }
        fn new_id(&self) -> String {
            "id".into()
        }
        fn record_security(&self, _: &str, _: Value) {}
        fn append_activity(&self, _: &Value) {}
        fn warn(&self, _: &str, _: Value) {}
    }

    #[cfg(unix)]
    #[test]
    fn a_relative_script_is_bound_in_the_folder_it_runs_in() {
        let folder =
            std::env::temp_dir().join(format!("rk-relative-script-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("only-here.sh"), "true\n").unwrap();
        let host: &'static Host = Box::leak(Box::new(Host {
            shown: Mutex::new(Vec::new()),
        }));
        let runs: &'static OwnerRuns = Box::leak(Box::new(OwnerRuns::new(host)));
        let params = serde_json::json!({
            "op": "submit",
            "reason": "test",
            "argv": ["sh", "only-here.sh"],
            "cwd": folder.to_str().unwrap(),
        });
        let answer = runs.serve(&params, "machine", false, None);
        assert!(answer.is_ok(), "{answer:?}");
        let shown = lock(&host.shown).join("\n");
        assert!(shown.contains("| script "), "{shown}");
        let _ = std::fs::remove_dir_all(folder);
    }
}
