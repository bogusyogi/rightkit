//! Jobs one of the owner's computers runs on another (feature `engine`): a branch at an exact commit from origin, in a clean
//! checkout, from a job family the host allows, once the owner has granted the caller that repository.
//!
//! The host answers every grant question, decides which command lines are jobs ([`PeerHost::plan`]) and keeps the audit. This
//! module checks the request, holds the grants, checks out, runs or detaches the job, and pages its output.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rightkit_fs::digest::sha256_file;
use serde_json::{json, Value};

use crate::{
    branch_ok, check_out_exact, chunk, is_commit_sha, plain_arg, read_from, repo_slug, stop_tree,
    Checkout, Refusal, Via,
};

const RUN_MAX: Duration = Duration::from_secs(3 * 60 * 60);
/// How long a finished job's output is still waited for.
const DRAIN_MAX: Duration = Duration::from_secs(2);
const GIT_MAX: Duration = Duration::from_secs(5 * 60);
const STOP_WAIT: Duration = Duration::from_secs(30);
const KEEP: Duration = Duration::from_secs(30 * 60);
const RUNS_KEPT: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const STREAM_MAX: usize = 8 * 1024 * 1024;
const CHUNK_MAX: usize = 256 * 1024;
const WAIT_MAX_MS: u64 = 15_000;
const OPEN_PER_DEVICE: usize = 2;
const ARG_BYTES_MAX: usize = 256;

#[cfg(unix)]
const KEPT_ENV: [&str; 6] = ["HOME", "USER", "LOGNAME", "TMPDIR", "LANG", "LC_ALL"];
#[cfg(windows)]
const KEPT_ENV: [&str; 16] = [
    "SystemRoot",
    "SystemDrive",
    "windir",
    "ComSpec",
    "PATHEXT",
    "USERPROFILE",
    "USERNAME",
    "USERDOMAIN",
    "APPDATA",
    "LOCALAPPDATA",
    "TEMP",
    "TMP",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "NUMBER_OF_PROCESSORS",
];

/// The names and wording that are the host's.
pub struct PeerWords {
    /// The application's name, as job notes and the runner's log say it.
    pub app: &'static str,
    /// The command line that names the job in notes, such as `prana peer run`.
    pub command: &'static str,
    /// The tool name and origin name in the audit lines.
    pub tool: &'static str,
    pub origin: &'static str,
    /// The argument this program's copy is started with to run a detached job.
    pub runner_flag: &'static str,
    /// The capability a grant names, and the prefix of its approval session family.
    pub capability: &'static str,
    pub family_prefix: &'static str,
    /// The file of `PATH+=folder` and `NAME=value` lines, under the host's state folder.
    pub env_file: &'static str,
    /// Said to a caller that did not come over the device link.
    pub from_peer_only: &'static str,
    /// The name a hang diagnostic shows for the wait while the application quits before a job.
    pub quit_wait: &'static str,
}

/// A command run before the job; the job does not start unless it succeeds.
pub struct Preparation {
    pub program: &'static str,
    pub args: &'static [&'static str],
    pub env: &'static [(&'static str, &'static str)],
    pub refused_code: &'static str,
    pub refused_prefix: &'static str,
}

/// One allowed job.
pub struct Plan {
    /// What a refusal to start calls the job.
    pub label: &'static str,
    /// Found in the fixed PATH.
    pub program: &'static str,
    pub args: Vec<String>,
    /// Runs in a copy of this program, outside the application.
    pub detached: bool,
    pub before: Option<Preparation>,
}

/// The checkout a job is planned against, once it exists.
pub struct JobSite<'a> {
    pub cwd: &'a Path,
    pub repo: &'a str,
    pub commit: &'a str,
}

/// What only the application can answer. Every grant decision and the job family are the host's.
pub trait PeerHost: Send + Sync {
    fn words(&self) -> PeerWords;
    /// Whether `argv` is a job, and what runs. Without `site` only the words of `argv` are checked; with it, paths are
    /// resolved and must stay inside `root`. The error says why it is refused.
    fn plan(
        &self,
        argv: &[String],
        root: &Path,
        site: Option<JobSite<'_>>,
    ) -> Result<Plan, Refusal>;
    /// The text the owner approves to grant a caller this repository.
    fn grant_summary(
        &self,
        caller: &str,
        repo: &str,
        machine: &str,
        argv: &[String],
        branch: &str,
        commit: &str,
    ) -> String;
    /// Whether the grant family is live now.
    fn session_active(&self, family: &str) -> bool;
    /// Asks the owner for the session family; answers the approval id.
    fn request_grant(&self, family: &str, summary: &str) -> Result<String, Refusal>;
    /// `approved`, `denied`, `pending`, or another word once it is gone.
    fn approval_state(&self, id: &str) -> Result<String, Refusal>;
    fn decline_grant(&self, family: &str, id: &str, summary: &str) -> Result<(), Refusal>;
    /// Ends the family's sessions; answers how many there were.
    fn revoke_sessions(&self, family: &str) -> usize;
    fn pending_valid(&self) -> Duration;
    /// The folders registered on this computer as repositories.
    fn repo_roots(&self) -> Result<Vec<PathBuf>, Refusal>;
    fn canonical(&self, path: &Path) -> Option<PathBuf>;
    /// Where detached runs keep their files.
    fn state_root(&self) -> Option<PathBuf>;
    /// The folders a job's PATH is built from, before the env file's.
    fn base_path(&self) -> Vec<PathBuf>;
    /// The running application's folder and main program, when this job replaces it.
    fn self_target(&self, argv: &[String], root: &Path) -> Option<(PathBuf, PathBuf)>;
    fn new_id(&self) -> String;
    fn record_security(&self, event: &str, detail: Value);
    fn append_activity(&self, line: &Value);
    fn warn(&self, event: &str, detail: Value);
    fn note_io(&self, step: &str, result: std::io::Result<()>);
}

enum Phase {
    AwaitingGrant {
        approval: String,
        summary: String,
    },
    Preparing,
    Running,
    Detached,
    Finished {
        exit_code: Option<i32>,
        timed_out: bool,
    },
    Failed {
        code: String,
        message: String,
    },
}

struct Inner {
    phase: Phase,
    out: Vec<u8>,
    err: Vec<u8>,
    cut: bool,
}

struct Job {
    id: String,
    caller: String,
    caller_name: String,
    family: String,
    slug: String,
    root: PathBuf,
    cwd: PathBuf,
    branch: String,
    commit: String,
    argv: Vec<String>,
    created: Instant,
    settled: Mutex<Option<Instant>>,
    withdrawn: AtomicBool,
    inner: Mutex<Inner>,
    changed: Condvar,
}

struct Grant {
    name: String,
    target: String,
    repos: BTreeSet<String>,
    since: u64,
}

/// The peer jobs and grants of one application, kept in a `static`. Grants end when the process does.
pub struct PeerRuns {
    host: &'static dyn PeerHost,
    jobs: Mutex<Vec<Arc<Job>>>,
    grants: Mutex<BTreeMap<String, Grant>>,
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

fn short(text: &str) -> String {
    text.chars().take(16).collect()
}

/// What a `fetch` gets besides its arguments: no `ext::` or other helper the address could name, no
/// proxy command for `git://`, and no second fetch for an object a partial clone lacks.
const FETCH_ENV: [(&str, &str); 3] = [
    ("GIT_ALLOW_PROTOCOL", "file:git:http:https:ssh"),
    ("GIT_PROXY_COMMAND", ""),
    ("GIT_NO_LAZY_FETCH", "1"),
];

/// A setting of the checkout's own that no `-c` can override (one for a single address wins over
/// it, and a cookie file or a key engine can be either), so it stops the fetch.
fn stops_a_fetch(key: &str) -> bool {
    if key.starts_with("credential.") {
        return key.ends_with(".helper") && key != "credential.helper";
    }
    key.starts_with("http.")
        && [
            ".cookiefile",
            ".savecookies",
            ".sslengine",
            ".sslcerttype",
            ".sslkeytype",
        ]
        .iter()
        .any(|end| key.ends_with(end))
}

/// The arguments of `args` (`fetch …`) in the checkout at `cwd` so that no setting of the checkout's
/// own starts a program: hooks and the like are off, and the ssh command, password prompt and
/// credential helpers are the user's. A settings file rewritten between this look and the fetch is
/// held only to what is overridden here.
fn fetch_arguments(cwd: &Path, args: &[&str]) -> Result<Vec<String>, Refusal> {
    let data = cwd
        .ancestors()
        .map(|above| above.join(".git"))
        .find(|data| data.symlink_metadata().is_ok());
    let own_folder = data.is_some_and(|data| {
        data.symlink_metadata().is_ok_and(|found| found.is_dir())
            && !data.join("commondir").exists()
    });
    if !own_folder {
        return Err(refuse(
            "git_refused",
            "the checkout's .git is not a folder of its own, so a fetch could write into another repository; nothing was fetched",
        ));
    }
    let options = rightkit_child_process::CaptureOptions::new()
        .stdout_cap(1024 * 1024)
        .stderr_cap(4096)
        .timeout(GIT_MAX);
    let asked = ["config", "--get-regexp", "--null", "--show-scope", "."];
    let output = rightkit_child_process::run_git_read(cwd, asked, &options)
        .map_err(|error| refuse("spawn_failed", format!("git could not start: {error}")))?;
    // Status 1: nothing is set.
    if output.timed_out || output.stdout.truncated || !matches!(output.status.code(), Some(0 | 1)) {
        return Err(refuse(
            "git_failed",
            format!(
                "git could not list its config: {}",
                String::from_utf8_lossy(&output.stderr.bytes).trim()
            ),
        ));
    }
    let listed = String::from_utf8_lossy(&output.stdout.bytes);
    let mut all: Vec<String> = fetch_settings(&listed)?
        .into_iter()
        .flat_map(|setting| ["-c".to_string(), setting])
        .collect();
    all.extend(
        [
            "fetch",
            "--no-recurse-submodules",
            // A `.git/FETCH_HEAD` planted as a link would have git overwrite the file it names.
            "--no-write-fetch-head",
            "--upload-pack=git-upload-pack",
        ]
        .map(str::to_string),
    );
    all.extend(args.iter().skip(1).map(|arg| arg.to_string()));
    Ok(all)
}

/// The settings the `fetch` runs under, from what `config --get-regexp --null --show-scope` listed.
fn fetch_settings(listed: &str) -> Result<Vec<String>, Refusal> {
    let (mut ssh, mut ask, mut helpers) = (None, None, Vec::new());
    let mut fields = listed.split('\0');
    while let (Some(scope), Some(setting)) = (fields.next(), fields.next()) {
        let (key, value) = match setting.split_once('\n') {
            Some((key, value)) => (key, Some(value.to_string())),
            None => (setting, None),
        };
        match scope {
            "local" | "worktree" if stops_a_fetch(key) => {
                return Err(refuse(
                    "git_refused",
                    format!(
                        "the checkout's own git config sets {key}, which could have the fetch start a program or write a file elsewhere; nothing was fetched"
                    ),
                ));
            }
            // Apple's git calls the scope of the settings that ship with Xcode `unknown`.
            "system" | "global" | "unknown" => match key {
                "core.sshcommand" => ssh = value,
                "core.askpass" => ask = value,
                // Also the ones for one address (`credential.<url>.helper`).
                _ if key.starts_with("credential.") && key.ends_with(".helper") => {
                    helpers.extend(value.map(|value| format!("{key}={value}")));
                }
                _ => {}
            },
            _ => {}
        }
    }
    let nowhere = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let mut settings = vec![
        format!("core.hooksPath={nowhere}"),
        "core.fsmonitor=false".to_string(),
        "core.alternateRefsCommand=true".to_string(),
        "gc.auto=0".to_string(),
        "maintenance.auto=false".to_string(),
        format!("core.sshCommand={}", ssh.as_deref().unwrap_or("ssh")),
        format!("core.askPass={}", ask.as_deref().unwrap_or_default()),
        // Empties every list, those for one address too; the user's own follow in their order.
        "credential.helper=".to_string(),
    ];
    settings.extend(helpers);
    Ok(settings)
}

/// `checkout` or `branch`, which run the filters the checkout's config names: sandboxed, so that they
/// write only in the checkout and have no network.
fn write_git(cwd: &Path, args: &[&str]) -> Result<(bool, String, String), Refusal> {
    let output = rightkit_sandbox::run_git_write(cwd, args, None, GIT_MAX).map_err(|error| {
        let code = match error.kind() {
            std::io::ErrorKind::NotFound => "git_missing",
            std::io::ErrorKind::PermissionDenied => "git_refused",
            _ => "spawn_failed",
        };
        refuse(code, format!("git could not start: {error}"))
    })?;
    if output.timed_out {
        return Err(refuse(
            "git_timed_out",
            format!("git {} took too long", args.join(" ")),
        ));
    }
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    Ok((
        output.status.is_some_and(|status| status.success()),
        text(&output.stdout),
        text(&output.stderr),
    ))
}

pub(crate) fn home() -> Option<PathBuf> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    rightkit_env::var_os(name)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn find_program(name: &str, path: &[PathBuf]) -> Option<PathBuf> {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    path.iter()
        .map(|dir| dir.join(&file))
        .find(|candidate| candidate.is_file())
}

fn string_param(params: &Value, key: &str) -> Option<String> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.trim().is_empty())
}

fn failed(code: &str, message: impl Into<String>) -> Phase {
    Phase::Failed {
        code: code.into(),
        message: message.into(),
    }
}

fn job_id_ok(id: &str) -> bool {
    id.starts_with("pr_") && !id.contains(['/', '\\', '.'])
}

fn pump<R: Read + Send + 'static>(
    job: Arc<Job>,
    mut reader: R,
    stderr: bool,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = [0u8; 16 * 1024];
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            let mut inner = lock(&job.inner);
            let used = inner.out.len() + inner.err.len();
            let room = (2 * STREAM_MAX).saturating_sub(used).min(n);
            if room < n {
                inner.cut = true;
            }
            let target = if stderr {
                &mut inner.err
            } else {
                &mut inner.out
            };
            target.extend_from_slice(&buf[..room]);
            drop(inner);
            job.changed.notify_all();
        }
    })
}

impl PeerRuns {
    pub const fn new(host: &'static dyn PeerHost) -> Self {
        PeerRuns {
            host,
            jobs: Mutex::new(Vec::new()),
            grants: Mutex::new(BTreeMap::new()),
        }
    }

    fn family(&self, caller: &str, target: &str, slug: &str) -> String {
        let words = self.host.words();
        format!(
            "{}{caller}:{target}:{}:{slug}",
            words.family_prefix, words.capability
        )
    }

    fn runs_dir(&self) -> Option<PathBuf> {
        self.host.state_root().map(|root| root.join("peer-runs"))
    }

    pub fn grants(&self) -> Value {
        let capability = self.host.words().capability;
        let list: Vec<Value> = lock(&self.grants)
            .iter()
            .map(|(caller, g)| {
                json!({
                    "callerDeviceId": caller,
                    "deviceId": caller,
                    "name": g.name,
                    "targetDeviceId": g.target,
                    "capability": capability,
                    "allowedRepos": g.repos,
                    "sinceSecs": g.since,
                })
            })
            .collect();
        json!({ "grants": list })
    }

    pub fn revoke(&self, caller: &str) -> Value {
        let grant = lock(&self.grants).remove(caller);
        let mut removed = 0;
        if let Some(grant) = grant {
            for slug in &grant.repos {
                removed += self
                    .host
                    .revoke_sessions(&self.family(caller, &grant.target, slug));
            }
        }
        self.host.record_security(
            "peer_run.grant_revoked",
            json!({ "device": short(caller), "removed": removed }),
        );
        json!({ "ok": true, "removed": removed })
    }

    fn environment(&self) -> (Vec<PathBuf>, Vec<(String, String)>) {
        let mut path = self.host.base_path();
        let mut vars: Vec<(String, String)> = KEPT_ENV
            .iter()
            .filter_map(|name| {
                rightkit_env::var_os(name)
                    .map(|v| (name.to_string(), v.to_string_lossy().into_owned()))
            })
            .collect();
        vars.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
        vars.push(("CI".into(), "1".into()));
        let env_file = self.host.words().env_file;
        let text = self
            .host
            .state_root()
            .and_then(|root| std::fs::read_to_string(root.join(env_file)).ok())
            .unwrap_or_default();
        let expand = |value: &str| match (value.strip_prefix("~/"), home()) {
            (Some(rest), Some(home)) => home.join(rest).to_string_lossy().into_owned(),
            _ => value.to_string(),
        };
        let mut prepend = Vec::new();
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(dir) = line.strip_prefix("PATH+=") {
                prepend.push(PathBuf::from(expand(dir.trim())));
            } else if let Some((key, value)) = line.split_once('=') {
                let key = key.trim();
                if !key.is_empty() && key != "PATH" {
                    vars.retain(|(k, _)| k != key);
                    vars.push((key.to_string(), expand(value.trim())));
                }
            }
        }
        prepend.append(&mut path);
        (prepend, vars)
    }

    fn command(&self, program: &Path, args: &[String], cwd: &Path) -> std::process::Command {
        let (path, vars) = self.environment();
        let mut command = rightkit_child_process::command_std(program);
        command
            .args(args)
            .env_clear()
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command.env("PATH", std::env::join_paths(&path).unwrap_or_default());
        for (key, value) in vars {
            command.env(key, value);
        }
        command
    }

    fn stop_child(&self, child: &mut std::process::Child) {
        stop_tree(child, |error| {
            self.host.warn(
                "peer_run.kill_failed",
                json!({ "error": error.to_string() }),
            )
        });
    }

    fn run_git(&self, cwd: &Path, args: &[&str]) -> Result<(bool, String, String), Refusal> {
        // These change the repository, which the read form refuses. The checkout's config may name
        // programs, so `checkout` and `branch` run sandboxed, and `fetch`, which needs the network
        // and the user's credentials, runs with those settings overridden.
        match args.first() {
            Some(&"fetch") => {
                let args = fetch_arguments(cwd, args)?;
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                return self.run_preparation("git", cwd, &args, &FETCH_ENV).map_err(
                    |(code, message)| match code.as_str() {
                        "git_timed_out" => (code, "git fetch took too long".to_string()),
                        _ => (code, message),
                    },
                );
            }
            Some(&("checkout" | "branch")) => return write_git(cwd, args),
            _ => {}
        }
        // The checkout's config may name programs; a read must start none of them.
        let options = rightkit_child_process::CaptureOptions::new()
            .stdout_cap(1024 * 1024)
            .stderr_cap(64 * 1024)
            .timeout(GIT_MAX);
        let output =
            rightkit_child_process::run_git_read(cwd, args, &options).map_err(|error| {
                let code = match error.kind() {
                    std::io::ErrorKind::NotFound => "git_missing",
                    _ => "spawn_failed",
                };
                (code.to_string(), format!("git could not start: {error}"))
            })?;
        if output.timed_out {
            return Err((
                "git_timed_out".to_string(),
                format!("git {} took too long", args.join(" ")),
            ));
        }
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        Ok((
            output.status.success(),
            text(&output.stdout.bytes),
            text(&output.stderr.bytes),
        ))
    }

    fn run_preparation(
        &self,
        name: &str,
        cwd: &Path,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> Result<(bool, String, String), Refusal> {
        let (path, _) = self.environment();
        let program = find_program(name, &path).ok_or_else(|| {
            (
                format!("{name}_missing"),
                format!("{name} is not in the fixed PATH on this computer"),
            )
        })?;
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let mut cmd = self.command(&program, &args, cwd);
        for (key, value) in env {
            cmd.env(key, value);
        }
        let mut child = cmd.spawn().map_err(|e| {
            (
                "spawn_failed".to_string(),
                format!("{name} could not start: {e}"),
            )
        })?;
        let out = child
            .stdout
            .take()
            .map(|s| rightkit_child_process::OutputCapture::capture(s, 1024 * 1024));
        let err = child
            .stderr
            .take()
            .map(|s| rightkit_child_process::OutputCapture::capture(s, 64 * 1024));
        let status = rightkit_wait::named("preparing a peer job").poll_until(
            Instant::now() + GIT_MAX,
            Duration::from_millis(50),
            || child.try_wait().ok().flatten(),
        );
        if status.is_none() {
            self.stop_child(&mut child);
            return Err((
                format!("{name}_timed_out"),
                format!("{name} {} took too long", args.join(" ")),
            ));
        }
        let text = |c: Option<rightkit_child_process::OutputCapture>| {
            c.map(|mut c| {
                String::from_utf8_lossy(&c.finish_within(Duration::from_secs(2)).bytes).into_owned()
            })
            .unwrap_or_default()
        };
        Ok((status.is_some_and(|s| s.success()), text(out), text(err)))
    }

    fn resolve_repo(&self, slug: &str) -> Result<(String, PathBuf), Refusal> {
        let wanted = slug.to_ascii_lowercase();
        let mut exact = Vec::new();
        let mut by_name = Vec::new();
        for root in self.host.repo_roots()? {
            let Ok((true, url, _)) = self.run_git(&root, &["remote", "get-url", "origin"]) else {
                continue;
            };
            let Some(found) = repo_slug(&url) else {
                continue;
            };
            let folder = root
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if found == wanted {
                exact.push((found, root));
            } else if !wanted.contains('/')
                && (folder == wanted || found.ends_with(&format!("/{wanted}")))
            {
                by_name.push((found, root));
            }
        }
        let pick = if exact.is_empty() { by_name } else { exact };
        match pick.as_slice() {
            [(found, root)] => {
                let root = self
                    .host
                    .canonical(root)
                    .ok_or_else(|| refuse("bad_repo", "the registered folder is gone"))?;
                Ok((found.clone(), root))
            }
            [] => Err(refuse(
                "unknown_repo",
                format!("no repository registered on this computer has the slug {slug}"),
            )),
            _ => Err(refuse(
                "ambiguous_repo",
                format!("more than one registered repository matches {slug}; give owner/name"),
            )),
        }
    }

    /// `op` is `submit`, `wait` or `withdraw`. `via` is the caller the device link authenticated; without one the call is
    /// refused.
    pub fn serve(
        &'static self,
        params: &Value,
        machine: &str,
        own_id: &str,
        via: Option<Via<'_>>,
    ) -> Result<Value, Refusal> {
        let Some(via) = via else {
            return Err(refuse("bad_request", self.host.words().from_peer_only));
        };
        match params.get("op").and_then(Value::as_str) {
            Some("submit") => self.submit(params, machine, own_id, via),
            Some("wait") => self.wait(params, via),
            Some("withdraw") => self.withdraw(params, via),
            _ => Err(refuse("bad_request", "`op` is submit, wait or withdraw")),
        }
    }

    fn submit(
        &'static self,
        params: &Value,
        machine: &str,
        own_id: &str,
        via: Via<'_>,
    ) -> Result<Value, Refusal> {
        let host = self.host;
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
        // The job's slices below take a program and a subcommand; a shorter list cannot run.
        if argv.len() < 2 {
            return Err(refuse(
                "bad_request",
                "`argv` needs a program and a subcommand",
            ));
        }
        let commit = string_param(params, "commit")
            .filter(|c| is_commit_sha(c))
            .ok_or_else(|| {
                refuse(
                    "bad_request",
                    "--commit is the full 40-character lowercase SHA",
                )
            })?;
        let branch = string_param(params, "branch")
            .filter(|b| branch_ok(b, ARG_BYTES_MAX))
            .ok_or_else(|| refuse("bad_request", "--branch is the branch name on origin"))?;
        let slug = string_param(params, "repo")
            .ok_or_else(|| refuse("bad_request", "--repo is a repository slug (owner/name)"))?;
        let (slug, root) = self.resolve_repo(&slug)?;
        host.plan(&argv, &root, None)?;
        let cwd = match string_param(params, "subdir") {
            None => root.clone(),
            Some(sub) => {
                if !plain_arg(&sub, ARG_BYTES_MAX) {
                    return Err(refuse(
                        "bad_repo",
                        "--subdir is a relative folder inside the repository",
                    ));
                }
                host.canonical(&root.join(&sub))
                    .filter(|p| p.is_dir() && p.starts_with(&root))
                    .ok_or_else(|| {
                        refuse(
                            "bad_repo",
                            "--subdir is an existing folder inside the repository (a link that leaves it is refused)",
                        )
                    })?
            }
        };
        self.sweep();
        let open = lock(&self.jobs)
            .iter()
            .filter(|j| j.caller == via.device_id && lock(&j.settled).is_none())
            .count();
        if open >= OPEN_PER_DEVICE {
            return Err(refuse(
                "busy",
                "two jobs from that computer are already open here",
            ));
        }
        let family = self.family(via.device_id, own_id, &slug);
        let granted = host.session_active(&family);
        let phase = if granted {
            Phase::Preparing
        } else {
            let summary = host.grant_summary(via.name, &slug, machine, &argv, &branch, &commit);
            let approval = host.request_grant(&family, &summary)?;
            Phase::AwaitingGrant { approval, summary }
        };
        let awaiting = matches!(phase, Phase::AwaitingGrant { .. });
        let id = format!("pr_{}", host.new_id().replace('-', ""));
        let job = Arc::new(Job {
            id: id.clone(),
            caller: via.device_id.to_string(),
            caller_name: via.name.to_string(),
            family,
            slug,
            root,
            cwd,
            branch,
            commit,
            argv,
            created: Instant::now(),
            settled: Mutex::new(None),
            withdrawn: AtomicBool::new(false),
            inner: Mutex::new(Inner {
                phase,
                out: Vec::new(),
                err: Vec::new(),
                cut: false,
            }),
            changed: Condvar::new(),
        });
        lock(&self.jobs).push(job.clone());
        host.record_security(
            "peer_run.requested",
            json!({
                "id": short(&id),
                "device": short(via.device_id),
                "repo": job.slug,
                "job": job.argv[..2].join(" "),
                "commit": &job.commit[..12],
                "granted": granted,
            }),
        );
        let worker = job.clone();
        let target = own_id.to_string();
        if let Err(error) = std::thread::Builder::new()
            .name("peer-run".into())
            .spawn(move || self.work(&worker, &target))
        {
            self.settle(&job, failed("spawn_failed", error.to_string()));
        }
        Ok(json!({ "id": id, "machine": machine, "awaitingGrant": awaiting }))
    }

    fn sweep(&self) {
        lock(&self.jobs).retain(|j| lock(&j.settled).is_none_or(|at| at.elapsed() < KEEP));
        let Some(dir) = self.runs_dir() else { return };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > RUNS_KEPT);
            if old && entry.path().is_file() {
                self.host
                    .note_io("peer_run.sweep", std::fs::remove_file(entry.path()));
            }
        }
    }

    fn find(&self, id: &str, via: Via<'_>) -> Option<Arc<Job>> {
        lock(&self.jobs)
            .iter()
            .find(|j| j.id == id && j.caller == via.device_id)
            .cloned()
    }

    fn settle(&self, job: &Job, phase: Phase) {
        let (outcome, exit_code) = match &phase {
            Phase::Finished {
                timed_out: true,
                exit_code,
            } => ("timed_out".to_string(), json!(exit_code)),
            Phase::Finished { exit_code, .. } => ("ran".to_string(), json!(exit_code)),
            Phase::Failed { code, .. } => (code.clone(), Value::Null),
            _ => ("unknown".to_string(), Value::Null),
        };
        lock(&job.inner).phase = phase;
        *lock(&job.settled) = Some(Instant::now());
        job.changed.notify_all();
        self.activity(
            &job.caller_name,
            &outcome,
            [&job.argv[..2].join(" "), &job.slug, &job.commit],
            exit_code,
            u64::try_from(job.created.elapsed().as_millis()).unwrap_or(u64::MAX),
        );
    }

    fn activity(
        &self,
        caller: &str,
        outcome: &str,
        [job, repo, commit]: [&str; 3],
        exit_code: Value,
        waited_ms: u64,
    ) {
        let words = self.host.words();
        self.host.append_activity(&json!({
            "v": 1,
            "event_id": self.host.new_id(),
            "at": now_secs(),
            "client": format!("{caller} over the device link").chars().take(64).collect::<String>(),
            "origin": words.origin,
            "tool": words.tool,
            "outcome": outcome,
            "job": job,
            "repo": repo,
            "commit": commit.chars().take(12).collect::<String>(),
            "exitCode": exit_code,
            "waitedMs": waited_ms,
        }));
    }

    fn note(&self, job: &Job, text: &str) {
        let command = self.host.words().command;
        lock(&job.inner)
            .err
            .extend_from_slice(format!("[{command}] {text}\n").as_bytes());
        job.changed.notify_all();
    }

    fn work(&self, job: &Arc<Job>, target: &str) {
        let host = self.host;
        let waiting = match &lock(&job.inner).phase {
            Phase::AwaitingGrant { approval, .. } => Some(approval.clone()),
            _ => None,
        };
        if let Some(approval) = waiting {
            let deadline = Instant::now() + host.pending_valid() + Duration::from_secs(30);
            let verdict = rightkit_wait::named("the owner's answer to a peer-run grant")
                .poll_until(deadline, Duration::from_millis(500), || {
                    if job.withdrawn.load(Ordering::SeqCst) {
                        return Some("withdrawn");
                    }
                    match host.approval_state(&approval) {
                        Ok(state) if state == "approved" => Some("approved"),
                        Ok(state) if state == "pending" => None,
                        Ok(state) if state == "denied" => Some("denied"),
                        _ => Some("expired"),
                    }
                })
                .unwrap_or("expired");
            if verdict != "approved" {
                let message = match verdict {
                    "denied" => {
                        "the owner declined to let that computer run release jobs here; nothing ran"
                    }
                    "withdrawn" => "the job was withdrawn; nothing ran",
                    _ => "nobody approved the grant in time; nothing ran",
                };
                self.settle(job, failed(verdict, message));
                return;
            }
            let mut grants = lock(&self.grants);
            let grant = grants.entry(job.caller.clone()).or_insert_with(|| Grant {
                name: job.caller_name.clone(),
                target: target.to_string(),
                repos: BTreeSet::new(),
                since: now_secs(),
            });
            grant.repos.insert(job.slug.clone());
            drop(grants);
            host.record_security(
                "peer_run.granted",
                json!({ "device": short(&job.caller), "repo": job.slug, "capability": host.words().capability }),
            );
            lock(&job.inner).phase = Phase::Preparing;
            job.changed.notify_all();
        } else if !host.session_active(&job.family) {
            self.settle(
                job,
                failed(
                    "not_granted",
                    "the grant ended before the job started; nothing ran",
                ),
            );
            return;
        }
        if let Err((code, message)) = self.prepare(job) {
            self.settle(job, failed(&code, message));
            return;
        }
        if job.withdrawn.load(Ordering::SeqCst) {
            self.settle(
                job,
                failed("withdrawn", "the job was withdrawn before it started"),
            );
            return;
        }
        let phase = self.run(job);
        if matches!(phase, Phase::Detached) {
            lock(&job.inner).phase = Phase::Detached;
            *lock(&job.settled) = Some(Instant::now());
            job.changed.notify_all();
            return;
        }
        self.settle(job, phase);
    }

    fn prepare(&self, job: &Job) -> Result<(), Refusal> {
        check_out_exact(
            &Checkout {
                root: &job.root,
                branch: &job.branch,
                commit: &job.commit,
            },
            |path| self.host.canonical(path),
            |args| self.run_git(&job.root, args),
            |text| self.note(job, text),
        )?;
        self.note(
            job,
            &format!(
                "HEAD is refs/heads/{} at {}; running {}",
                job.branch,
                job.commit,
                job.argv.join(" ")
            ),
        );
        Ok(())
    }

    fn program_for(&self, plan: &Plan) -> Result<(PathBuf, Vec<String>), Phase> {
        let (path, _) = self.environment();
        let env_file = self.host.words().env_file;
        let missing = |name: &str| {
            failed(
                "program_not_found",
                format!(
                    "{name} is not in the fixed PATH here; add its folder with PATH+= in {env_file}"
                ),
            )
        };
        let program = find_program(plan.program, &path).ok_or_else(|| missing(plan.program))?;
        Ok((program, plan.args.clone()))
    }

    fn run(&self, job: &Arc<Job>) -> Phase {
        let host = self.host;
        if host.canonical(&job.cwd).as_deref() != Some(job.cwd.as_path())
            || !job.cwd.starts_with(&job.root)
            || !job.cwd.is_dir()
        {
            return failed("bad_repo", "the selected folder changed during checkout");
        }
        let site = JobSite {
            cwd: &job.cwd,
            repo: &job.slug,
            commit: &job.commit,
        };
        let plan = match host.plan(&job.argv, &job.root, Some(site)) {
            Ok(plan) => plan,
            Err((code, message)) => return failed(&code, message),
        };
        let (program, args) = match self.program_for(&plan) {
            Ok(found) => found,
            Err(phase) => return phase,
        };
        if let Some(before) = &plan.before {
            match self.run_preparation(before.program, &job.root, before.args, before.env) {
                Ok((true, _, _)) => {}
                Ok((false, out, err)) => {
                    return failed(
                        before.refused_code,
                        format!("{}{out}{err}", before.refused_prefix),
                    );
                }
                Err((code, message)) => return failed(&code, message),
            }
        }
        if plan.detached {
            return match self.start_runner(job, &program, &args) {
                Ok(()) => Phase::Detached,
                Err((code, message)) => failed(&code, message),
            };
        }
        // The owned child ends its whole tree, also after the direct child has exited.
        let owned = rightkit_child_process::OwnedCommand::from_command(
            self.command(&program, &args, &job.cwd),
        );
        let spawned = owned.spawn().and_then(|child| {
            let exit = child.process_handle()?;
            Ok((child, exit))
        });
        let (mut child, exit) = match spawned {
            Ok(spawned) => spawned,
            Err(e) => {
                return failed(
                    "spawn_failed",
                    format!("{} could not start: {e}", plan.label),
                )
            }
        };
        lock(&job.inner).phase = Phase::Running;
        job.changed.notify_all();
        let readers: Vec<_> = [
            child.take_stdout().map(|s| pump(job.clone(), s, false)),
            child.take_stderr().map(|s| pump(job.clone(), s, true)),
        ]
        .into_iter()
        .flatten()
        .collect();
        // The exit is watched without reaping, so that what the child left running can still be ended.
        let waited = rightkit_wait::named("a peer job to exit").poll_until(
            Instant::now() + RUN_MAX,
            Duration::from_millis(100),
            || {
                if job.withdrawn.load(Ordering::SeqCst) {
                    return Some(());
                }
                match exit.wait_exited_timeout(Duration::ZERO) {
                    Ok(false) => None,
                    Ok(true) | Err(_) => Some(()),
                }
            },
        );
        let timed_out = waited.is_none();
        let status = match child.terminate_tree() {
            Ok(status) => Some(status),
            Err(error) => {
                host.warn(
                    "peer_run.kill_failed",
                    json!({ "error": error.to_string() }),
                );
                None
            }
        };
        // Something that left the group may still hold a pipe: the job does not wait for it.
        let ended = Instant::now();
        while readers.iter().any(|reader| !reader.is_finished()) && ended.elapsed() < DRAIN_MAX {
            std::thread::sleep(Duration::from_millis(20));
        }
        for reader in readers {
            if reader.is_finished() && reader.join().is_err() {
                host.warn("peer_run.reader_panicked", json!({}));
            }
        }
        if job.withdrawn.load(Ordering::SeqCst) && !timed_out {
            return failed("withdrawn", "the job was withdrawn and stopped");
        }
        Phase::Finished {
            exit_code: status.and_then(|s| s.code()),
            timed_out,
        }
    }

    fn start_runner(&self, job: &Job, program: &Path, args: &[String]) -> Result<(), Refusal> {
        let words = self.host.words();
        let io = |what: &str, e: &dyn std::fmt::Display| {
            ("runner_failed".to_string(), format!("{what}: {e}"))
        };
        let dir = self
            .runs_dir()
            .ok_or_else(|| ("runner_failed".to_string(), "no state folder".to_string()))?;
        std::fs::create_dir_all(&dir).map_err(|e| io("the runs folder", &e))?;
        let exe = std::env::current_exe().map_err(|e| io("this program", &e))?;
        let copy = dir.join(if cfg!(windows) {
            format!("runner-{}.exe", job.id)
        } else {
            format!("runner-{}", job.id)
        });
        // Streamed: the program is never held in memory whole.
        rightkit_fs::atomic_write_with(&copy, rightkit_fs::AtomicOptions::default(), |out| {
            let mut source = std::fs::File::open(&exe)?;
            std::io::copy(&mut source, out).map(drop)
        })
        .map_err(|e| io("copying the runner", &e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&copy, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| io("marking the runner executable", &e))?;
        }
        let (path, vars) = self.environment();
        let app = self.host.self_target(&job.argv, &job.root);
        let spec = json!({
            "id": job.id,
            "caller": job.caller,
            "callerName": job.caller_name,
            "repo": job.slug,
            "commit": job.commit,
            "job": job.argv[..2].join(" "),
            "program": program,
            "args": args,
            "cwd": job.cwd,
            "path": path,
            "env": vars,
            "app": app.as_ref().map(|(root, main)| json!({ "root": root, "main": main })),
        });
        let (out, err) = {
            let inner = lock(&job.inner);
            (inner.out.clone(), inner.err.clone())
        };
        rightkit_fs::atomic_write(&dir.join(format!("{}.out", job.id)), &out)
            .map_err(|e| io("writing the output", &e))?;
        rightkit_fs::atomic_write(&dir.join(format!("{}.err", job.id)), &err)
            .map_err(|e| io("writing the output", &e))?;
        let spec_path = dir.join(format!("{}.spec.json", job.id));
        rightkit_fs::atomic_write_private(&spec_path, spec.to_string().as_bytes())
            .map_err(|e| io("writing the job", &e))?;
        let mut command = rightkit_child_process::command_std(&copy);
        command
            .arg(words.runner_flag)
            .arg(&spec_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        rightkit_child_process::OwnedCommand::from_command(command)
            .spawn_uncontained_detached_strict()
            .map_err(|e| io(&format!("starting the runner outside {}", words.app), &e))?;
        self.host.record_security(
            "peer_run.detached",
            json!({ "id": short(&job.id), "selfTarget": app.is_some() }),
        );
        Ok(())
    }

    fn processes_under(&self, root: &Path) -> Vec<rightkit_child_process::AdoptedIdentity> {
        let (program, args): (&str, &[&str]) = if cfg!(windows) {
            ("tasklist", &["/FO", "CSV", "/NH"])
        } else {
            ("ps", &["-axo", "pid="])
        };
        let (path, _) = self.environment();
        let Some(program) = find_program(program, &path) else {
            return Vec::new();
        };
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let Ok(output) = self.command(&program, &args, root).output() else {
            return Vec::new();
        };
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let pids = text.lines().filter_map(|line| {
            let field = if cfg!(windows) {
                line.split("\",\"").nth(1)?.to_string()
            } else {
                line.trim().to_string()
            };
            field
                .parse::<u32>()
                .ok()
                .and_then(std::num::NonZeroU32::new)
        });
        pids.filter(|pid| pid.get() != std::process::id())
            .filter_map(|pid| {
                rightkit_child_process::AdoptedProcess::new(pid)
                    .identity()
                    .ok()
                    .flatten()
            })
            .filter(|identity| identity.exe().is_some_and(|exe| exe.starts_with(root)))
            .collect()
    }

    fn stop_app(&self, root: &Path, main: &Path, log: &mut std::fs::File) {
        use std::io::Write;
        let words = self.host.words();
        let running = self.processes_under(root);
        for identity in running.iter().filter(|i| i.exe() == Some(main)) {
            let quit = identity.quit_gracefully(STOP_WAIT).unwrap_or(false);
            self.host.note_io(
                "peer_run.log",
                writeln!(
                    log,
                    "[{}] asked {} ({}) to quit: {}",
                    words.command,
                    words.app,
                    identity.pid(),
                    if quit { "quit" } else { "still running" }
                ),
            );
        }
        let deadline = Instant::now() + STOP_WAIT;
        let left = rightkit_wait::named(words.quit_wait).poll_until(
            deadline,
            Duration::from_secs(1),
            || {
                let left = self.processes_under(root);
                left.is_empty().then_some(())
            },
        );
        if left.is_none() {
            for identity in self.processes_under(root) {
                self.host.note_io(
                    "peer_run.log",
                    writeln!(
                        log,
                        "[{}] stopping {} ({})",
                        words.command,
                        identity
                            .exe()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default(),
                        identity.pid()
                    ),
                );
                if identity.terminate_tree(Duration::from_secs(5)).is_err() {
                    self.host.note_io(
                        "peer_run.log",
                        writeln!(log, "[{}] could not stop {}", words.command, identity.pid()),
                    );
                }
            }
        }
    }

    fn relaunch_app(&self, root: &Path, main: &Path, log: &mut std::fs::File) {
        use std::io::Write;
        if self
            .processes_under(root)
            .iter()
            .any(|i| i.exe() == Some(main))
        {
            return;
        }
        let words = self.host.words();
        let mut command = if cfg!(windows) {
            rightkit_child_process::command_std(main)
        } else {
            let mut open = rightkit_child_process::command_std("/usr/bin/open");
            open.arg(root);
            open
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let started = rightkit_child_process::OwnedCommand::from_command(command)
            .spawn_uncontained_detached();
        self.host.note_io(
            "peer_run.log",
            writeln!(
                log,
                "[{}] relaunching {}: {}",
                words.command,
                words.app,
                if started.is_ok() { "started" } else { "failed" }
            ),
        );
    }

    /// The detached copy's whole run, from the job file [`PeerRuns`] wrote. Answers the process exit code.
    pub fn runner_main(&self, spec_path: &Path) -> i32 {
        let Ok(text) = std::fs::read_to_string(spec_path) else {
            return 2;
        };
        let Ok(spec) = serde_json::from_str::<Value>(&text) else {
            return 2;
        };
        let Some(dir) = spec_path.parent() else {
            return 2;
        };
        let id = spec["id"].as_str().unwrap_or_default().to_string();
        if !job_id_ok(&id) {
            return 2;
        }
        let open = |name: String| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join(name))
        };
        let (Ok(out), Ok(mut err)) = (open(format!("{id}.out")), open(format!("{id}.err"))) else {
            return 2;
        };
        let app = spec["app"]["root"]
            .as_str()
            .zip(spec["app"]["main"].as_str())
            .map(|(r, m)| (PathBuf::from(r), PathBuf::from(m)));
        if let Some((root, main)) = &app {
            self.stop_app(root, main, &mut err);
        }
        let strings = |v: &Value| -> Vec<String> {
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut command =
            rightkit_child_process::command_std(spec["program"].as_str().unwrap_or_default());
        command
            .args(strings(&spec["args"]))
            .env_clear()
            .current_dir(spec["cwd"].as_str().unwrap_or("."))
            .stdin(Stdio::null());
        command.env(
            "PATH",
            std::env::join_paths(strings(&spec["path"])).unwrap_or_default(),
        );
        for pair in spec["env"].as_array().into_iter().flatten() {
            if let (Some(k), Some(v)) = (pair[0].as_str(), pair[1].as_str()) {
                command.env(k, v);
            }
        }
        let (exit_code, timed_out, started) = match (out.try_clone(), err.try_clone()) {
            (Ok(o), Ok(e)) => {
                command.stdout(o).stderr(e);
                match command.spawn() {
                    Ok(mut child) => {
                        let stop_file = dir.join(format!("{id}.stop"));
                        let waited = rightkit_wait::named("a detached peer job").poll_until(
                            Instant::now() + RUN_MAX,
                            Duration::from_millis(250),
                            || {
                                if stop_file.exists() {
                                    return Some(None);
                                }
                                child.try_wait().ok().flatten().map(Some)
                            },
                        );
                        match waited {
                            Some(Some(status)) => (status.code(), false, true),
                            Some(None) => {
                                self.stop_child(&mut child);
                                (child.wait().ok().and_then(|s| s.code()), false, true)
                            }
                            None => {
                                self.stop_child(&mut child);
                                (child.wait().ok().and_then(|s| s.code()), true, true)
                            }
                        }
                    }
                    Err(_) => (None, false, false),
                }
            }
            _ => (None, false, false),
        };
        let installed = app.as_ref().and_then(|(root, main)| {
            self.relaunch_app(root, main, &mut err);
            sha256_file(main).ok()
        });
        let receipt = json!({
            "id": id,
            "exitCode": exit_code,
            "timedOut": timed_out,
            "started": started,
            "installedSha256": installed,
            "finishedSecs": now_secs(),
        });
        if rightkit_fs::atomic_write(
            &dir.join(format!("{id}.json")),
            receipt.to_string().as_bytes(),
        )
        .is_err()
        {
            return 1;
        }
        0
    }

    fn read_output(&self, path: &Path, from: u64) -> Vec<u8> {
        read_from(path, from, CHUNK_MAX, |error| {
            self.host.note_io("peer_run.read", Err(error))
        })
    }

    fn wait_detached(
        &self,
        id: &str,
        via: Via<'_>,
        out_at: u64,
        err_at: u64,
        ms: u64,
    ) -> Result<Value, Refusal> {
        let dir = self
            .runs_dir()
            .ok_or_else(|| refuse("unknown_request", "no state folder"))?;
        let spec: Value = std::fs::read_to_string(dir.join(format!("{id}.spec.json")))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .filter(|s: &Value| s["caller"] == via.device_id)
            .ok_or_else(|| refuse("unknown_request", "no such peer job (it may have expired)"))?;
        let receipt_path = dir.join(format!("{id}.json"));
        let out_path = dir.join(format!("{id}.out"));
        let err_path = dir.join(format!("{id}.err"));
        let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        rightkit_wait::named("a detached peer job's output").poll_until(
            Instant::now() + Duration::from_millis(ms),
            Duration::from_millis(200),
            || {
                (receipt_path.exists() || size(&out_path) > out_at || size(&err_path) > err_at)
                    .then_some(())
            },
        );
        let receipt: Option<Value> = std::fs::read_to_string(&receipt_path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok());
        let out = self.read_output(&out_path, out_at);
        let err = self.read_output(&err_path, err_at);
        let done = receipt.is_some();
        let (stdout, out_used) = chunk(&out, 0, done, CHUNK_MAX);
        let (stderr, err_used) = chunk(&err, 0, done, CHUNK_MAX);
        let out_next = out_at + out_used as u64;
        let err_next = err_at + err_used as u64;
        let drained = out_next >= size(&out_path) && err_next >= size(&err_path);
        let mut answer = json!({
            "stdout": stdout,
            "stderr": stderr,
            "outOffset": out_next,
            "errOffset": err_next,
            "cut": false,
            "detached": true,
            "state": "running",
        });
        if let (Some(receipt), true) = (receipt, drained) {
            answer["state"] = json!("finished");
            answer["exitCode"] = receipt["exitCode"].clone();
            answer["timedOut"] = receipt["timedOut"].clone();
            answer["installedSha256"] = receipt["installedSha256"].clone();
            let audited = dir.join(format!("{id}.audited"));
            if !audited.exists() && rightkit_fs::atomic_write(&audited, b"1").is_ok() {
                self.activity(
                    spec["callerName"].as_str().unwrap_or_default(),
                    if receipt["timedOut"] == true {
                        "timed_out"
                    } else {
                        "ran"
                    },
                    [
                        spec["job"].as_str().unwrap_or_default(),
                        spec["repo"].as_str().unwrap_or_default(),
                        spec["commit"].as_str().unwrap_or_default(),
                    ],
                    receipt["exitCode"].clone(),
                    0,
                );
            }
        }
        Ok(answer)
    }

    fn wait(&self, params: &Value, via: Via<'_>) -> Result<Value, Refusal> {
        let id =
            string_param(params, "id").ok_or_else(|| refuse("bad_request", "`id` is required"))?;
        if !job_id_ok(&id) {
            return Err(refuse("bad_request", "not a peer job id"));
        }
        let out_at = params.get("outOffset").and_then(Value::as_u64).unwrap_or(0);
        let err_at = params.get("errOffset").and_then(Value::as_u64).unwrap_or(0);
        let ms = params
            .get("waitMs")
            .and_then(Value::as_u64)
            .unwrap_or(WAIT_MAX_MS)
            .min(WAIT_MAX_MS);
        let Some(job) = self
            .find(&id, via)
            .filter(|j| !matches!(lock(&j.inner).phase, Phase::Detached))
        else {
            return self.wait_detached(&id, via, out_at, err_at, ms);
        };
        let guard = lock(&job.inner);
        let (inner, _) = job
            .changed
            .wait_timeout_while(guard, Duration::from_millis(ms), |i| {
                i.out.len() as u64 <= out_at
                    && i.err.len() as u64 <= err_at
                    && matches!(
                        i.phase,
                        Phase::AwaitingGrant { .. } | Phase::Preparing | Phase::Running
                    )
            })
            .unwrap_or_else(|e| e.into_inner());
        let done = matches!(inner.phase, Phase::Finished { .. } | Phase::Failed { .. });
        let (stdout, out_next) = chunk(&inner.out, out_at as usize, done, CHUNK_MAX);
        let (stderr, err_next) = chunk(&inner.err, err_at as usize, done, CHUNK_MAX);
        let drained = out_next >= inner.out.len() && err_next >= inner.err.len();
        let mut answer = json!({
            "stdout": stdout,
            "stderr": stderr,
            "outOffset": out_next,
            "errOffset": err_next,
            "cut": inner.cut,
        });
        answer["state"] = match &inner.phase {
            Phase::AwaitingGrant { .. } => json!("awaiting_grant"),
            Phase::Preparing | Phase::Running | Phase::Detached => json!("running"),
            _ if !drained => json!("running"),
            Phase::Finished {
                exit_code,
                timed_out,
            } => {
                answer["exitCode"] = json!(exit_code);
                answer["timedOut"] = json!(timed_out);
                json!("finished")
            }
            Phase::Failed { code, message } => {
                answer["code"] = json!(code);
                answer["message"] = json!(message);
                json!("refused")
            }
        };
        Ok(answer)
    }

    fn withdraw(&self, params: &Value, via: Via<'_>) -> Result<Value, Refusal> {
        let id =
            string_param(params, "id").ok_or_else(|| refuse("bad_request", "`id` is required"))?;
        if !job_id_ok(&id) {
            return Err(refuse("bad_request", "not a peer job id"));
        }
        if let Some(job) = self.find(&id, via) {
            job.withdrawn.store(true, Ordering::SeqCst);
            if let Phase::AwaitingGrant { approval, summary } = &lock(&job.inner).phase {
                if let Err((code, _)) = self.host.decline_grant(&job.family, approval, summary) {
                    self.host
                        .warn("peer_run.withdraw_failed", json!({ "code": code }));
                }
            }
        }
        if let Some(dir) = self.runs_dir() {
            let owned = std::fs::read_to_string(dir.join(format!("{id}.spec.json")))
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .is_some_and(|s| s["caller"] == via.device_id);
            if owned {
                self.host.note_io(
                    "peer_run.withdraw",
                    rightkit_fs::atomic_write(&dir.join(format!("{id}.stop")), b"1")
                        .map_err(|e| std::io::Error::other(e.to_string())),
                );
            }
        }
        Ok(json!({ "ok": true }))
    }
}

/// The host's values for [`release_plan`].
pub struct ReleasePolicy {
    pub args_max: usize,
    pub arg_bytes_max: usize,
    /// Run before `gate build`.
    pub build_intent: fn() -> Preparation,
    pub canonical: fn(&Path) -> Option<PathBuf>,
}

/// The release job family: `gate preflight`, `gate build` (with `--to package`) and `right-package`, which signs and packs
/// a built app and sends nothing to customers. Its paths stay in the checkout and its commit is the job's. The tools that
/// upload or publish (`right-upload`, `right-publish`, `right-testflight`) are not in the family.
pub fn release_plan(
    argv: &[String],
    root: &Path,
    site: Option<JobSite<'_>>,
    policy: &ReleasePolicy,
) -> Result<Plan, Refusal> {
    let refused = |why: &str| {
        (
            "job_refused".to_string(),
            format!("{why}; peer run takes gate preflight|build and right-package --app APP --out FOLDER [--check] right-package.json"),
        )
    };
    if argv.len() < 2 || argv.len() > policy.args_max {
        return Err(refused("the job needs a program and a subcommand"));
    }
    if let Some(bad) = argv.iter().find(|a| !plain_arg(a, policy.arg_bytes_max)) {
        return Err(refused(&format!(
            "the argument {bad:?} is not a plain flag or value (no absolute paths, no ..)"
        )));
    }
    match (argv[0].as_str(), argv[1].as_str()) {
        ("gate", "preflight" | "build") => {
            let mut rest = argv[2..].iter();
            while let Some(arg) = rest.next() {
                match arg.as_str() {
                    "--workspace" | "--to" => {
                        if rest.next().is_none_or(|v| v.starts_with('-')) {
                            return Err(refused(&format!("{arg} needs a value")));
                        }
                    }
                    "--json" | "--dry-run" | "." => {}
                    other => {
                        return Err(refused(&format!(
                            "gate {} does not take {other} here (the commit is set by --commit, and --detach would hide the exit code)",
                            argv[1]
                        )))
                    }
                }
            }
            Ok(Plan {
                label: "gate",
                program: "gate",
                args: argv[1..].to_vec(),
                detached: false,
                before: (argv[1] == "build").then(policy.build_intent),
            })
        }
        ("right-package", _) => {
            // Without a site only the words are checked: the checkout does not exist yet.
            let inside = |value: &str, made: bool| -> Result<String, Refusal> {
                let Some(job) = &site else {
                    return Ok(value.to_string());
                };
                let path = job.cwd.join(value);
                // The folder to make is not there yet, so the folder it goes in is the one that is resolved.
                let found = match (made, path.parent(), path.file_name()) {
                    (false, ..) => (policy.canonical)(&path),
                    (true, Some(parent), Some(name)) if !path.exists() => {
                        (policy.canonical)(parent).map(|parent| parent.join(name))
                    }
                    _ => None,
                };
                found
                    .filter(|p| p.starts_with(root) && p != root)
                    .map(|p| p.to_string_lossy().into_owned())
                    .ok_or_else(|| {
                        refused(&format!(
                            "{value} must be {} inside the checkout",
                            if made { "a new folder" } else { "there," }
                        ))
                    })
            };
            let (mut app, mut out, mut settings, mut check) = (None, None, None, false);
            let mut rest = argv[1..].iter();
            while let Some(arg) = rest.next() {
                let slot = match arg.as_str() {
                    "--check" => {
                        check = true;
                        continue;
                    }
                    "--app" => &mut app,
                    "--out" => &mut out,
                    file if file.ends_with(".json") && !file.starts_with('-') => {
                        if settings.replace(inside(file, false)?).is_some() {
                            return Err(refused("right-package takes one settings file"));
                        }
                        continue;
                    }
                    other => {
                        return Err(refused(&format!(
                            "right-package does not take {other} here (the commit is the job's)"
                        )))
                    }
                };
                let value = rest
                    .next()
                    .filter(|v| !v.starts_with('-'))
                    .ok_or_else(|| refused(&format!("{arg} needs a value")))?;
                if slot.replace(inside(value, arg == "--out")?).is_some() {
                    return Err(refused(&format!("{arg} is given twice")));
                }
            }
            let (Some(app), Some(out), Some(settings)) = (app, out, settings) else {
                return Err(refused(
                    "right-package needs --app, --out and its settings file",
                ));
            };
            let commit = site.as_ref().map_or("", |job| job.commit);
            let mut args: Vec<String> = [
                "--app",
                app.as_str(),
                "--out",
                out.as_str(),
                "--commit",
                commit,
            ]
            .map(str::to_string)
            .to_vec();
            if check {
                args.push("--check".to_string());
            }
            args.push(settings);
            Ok(Plan {
                label: "right-package",
                program: "right-package",
                args,
                // Apple's notarization can outlast the application.
                detached: !check,
                before: None,
            })
        }
        _ => Err(refused(&format!(
            "{} {} is not in the family",
            argv[0], argv[1]
        ))),
    }
}

/// The tool folders a job's PATH is made of.
pub fn tool_path() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(unix)]
    {
        if let Some(home) = home() {
            dirs.push(home.join("Library/RustRight/bin"));
            dirs.push(home.join(".cargo/bin"));
            dirs.push(home.join(".local/bin"));
            dirs.push(home.join("Library/pnpm/bin"));
        }
        for dir in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/usr/bin",
            "/bin",
            "/usr/sbin",
            "/sbin",
        ] {
            dirs.push(PathBuf::from(dir));
        }
    }
    #[cfg(windows)]
    {
        let var = |name: &str| rightkit_env::var_os(name).map(PathBuf::from);
        if let Some(local) = var("LOCALAPPDATA") {
            dirs.push(
                local
                    .join("RustRight")
                    .join("release")
                    .join("current")
                    .join("bin"),
            );
            dirs.push(local.join("pnpm").join("bin"));
            dirs.push(local.join("pnpm"));
            dirs.push(local.join("Orthic Labs/Legion/current/bin"));
        }
        if let Some(node) = var("NVM_SYMLINK").filter(|p| p.is_absolute()) {
            dirs.push(node);
        }
        if let Some(home) = home() {
            dirs.push(home.join(".cargo").join("bin"));
        }
        if let Some(roaming) = var("APPDATA") {
            dirs.push(roaming.join("npm"));
        }
        if let Some(files) = var("ProgramFiles") {
            dirs.push(files.join("nodejs"));
            dirs.push(files.join("Git").join("cmd"));
        }
        let root = var("SystemRoot").unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        dirs.push(root.join("System32"));
        dirs.push(root.clone());
        dirs.push(root.join("System32").join("Wbem"));
        dirs.push(root.join("System32").join("WindowsPowerShell").join("v1.0"));
    }
    dirs
}

/// The install this program runs from, when it sits in its `Helpers` folder: the application
/// folder (the bundle on macOS) and its main executable.
pub fn installed_app(windows_exe: &str, mac_exe: &str) -> Option<(PathBuf, PathBuf)> {
    let exe = std::env::current_exe().ok()?;
    let helpers = exe.parent()?;
    if helpers.file_name()? != "Helpers" {
        return None;
    }
    let root = helpers.parent()?;
    if cfg!(windows) {
        Some((root.to_path_buf(), root.join(windows_exe)))
    } else {
        let bundle = root.parent()?;
        Some((bundle.to_path_buf(), root.join("MacOS").join(mac_exe)))
    }
}

/// Whether a job replaces an application: `argv` names one of `names` (lower case), or the
/// checkout's package is `package`.
pub fn targets_app(argv: &[String], root: &Path, names: &[&str], package: &str) -> bool {
    let named = argv.iter().any(|a| {
        let lower = a.to_ascii_lowercase();
        names.iter().any(|name| lower.contains(name))
    });
    let packaged = std::fs::read_to_string(root.join("package.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .is_some_and(|v| v["name"] == package);
    named || packaged
}

#[cfg(test)]
mod release_plan_tests {
    use super::{release_plan, JobSite, Plan, Preparation, Refusal, ReleasePolicy};
    use std::path::{Path, PathBuf};

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

    fn plan(line: &str, site: Option<&Path>) -> Result<Plan, Refusal> {
        let argv: Vec<String> = line.split(' ').map(str::to_string).collect();
        let policy = ReleasePolicy {
            args_max: 16,
            arg_bytes_max: 200,
            build_intent: || Preparation {
                program: "gate",
                args: &[],
                env: &[],
                refused_code: "",
                refused_prefix: "",
            },
            canonical: |path| std::fs::canonicalize(path).ok(),
        };
        let site = site.map(|cwd| JobSite {
            cwd,
            repo: "owner/app",
            commit: COMMIT,
        });
        let root = site.as_ref().map_or(Path::new("."), |job| job.cwd);
        release_plan(&argv, root, site, &policy)
    }

    fn checkout(case: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rk-peer-plan-{}-{case}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("built")).expect("folder");
        std::fs::write(dir.join("built/app.exe"), "x").expect("app");
        std::fs::write(dir.join("right-package.json"), "{}").expect("settings");
        std::fs::canonicalize(&dir).expect("real folder")
    }

    #[test]
    fn nothing_that_uploads_publishes_or_is_unknown_is_a_job() {
        for line in [
            "right-upload --tier patch sealed",
            "right-upload --tier patch --plan sealed",
            "right-publish crates --commit abc rightkit-fs",
            "right-publish npm --check @rightkit/logs",
            "right-testflight --apply folder",
            "right-release ship --no-upload",
            "gate ci --workspace app",
            "gate remote --workspace app",
            "node script.mjs",
            "right-package sign app.exe",
            "right-package --app a --out b --commit abc right-package.json",
            "right-package --app a --out b --upload right-package.json",
            "right-package --app a --app c --out b right-package.json",
            "right-package --app a right-package.json",
            "right-package --app ../a --out b right-package.json",
            "right-package --app /a --out b right-package.json",
        ] {
            let (code, _) = plan(line, None)
                .err()
                .unwrap_or_else(|| panic!("{line} was taken"));
            assert_eq!(code, "job_refused", "{line}");
        }
    }

    #[test]
    fn a_package_job_stays_in_the_checkout_and_names_the_jobs_commit() {
        let root = checkout("paths");
        let line = "right-package --app built/app.exe --out sealed right-package.json";
        assert!(plan(line, None).is_ok());
        let job = plan(line, Some(&root)).expect("a job");
        let at = |name: &str| root.join(name).to_string_lossy().into_owned();
        assert_eq!(
            job.args,
            [
                "--app".to_string(),
                std::fs::canonicalize(root.join("built/app.exe"))
                    .expect("app")
                    .to_string_lossy()
                    .into_owned(),
                "--out".into(),
                at("sealed"),
                "--commit".into(),
                COMMIT.into(),
                at("right-package.json"),
            ]
        );
        assert!(job.detached && job.program == "right-package");
        for line in [
            "right-package --app missing.exe --out sealed right-package.json",
            "right-package --app built/app.exe --out built right-package.json",
            "right-package --app built/app.exe --out sealed other.json",
        ] {
            assert!(plan(line, Some(&root)).is_err(), "{line} was taken");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(std::env::temp_dir(), root.join("away")).expect("link");
            let line = "right-package --app built/app.exe --out away/sealed right-package.json";
            assert!(
                plan(line, Some(&root)).is_err(),
                "a link led out of the checkout"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn gate_still_checks_builds_and_packages() {
        for line in [
            "gate preflight . --workspace app",
            "gate build . --workspace app --to package",
        ] {
            assert_eq!(
                plan(line, None).ok().map(|p| p.program),
                Some("gate"),
                "{line}"
            );
        }
    }
}

#[cfg(test)]
mod fetch_tests {
    use super::{fetch_arguments, fetch_settings};
    use std::path::{Path, PathBuf};

    /// A folder of one case, with `origin` holding a commit and `clone` taken from it.
    fn repositories(case: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rk-peer-fetch-{}-{case}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("origin")).expect("origin");
        git(&dir.join("origin"), &["init", "--quiet"]);
        advance(&dir.join("origin"));
        git(&dir, &["clone", "--quiet", "origin", "clone"]);
        dir
    }

    fn git(folder: &Path, args: &[&str]) -> String {
        let nowhere = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let done = rightkit_child_process::command_std("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", nowhere)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(folder)
            .output()
            .expect("git runs");
        let said = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "git {args:?}: {said}");
        String::from_utf8_lossy(&done.stdout).trim().to_owned()
    }

    fn advance(origin: &Path) {
        git(
            origin,
            &["commit", "--quiet", "--allow-empty", "-m", "next"],
        );
    }

    #[test]
    fn a_fetch_starts_no_program_the_checkout_names() {
        let dir = repositories("program");
        let (origin, clone, marker) = (dir.join("origin"), dir.join("clone"), dir.join("started"));
        let shown = marker.to_string_lossy().replace('\\', "/");
        let trap = format!("touch '{shown}'; git-upload-pack");
        git(&clone, &["config", "remote.origin.uploadpack", &trap]);
        advance(&origin);
        git(&clone, &["fetch", "--quiet", "origin"]);
        assert!(marker.exists(), "the setting is no trap");
        std::fs::remove_file(&marker).expect("marker");

        advance(&origin);
        // Stands for a link planted there: git must not write through it.
        let fetch_head = clone.join(".git").join("FETCH_HEAD");
        std::fs::write(&fetch_head, "kept").expect("planted");
        let asked = ["fetch", "--quiet", "origin"];
        let args = fetch_arguments(&clone, &asked).expect("arguments");
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        git(&clone, &args);
        assert!(!marker.exists(), "fetch started the program");
        assert_eq!(
            git(&clone, &["rev-parse", "refs/remotes/origin/HEAD"]),
            git(&origin, &["rev-parse", "HEAD"])
        );
        assert_eq!(std::fs::read_to_string(&fetch_head).expect("kept"), "kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// git with `config` as the user's settings file and no other of the machine's.
    fn as_user(folder: &Path, config: &Path, args: &[String], input: &str) -> String {
        use std::io::Write;
        use std::process::Stdio;
        let mut child = rightkit_child_process::command_std("git")
            .args(args)
            .env("GIT_CONFIG_GLOBAL", config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("GIT_ASKPASS")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .current_dir(folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("git runs");
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(input.as_bytes()).expect("input");
        drop(stdin);
        let done = child.wait_with_output().expect("git ends");
        assert!(done.status.success(), "git {args:?}");
        String::from_utf8_lossy(&done.stdout).into_owned()
    }

    #[test]
    fn the_users_helpers_for_one_address_are_put_back_in_order() {
        let dir = repositories("helpers");
        let (clone, config) = (dir.join("clone"), dir.join("user.gitconfig"));
        let file = config.to_string_lossy().into_owned();
        let address = "credential.https://example.invalid.helper";
        let answers = "!f() { echo username=dummy; echo password=dummy-address; }; f";
        for (key, value) in [
            ("credential.helper", "rk-dummy-general"),
            (address, ""),
            (address, answers),
        ] {
            git(&dir, &["config", "--file", &file, "--add", key, value]);
        }
        git(
            &clone,
            &["config", "credential.helper", "rk-dummy-checkout"],
        );

        let listing = ["config", "--get-regexp", "--null", "--show-scope", "."];
        let listed = as_user(&clone, &config, &listing.map(str::to_string), "");
        // Ahead of them, what Apple's git lists for the settings that ship with Xcode.
        let listed = format!("unknown\0credential.helper\nrk-dummy-shipped\0{listed}");
        let settings = fetch_settings(&listed).expect("settings");
        let helpers: Vec<&str> = settings
            .iter()
            .map(String::as_str)
            .filter(|setting| setting.starts_with("credential."))
            .collect();
        let (cleared, put_back) = (format!("{address}="), format!("{address}={answers}"));
        assert_eq!(
            helpers,
            [
                "credential.helper=",
                "credential.helper=rk-dummy-shipped",
                "credential.helper=rk-dummy-general",
                &cleared,
                &put_back,
            ]
        );

        // And git, run under them, still asks the helper of that address.
        let mut fill: Vec<String> = settings
            .into_iter()
            .flat_map(|setting| ["-c".to_string(), setting])
            .collect();
        fill.extend(["credential", "fill"].map(str::to_string));
        let asked_for = "url=https://example.invalid/repository.git\n\n";
        let filled = as_user(&clone, &config, &fill, asked_for);
        assert!(filled.contains("password=dummy-address"), "{filled}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_setting_that_cannot_be_overridden_stops_the_fetch() {
        let dir = repositories("refused");
        let clone = dir.join("clone");
        let asked = ["fetch", "--quiet", "origin"];
        let key = "credential.https://example.invalid.helper";
        git(&clone, &["config", key, "!false"]);
        let (code, message) = fetch_arguments(&clone, &asked).expect_err("refused");
        assert_eq!(code, "git_refused", "{message}");
        assert!(message.contains(key), "{message}");

        // A `.git` file leads the fetch into whatever repository it names.
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir(&elsewhere).expect("folder");
        std::fs::write(elsewhere.join(".git"), "gitdir: ../origin/.git\n").expect("planted");
        let (code, message) = fetch_arguments(&elsewhere, &asked).expect_err("refused");
        assert_eq!(code, "git_refused", "{message}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(all(test, unix))]
mod background_child_tests {
    use super::*;

    struct Host;

    impl PeerHost for Host {
        fn words(&self) -> PeerWords {
            PeerWords {
                app: "t",
                command: "t peer run",
                tool: "t",
                origin: "o",
                runner_flag: "--runner",
                capability: "c",
                family_prefix: "f",
                env_file: "env",
                from_peer_only: "no",
                quit_wait: "quit",
            }
        }
        fn plan(&self, _: &[String], _: &Path, _: Option<JobSite<'_>>) -> Result<Plan, Refusal> {
            Ok(Plan {
                label: "t",
                program: "sh",
                args: vec!["-c".into(), "sleep 30 & echo started".into()],
                detached: false,
                before: None,
            })
        }
        fn grant_summary(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: &[String],
            _: &str,
            _: &str,
        ) -> String {
            String::new()
        }
        fn session_active(&self, _: &str) -> bool {
            true
        }
        fn request_grant(&self, _: &str, _: &str) -> Result<String, Refusal> {
            Ok("a".into())
        }
        fn approval_state(&self, _: &str) -> Result<String, Refusal> {
            Ok("approved".into())
        }
        fn decline_grant(&self, _: &str, _: &str, _: &str) -> Result<(), Refusal> {
            Ok(())
        }
        fn revoke_sessions(&self, _: &str) -> usize {
            0
        }
        fn pending_valid(&self) -> Duration {
            Duration::from_secs(60)
        }
        fn repo_roots(&self) -> Result<Vec<PathBuf>, Refusal> {
            Ok(Vec::new())
        }
        fn canonical(&self, path: &Path) -> Option<PathBuf> {
            path.canonicalize().ok()
        }
        fn state_root(&self) -> Option<PathBuf> {
            None
        }
        fn base_path(&self) -> Vec<PathBuf> {
            vec![PathBuf::from("/bin"), PathBuf::from("/usr/bin")]
        }
        fn self_target(&self, _: &[String], _: &Path) -> Option<(PathBuf, PathBuf)> {
            None
        }
        fn new_id(&self) -> String {
            "id".into()
        }
        fn record_security(&self, _: &str, _: Value) {}
        fn append_activity(&self, _: &Value) {}
        fn warn(&self, _: &str, _: Value) {}
        fn note_io(&self, _: &str, _: std::io::Result<()>) {}
    }

    #[test]
    fn a_background_child_does_not_hold_the_job() {
        static HOST: Host = Host;
        let runs = PeerRuns::new(&HOST);
        let folder = std::env::temp_dir().canonicalize().unwrap();
        let job = Arc::new(Job {
            id: "pr_background".into(),
            caller: "c".into(),
            caller_name: "c".into(),
            family: "f".into(),
            slug: "s".into(),
            root: folder.clone(),
            cwd: folder,
            branch: "main".into(),
            commit: "0".into(),
            argv: vec!["t".into()],
            created: Instant::now(),
            settled: Mutex::new(None),
            withdrawn: AtomicBool::new(false),
            inner: Mutex::new(Inner {
                phase: Phase::Running,
                out: Vec::new(),
                err: Vec::new(),
                cut: false,
            }),
            changed: Condvar::new(),
        });
        let started = Instant::now();
        let phase = runs.run(&job);
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
        assert!(matches!(
            phase,
            Phase::Finished {
                exit_code: Some(0),
                timed_out: false
            }
        ));
    }
}
