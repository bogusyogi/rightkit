//! Privileged commands a phone approves: the request queue, the approval checks and the sudo runner.

#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use rightkit_owner_approvals::admin_sig;
use serde_json::{Value, json};

#[cfg(unix)]
use crate::phone_service::PhoneNames;
use crate::phone_service::{
    Caller, KEY_OFFER_KEEP, KeyOffer, Phone, PhoneError, lock, now_ms, str_param,
};

pub const ADMIN_REQUEST_WAIT: Duration = Duration::from_secs(10 * 60);
pub const ADMIN_RUN_MAX: Duration = Duration::from_secs(10 * 60);
const ADMIN_PENDING_MAX: usize = 8;
const ADMIN_ARGS_MAX: usize = 64;
const ADMIN_ARGV_BYTES_MAX: usize = 8 * 1024;
const ADMIN_REASON_MAX: usize = 400;
const ADMIN_AGENT_MAX: usize = 80;
#[cfg(unix)]
const ADMIN_OUTPUT_MAX: usize = 256 * 1024;
const ADMIN_TRIES: u32 = 3;
const ADMIN_PASSWORD_MAX: usize = 512;
const ADMIN_KEEP: Duration = Duration::from_secs(10 * 60);
#[cfg(unix)]
const ADMIN_SCRIPT_MAX: usize = 64 * 1024;
#[cfg(unix)]
const ADMIN_ASKPASS_WAIT: Duration = Duration::from_secs(30);
#[cfg(unix)]
const ADMIN_LIST_MAX: Duration = Duration::from_secs(60);
#[cfg(unix)]
const ADMIN_PATH: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];

pub const ADMIN_ASKPASS_PROMPT: &str = "admin";

pub fn admin_askpass_marker(tag: &str, nonce: &str) -> String {
    format!("[{tag} {nonce}]")
}

#[derive(Clone, Debug)]
pub struct AdminRequest {
    pub argv: Vec<String>,
    pub cwd: Option<String>,
    pub reason: String,
    pub agent: String,
}

pub struct AdminBinding {
    pub id: String,
    pub machine: String,
    pub program: String,
    pub hash: String,
    pub created_ms: u64,
    pub cancel: Arc<AtomicBool>,
    pub approval: Option<admin_sig::SignedApproval>,
}

#[derive(Clone, Debug)]
pub struct AdminOutcome {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
    pub timed_out: bool,
}

#[derive(Debug)]
pub enum AdminFailure {
    WrongPassword,
    Failed(PhoneError),
}

/// The password helper `sudo -A` runs: it prints the marker on stderr, so the caller knows it was
/// asked, and passes one line from stdin to stdout. `false` when nothing usable was passed.
#[cfg(unix)]
pub fn answer_askpass(nonce: &str, marker: &str) -> bool {
    use std::io::{Read, Write};
    use std::os::fd::AsFd;
    const MAX: usize = 513;
    if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let announce = format!("{marker}\n");
    let handle =
        |fd: std::os::fd::BorrowedFd<'_>| fd.try_clone_to_owned().map(std::fs::File::from).ok();
    let Some(mut input) = handle(std::io::stdin().as_fd()) else {
        return false;
    };
    let Some(mut output) = handle(std::io::stdout().as_fd()) else {
        return false;
    };
    if std::io::stderr().write_all(announce.as_bytes()).is_err() {
        return false;
    }
    let mut line = [0u8; MAX + 1];
    let mut len = 0;
    let ended = loop {
        let mut byte = [0u8; 1];
        if !matches!(input.read(&mut byte), Ok(1)) {
            break false;
        }
        let byte = byte[0];
        if byte == b'\n' {
            break true;
        }
        if len == MAX {
            break false;
        }
        line[len] = byte;
        len += 1;
    };
    if ended && len > 0 {
        line[len] = b'\n';
        len += 1;
    }
    let ok = ended && len > 1 && output.write_all(&line[..len]).is_ok();
    rightkit_crypto::wipe(&mut line);
    ok
}

pub struct Secret(Vec<u8>);

impl Secret {
    fn from_text(text: &str) -> Secret {
        let mut bytes = Vec::with_capacity(text.len() + 1);
        bytes.extend_from_slice(text.as_bytes());
        Secret(bytes)
    }

    pub fn bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn line(&mut self) -> &[u8] {
        if self.0.last() != Some(&b'\n') {
            self.0.push(b'\n');
        }
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        rightkit_crypto::wipe(&mut self.0);
    }
}

pub trait Elevator: Send + Sync + 'static {
    fn mode(&self) -> &'static str;
    fn needs_password(&self) -> bool;
    fn requires_signature(&self) -> bool {
        false
    }
    fn run(
        &self,
        request: &AdminRequest,
        secret: Option<Secret>,
    ) -> Result<AdminOutcome, AdminFailure>;
    fn run_bound(
        &self,
        request: &AdminRequest,
        _bound: &AdminBinding,
        secret: Option<Secret>,
    ) -> Result<AdminOutcome, AdminFailure> {
        self.run(request, secret)
    }
    /// The phone was switched off: ends a command of it that runs outside this process, and keeps
    /// one it asked for from starting there. Returns once none of it is left; an error means one may
    /// still be running. Nothing to do where the cancel flag already ends the command.
    fn switch_off(&self, _phone_id: &str) -> Result<(), PhoneError> {
        Ok(())
    }
    fn ready(&self) -> Result<(), PhoneError> {
        Ok(())
    }
    fn resolve(
        &self,
        _argv: &[String],
        _cwd: Option<&str>,
    ) -> Result<(Vec<String>, String, String), PhoneError> {
        Err(PhoneError::new(
            "admin_unavailable",
            "this computer cannot resolve privileged commands",
        ))
    }
}

#[cfg(unix)]
struct SudoRun {
    status: std::process::ExitStatus,
    out: Vec<u8>,
    err: Vec<u8>,
    truncated: bool,
    timed_out: bool,
    asks: u32,
}

#[cfg(unix)]
impl SudoRun {
    fn refused(&self) -> bool {
        self.asks >= 2
            || (self.asks == 1
                && self.status.code() == Some(1)
                && String::from_utf8_lossy(&self.err).lines().any(|line| {
                    line.starts_with("sudo: ") && line.contains("incorrect password attempt")
                }))
    }
}

#[cfg(unix)]
fn admin_askpass_program(name: &str) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let path = exe.parent()?.join(name);
    let me = rightkit_sys::host::effective_uid();
    let guarded = |m: &std::fs::Metadata| (m.uid() == 0 || m.uid() == me) && m.mode() & 0o022 == 0;
    let file = std::fs::symlink_metadata(&path).ok()?;
    let folder = std::fs::symlink_metadata(path.parent()?).ok()?;
    (file.file_type().is_file() && file.mode() & 0o100 != 0 && guarded(&file) && guarded(&folder))
        .then_some(path)
}

#[cfg(unix)]
fn sudo_once(
    names: &PhoneNames,
    askpass: &Path,
    args: &[String],
    cwd: &str,
    secret: &mut Secret,
    max: Duration,
    cancel: &AtomicBool,
) -> Result<SudoRun, AdminFailure> {
    use std::io::{Read, Write};
    use std::process::Stdio;
    use std::sync::atomic::AtomicU32;
    use std::sync::mpsc;

    let fail = |code: &str, message: &str| AdminFailure::Failed(PhoneError::new(code, message));
    let mut raw = [0u8; 16];
    rightkit_crypto::random_fill(&mut raw)
        .map_err(|_| fail("rng_failed", "no random bytes for the password channel"))?;
    let nonce: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    let marker = admin_askpass_marker(names.askpass_tag, &nonce);
    let mut command = rightkit_child_process::command_std("/usr/bin/sudo");
    command
        .args(["-A", "-k", "-p", ADMIN_ASKPASS_PROMPT])
        .args(args)
        .env_clear()
        .env("PATH", ADMIN_PATH.join(":"))
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .env("SUDO_ASKPASS", askpass)
        .env(names.askpass_env, &nonce)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|_| fail("spawn_failed", "sudo could not be started on this computer"))?;
    let mut stdin = child.stdin.take();
    let asks = Arc::new(AtomicU32::new(0));

    let read = |mut stream: Box<dyn Read + Send>, watch: Option<(Vec<u8>, Arc<AtomicU32>)>| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut kept: Vec<u8> = Vec::new();
            let mut truncated = false;
            let mut chunk = [0u8; 8192];
            let mut scan: Vec<u8> = Vec::new();
            while let Ok(n) = stream.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                if let Some((marker, asks)) = &watch {
                    scan.extend_from_slice(&chunk[..n]);
                    let mut at = 0;
                    while let Some(i) = scan[at..]
                        .windows(marker.len())
                        .position(|w| w == marker.as_slice())
                    {
                        asks.fetch_add(1, Ordering::SeqCst);
                        at += i + marker.len();
                    }
                    let keep_from = at.max(scan.len().saturating_sub(marker.len() - 1));
                    scan.drain(..keep_from);
                }
                let room = ADMIN_OUTPUT_MAX.saturating_sub(kept.len());
                kept.extend_from_slice(&chunk[..n.min(room)]);
                truncated |= n > room;
            }
            match tx.send((kept, truncated)) {
                Ok(()) | Err(mpsc::SendError(_)) => {}
            }
        });
        rx
    };
    let out_rx = child.stdout.take().map(|s| read(Box::new(s), None));
    let err_rx = child.stderr.take().map(|s| {
        read(
            Box::new(s),
            Some((marker.clone().into_bytes(), asks.clone())),
        )
    });

    let started = Instant::now();
    let mut stopping: Option<Instant> = None;
    let mut timed_out = false;
    let status = loop {
        if stdin.is_some() {
            if asks.load(Ordering::SeqCst) > 0 {
                if let Some(mut pipe) = stdin.take()
                    && let Err(error) = pipe.write_all(secret.line())
                    && error.kind() != std::io::ErrorKind::BrokenPipe
                {
                    eprintln!("the sudo password could not be written: {error}");
                }
            } else if started.elapsed() >= ADMIN_ASKPASS_WAIT {
                stdin = None;
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(_) => break None,
        }
        // Too long, or the owner switched the phone's administrator access off meanwhile.
        let expired = started.elapsed() >= max;
        if expired || cancel.load(Ordering::SeqCst) {
            timed_out |= expired;
            match stopping {
                None => {
                    if let Some(pid) = std::num::NonZeroU32::new(child.id())
                        && let Ok(Some(identity)) =
                            rightkit_child_process::AdoptedProcess::new(pid).identity()
                        && let Err(error) =
                            identity.signal(rightkit_child_process::AdoptedSignal::Graceful)
                    {
                        eprintln!("the sudo child could not be asked to stop: {error}");
                    }
                    stopping = Some(Instant::now());
                }
                Some(at) if at.elapsed() >= Duration::from_secs(5) => {
                    if let Err(error) = child.kill()
                        && error.kind() != std::io::ErrorKind::InvalidInput
                    {
                        eprintln!("the sudo child could not be killed: {error}");
                    }
                }
                Some(_) => {}
            }
        }
        rightkit_wait::named("the sudo child to exit or its output to arrive")
            .settle(Duration::from_millis(20));
    };
    drop(stdin);
    let Some(status) = status else {
        return Err(fail("wait_failed", "the command's state could not be read"));
    };

    let take = |rx: Option<mpsc::Receiver<(Vec<u8>, bool)>>| {
        rx.and_then(|rx| rx.recv_timeout(Duration::from_secs(2)).ok())
            .unwrap_or_default()
    };
    let (out, out_cut) = take(out_rx);
    let (err, err_cut) = take(err_rx);
    let err = String::from_utf8_lossy(&err)
        .replace(&format!("{marker}\n"), "")
        .replace(&marker, "")
        .into_bytes();
    Ok(SudoRun {
        status,
        out,
        err,
        truncated: out_cut || err_cut,
        timed_out,
        asks: asks.load(Ordering::SeqCst),
    })
}

#[cfg(unix)]
pub struct SudoElevator(pub &'static PhoneNames);

#[cfg(unix)]
impl SudoElevator {
    /// [`Elevator::run`], asking `cancel` before each step and while the command runs.
    fn run_until(
        &self,
        request: &AdminRequest,
        secret: Option<Secret>,
        cancel: &AtomicBool,
    ) -> Result<AdminOutcome, AdminFailure> {
        let revoked = |what: &str| {
            AdminFailure::Failed(PhoneError::new(
                "revoked",
                format!("the owner switched this phone's administrator access off; {what}"),
            ))
        };
        if cancel.load(Ordering::SeqCst) {
            return Err(revoked("nothing ran"));
        }
        let fail = |code: &str, message: &str| AdminFailure::Failed(PhoneError::new(code, message));
        let mut secret = secret.ok_or_else(|| fail("password_required", "no password was sent"))?;
        let names = self.0;
        let askpass = admin_askpass_program(names.askpass_program).ok_or_else(|| {
            fail(
                "askpass_missing",
                &format!(
                    "{}'s command-line program, which hands sudo the password, is missing or could be changed by another account; nothing ran",
                    names.app
                ),
            )
        })?;

        let listing = sudo_once(
            names,
            &askpass,
            &["-l".to_string()],
            "/",
            &mut secret,
            ADMIN_LIST_MAX,
            cancel,
        )?;
        if listing.timed_out {
            return Err(fail("sudo_timeout", "sudo did not answer; nothing ran"));
        }
        if listing.refused() {
            return Err(AdminFailure::WrongPassword);
        }
        let unqualified = || {
            fail(
                "sudo_unqualified",
                "sudo here lets this account run commands without a password, so a typed approval proves nothing; nothing ran (remove the NOPASSWD rule to approve from the phone)",
            )
        };
        if listing.asks == 0 {
            return Err(if listing.status.success() {
                unqualified()
            } else {
                fail(
                    "sudo_unsupported",
                    &format!(
                        "sudo did not ask {app} for the password (a requiretty, Touch ID-only or other setup {app} does not support); nothing ran",
                        app = names.app
                    ),
                )
            });
        }
        if !listing.status.success() {
            return Err(fail(
                "sudo_not_permitted",
                "sudo does not let this account run commands as root here; nothing ran",
            ));
        }
        let rules = String::from_utf8_lossy(&listing.out);
        if rules.contains("NOPASSWD") || rules.contains("!authenticate") {
            return Err(unqualified());
        }

        let mut args = vec!["--".to_string()];
        args.extend(request.argv.iter().cloned());
        let cwd = request.cwd.as_deref().unwrap_or("/");
        if cancel.load(Ordering::SeqCst) {
            return Err(revoked("nothing ran"));
        }
        let mut run = sudo_once(
            names,
            &askpass,
            &args,
            cwd,
            &mut secret,
            ADMIN_RUN_MAX,
            cancel,
        )?;
        if cancel.load(Ordering::SeqCst) {
            return Err(revoked("the command was stopped and may have run in part"));
        }
        if run.refused() {
            return Err(AdminFailure::WrongPassword);
        }
        let typed = secret.bytes().strip_suffix(b"\n").unwrap_or(secret.bytes());
        scrub(&mut run.out, typed);
        scrub(&mut run.err, typed);
        Ok(AdminOutcome {
            exit_code: run.status.code(),
            stdout: String::from_utf8_lossy(&run.out).into_owned(),
            stderr: String::from_utf8_lossy(&run.err).into_owned(),
            truncated: run.truncated,
            timed_out: run.timed_out,
        })
    }
}

#[cfg(unix)]
impl Elevator for SudoElevator {
    fn mode(&self) -> &'static str {
        "sudo"
    }

    fn needs_password(&self) -> bool {
        true
    }

    fn run(
        &self,
        request: &AdminRequest,
        secret: Option<Secret>,
    ) -> Result<AdminOutcome, AdminFailure> {
        self.run_until(request, secret, &AtomicBool::new(false))
    }

    fn run_bound(
        &self,
        request: &AdminRequest,
        bound: &AdminBinding,
        secret: Option<Secret>,
    ) -> Result<AdminOutcome, AdminFailure> {
        self.run_until(request, secret, &bound.cancel)
    }
}

#[cfg(unix)]
fn scrub(buf: &mut Vec<u8>, secret: &[u8]) {
    const HIDDEN: &[u8] = b"[hidden]";
    if secret.is_empty() {
        return;
    }
    let mut from = 0;
    while let Some(at) = buf
        .get(from..)
        .and_then(|rest| rest.windows(secret.len()).position(|w| w == secret))
    {
        let start = from + at;
        buf.splice(start..start + secret.len(), HIDDEN.iter().copied());
        from = start + HIDDEN.len();
    }
}

pub(crate) enum AdminState {
    Pending,
    Running,
    Done(Result<AdminOutcome, (String, String)>),
    Declined,
    Expired,
}

pub(crate) struct AdminEntry {
    pub(crate) id: String,
    pub(crate) request: AdminRequest,
    pub(crate) machine: String,
    pub(crate) display: String,
    pub(crate) hash: String,
    pub(crate) program: String,
    pub(crate) approver: Option<(String, String)>,
    pub(crate) key: Option<String>,
    pub(crate) cancel: Arc<AtomicBool>,
    pub(crate) created: Instant,
    pub(crate) created_ms: u64,
    pub(crate) tries: u32,
    pub(crate) last_error: Option<&'static str>,
    pub(crate) state: AdminState,
    pub(crate) settled: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct Admin {
    pub(crate) entries: Mutex<Vec<AdminEntry>>,
    pub(crate) wake: Condvar,
    pub(crate) counter: AtomicU64,
    pub(crate) audit_path: PathBuf,
}

impl Admin {
    /// Cancels the running commands the phone approved, under this pairing or under any, and ends
    /// one that runs outside this process. An error means a command may still be running.
    pub(crate) fn switch_off(
        &self,
        elevator: &dyn Elevator,
        device_id: &str,
        pairing_id: Option<&str>,
    ) -> Result<(), PhoneError> {
        for entry in lock(&self.entries).iter() {
            if matches!(entry.state, AdminState::Running)
                && entry
                    .approver
                    .as_ref()
                    .is_some_and(|(d, p)| d == device_id && pairing_id.is_none_or(|one| p == one))
            {
                entry.cancel.store(true, Ordering::SeqCst);
            }
        }
        // Asked also with no entry: a command outlives the process that handed it over.
        elevator.switch_off(device_id).map_err(|error| {
            PhoneError::new(
                "stop_unconfirmed",
                format!(
                    "no new command will run, but one this phone had started could not be stopped and may still be running: {}",
                    error.message
                ),
            )
        })
    }

    pub(crate) fn audit(
        &self,
        entry: &AdminEntry,
        phone_id: &str,
        outcome: &str,
        exit_code: Option<i32>,
        code: Option<&str>,
    ) {
        admin_sig::audit(
            &self.audit_path,
            &admin_sig::audit_line(
                now_ms(),
                &entry.id,
                &entry.machine,
                phone_id,
                entry.key.as_deref().unwrap_or(""),
                &entry.hash,
                &entry.display,
                &entry.request.agent,
                &entry.request.reason,
                outcome,
                exit_code,
                code,
            ),
        );
    }

    fn sweep(entries: &mut Vec<AdminEntry>) {
        for entry in entries.iter_mut() {
            if matches!(entry.state, AdminState::Pending)
                && entry.created.elapsed() >= ADMIN_REQUEST_WAIT
            {
                entry.state = AdminState::Expired;
                entry.settled = Some(Instant::now());
            }
        }
        entries.retain(|e| e.settled.is_none_or(|at| at.elapsed() < ADMIN_KEEP));
    }

    fn settle(&self, id: &str, result: Result<AdminOutcome, AdminFailure>) {
        {
            let mut entries = lock(&self.entries);
            if let Some(entry) = entries.iter_mut().find(|e| e.id == id) {
                let done = |entry: &mut AdminEntry, state: AdminState| {
                    entry.state = state;
                    entry.settled = Some(Instant::now());
                };
                let phone = entry
                    .approver
                    .as_ref()
                    .map_or(String::new(), |(d, _)| d.clone());
                match result {
                    Ok(outcome) => {
                        let code = outcome.exit_code;
                        let how = if outcome.timed_out {
                            "timed_out"
                        } else {
                            "ran"
                        };
                        done(entry, AdminState::Done(Ok(outcome)));
                        self.audit(entry, &phone, how, code, None);
                    }
                    Err(AdminFailure::WrongPassword) => {
                        self.audit(entry, &phone, "refused", None, Some("wrong_password"));
                        entry.tries += 1;
                        if entry.tries >= ADMIN_TRIES {
                            done(
                                entry,
                                AdminState::Done(Err((
                                    "wrong_password".to_string(),
                                    "the administrator password was refused; nothing ran"
                                        .to_string(),
                                ))),
                            );
                        } else {
                            entry.state = AdminState::Pending;
                            entry.last_error = Some("wrong_password");
                        }
                    }
                    Err(AdminFailure::Failed(e)) => {
                        self.audit(entry, &phone, "refused", None, Some(&e.code));
                        done(entry, AdminState::Done(Err((e.code, e.message))))
                    }
                }
            }
        }
        self.wake.notify_all();
    }
}

fn admin_text_ok(text: &str) -> bool {
    !text.chars().any(|c| {
        c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
    })
}

#[cfg(unix)]
fn admin_script_ok(text: &str) -> bool {
    text.split(['\n', '\t']).all(admin_text_ok)
}

#[cfg(unix)]
const ADMIN_SHELLS: [&str; 10] = [
    "sh", "bash", "dash", "ksh", "mksh", "yash", "zsh", "csh", "tcsh", "fish",
];

#[cfg(unix)]
const ADMIN_INDIRECT: [&str; 26] = [
    "env",
    "sudo",
    "su",
    "doas",
    "xargs",
    "nohup",
    "nice",
    "time",
    "timeout",
    "exec",
    "script",
    "perl",
    "ruby",
    "node",
    "osascript",
    "php",
    "lua",
    "tclsh",
    "wish",
    "expect",
    "pwsh",
    "Rscript",
    "swift",
    "awk",
    "gawk",
    "nawk",
];

#[cfg(unix)]
pub fn admin_root_only(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    path.is_absolute()
        && path.ancestors().all(|p| {
            std::fs::symlink_metadata(p)
                .is_ok_and(|m| m.uid() == 0 && m.mode() & 0o022 == 0 && !m.file_type().is_symlink())
        })
}

#[cfg(unix)]
fn admin_file_id(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path)
        .ok()
        .filter(|m| m.file_type().is_file())
        .map(|m| format!("{}:{}", m.dev(), m.ino()))
}

#[cfg(unix)]
fn admin_shebang(program: &Path) -> Option<String> {
    use std::io::Read;
    let mut head = [0u8; 256];
    let n = std::fs::File::open(program).ok()?.read(&mut head).ok()?;
    let line = head[..n].strip_prefix(b"#!")?;
    let line = line.split(|b| *b == b'\n').next().unwrap_or(line);
    let text = String::from_utf8_lossy(line);
    Some(text.split_whitespace().next().unwrap_or("").to_string())
}

#[cfg(unix)]
fn admin_script(named: &str, cwd: &Path) -> Result<String, PhoneError> {
    use std::io::Read;
    let refuse = |why: &str| PhoneError::new("script_unreadable", format!("the script {why}"));
    let path = if named.starts_with('/') {
        PathBuf::from(named)
    } else {
        cwd.join(named)
    };
    if !std::fs::metadata(&path).is_ok_and(|m| m.is_file()) {
        return Err(refuse("is not a file"));
    }
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
            .map_err(|_| refuse("cannot be read"))?
    };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(refuse("is not a file"));
    }
    let mut bytes = Vec::new();
    file.take(ADMIN_SCRIPT_MAX as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| refuse("cannot be read"))?;
    if bytes.len() > ADMIN_SCRIPT_MAX {
        return Err(refuse("is over 64 KB"));
    }
    let text = String::from_utf8(bytes).map_err(|_| refuse("is not text"))?;
    if !admin_script_ok(&text) {
        return Err(refuse("holds a control or invisible character"));
    }
    Ok(text)
}

#[cfg(unix)]
fn admin_resolve(
    names_of: &PhoneNames,
    argv: &[String],
    cwd: Option<&str>,
) -> Result<(Vec<String>, String, String), PhoneError> {
    let refuse = |code: &str, why: &str| PhoneError::new(code, why.to_string());
    let folder = match cwd {
        None => PathBuf::from("/"),
        Some(cwd) => Path::new(cwd)
            .canonicalize()
            .map_err(|_| refuse("folder_unsafe", "the folder does not exist"))?,
    };
    if !folder.is_dir() || !admin_root_only(&folder) {
        return Err(refuse(
            "folder_unsafe",
            "the folder must be one only root can change (for example /): files in a folder this account can write could be swapped after the owner approves",
        ));
    }
    let folder_text = folder
        .to_str()
        .ok_or_else(|| refuse("folder_unsafe", "the folder's name is not text"))?
        .to_string();

    let named = &argv[0];
    let found = if named.contains('/') {
        if !named.starts_with('/') {
            return Err(refuse(
                "program_unsafe",
                "give the program as an absolute path or a bare name",
            ));
        }
        PathBuf::from(named)
    } else {
        ADMIN_PATH
            .iter()
            .map(|dir| Path::new(dir).join(named))
            .find(|p| p.is_file())
            .ok_or_else(|| {
                refuse(
                    "program_unknown",
                    "the program is not in /usr/bin, /bin, /usr/sbin or /sbin; give its absolute path",
                )
            })?
    };
    let program = found
        .canonicalize()
        .map_err(|_| refuse("program_unknown", "the program does not exist"))?;
    let unsafe_program = || {
        refuse(
            "program_unsafe",
            "the program must be a file only root can change: one this account can write could be swapped after the owner approves",
        )
    };
    if !admin_root_only(&program) {
        return Err(unsafe_program());
    }
    let id = admin_file_id(&program).ok_or_else(unsafe_program)?;
    if let Some(interpreter) = admin_shebang(&program) {
        let pinned = interpreter.starts_with('/')
            && Path::new(&interpreter)
                .canonicalize()
                .is_ok_and(|p| admin_root_only(&p));
        if !pinned {
            return Err(refuse(
                "program_unsafe",
                "the script's #! interpreter is not a file only root can change",
            ));
        }
    }
    let program_text = program
        .to_str()
        .ok_or_else(|| refuse("program_unsafe", "the program's name is not text"))?
        .to_string();

    let base = |p: &Path| {
        p.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string()
    };
    let names = [base(&program), base(Path::new(named))];
    let any = |pick: &dyn Fn(&str) -> bool| names.iter().any(|n| pick(n));
    if any(&|n| ADMIN_INDIRECT.contains(&n)) {
        return Err(refuse(
            "unsupported_interpreter",
            &format!(
                "{} cannot pin what this program would run; ask for the program itself, or a script for sh, bash, zsh or python3",
                names_of.app
            ),
        ));
    }
    let rest = &argv[1..];
    let mut run = vec![program_text];
    let shell = any(&|n| ADMIN_SHELLS.contains(&n));
    let python = any(&|n| n.starts_with("python"));
    if shell || python {
        let flags: &[&str] = if python {
            &["-I", "-c"]
        } else if any(&|n| n == "zsh") {
            &["-f", "-c"]
        } else {
            &["-c"]
        };
        run.extend(flags.iter().map(|f| f.to_string()));
        match rest.first().map(String::as_str) {
            Some("-c") if rest.len() >= 2 => run.extend(rest[1..].iter().cloned()),
            Some(script) if !script.starts_with('-') => {
                run.push(admin_script(script, &folder)?);
                if shell {
                    run.push(names_of.script_name.to_string());
                }
                run.extend(rest[1..].iter().cloned());
            }
            _ => {
                return Err(refuse(
                    "unsupported_interpreter",
                    "a shell or Python runs here only as `-c <code>` or with a script file",
                ));
            }
        }
    } else {
        run.extend(rest.iter().cloned());
    }
    Ok((run, folder_text, id))
}

fn admin_display(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            let plain = !arg.is_empty()
                && arg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_@%+=:,./-".contains(&b));
            if plain {
                arg.clone()
            } else {
                format!("'{}'", arg.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn admin_hash(
    tag: &str,
    id: &str,
    machine: &str,
    cwd: &str,
    program: &str,
    argv: &[String],
) -> String {
    let mut ctx = rightkit_fs::digest::Sha256Hasher::new();
    for part in [tag, id, machine, cwd, program] {
        ctx.update(&(part.len() as u64).to_le_bytes());
        ctx.update(part.as_bytes());
    }
    for arg in argv {
        ctx.update(&(arg.len() as u64).to_le_bytes());
        ctx.update(arg.as_bytes());
    }
    ctx.finalize()
}

impl Phone {
    pub fn admin_elevator(&self) -> Result<Arc<dyn Elevator>, PhoneError> {
        let elevator = lock(&self.elevator).clone();
        if elevator.needs_password()
            || (elevator.requires_signature() && admin_sig::any_enrolled(&self.admin_root))
        {
            elevator.ready()?;
            Ok(elevator)
        } else {
            Err(PhoneError::new(
                "admin_unavailable",
                "privileged commands cannot be approved from a phone on this computer yet: there is no sudo password to check, and no phone approval key is enrolled",
            ))
        }
    }

    pub fn admin_machine(&self) -> String {
        self.host
            .computer()
            .unwrap_or_else(|_| "this computer".to_string())
    }

    pub fn admin_submit(&self, request: AdminRequest) -> Result<String, PhoneError> {
        let elevator = self.admin_elevator()?;
        let bad = |why: &str| PhoneError::invalid(format!("admin request {why}"));
        let argv_bytes: usize = request.argv.iter().map(String::len).sum();
        if request.argv.is_empty()
            || request.argv.len() > ADMIN_ARGS_MAX
            || argv_bytes > ADMIN_ARGV_BYTES_MAX
            || request.argv[0].is_empty()
            || request.argv[0].starts_with('-')
        {
            return Err(bad("needs a program and at most 64 arguments in 8 KB"));
        }
        if !request.argv.iter().all(|a| admin_text_ok(a)) {
            return Err(bad("holds a control or invisible character in the command"));
        }
        if let Some(cwd) = &request.cwd {
            let absolute = cwd.starts_with('/') || cwd.as_bytes().get(1) == Some(&b':');
            if !absolute || !admin_text_ok(cwd) {
                return Err(bad("folder must be an absolute path"));
            }
        }
        let reason = request
            .reason
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let agent = request
            .agent
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if reason.is_empty()
            || reason.chars().count() > ADMIN_REASON_MAX
            || agent.chars().count() > ADMIN_AGENT_MAX
            || !admin_text_ok(&reason)
            || !admin_text_ok(&agent)
        {
            return Err(bad(
                "needs a reason (400 characters) and a plain agent name",
            ));
        }
        let machine = self
            .host
            .computer()
            .unwrap_or_else(|_| "this computer".to_string());
        let mut raw = [0u8; 8];
        rightkit_crypto::random_fill(&mut raw)
            .map_err(|_| PhoneError::new("rng_failed", "no random bytes for a request id"))?;
        let id = format!(
            "adm-{}-{}",
            self.admin.counter.fetch_add(1, Ordering::Relaxed),
            raw.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        #[cfg(unix)]
        let (argv, cwd, program) =
            admin_resolve(self.names, &request.argv, request.cwd.as_deref())?;
        #[cfg(not(unix))]
        let (argv, cwd, program) = elevator.resolve(&request.argv, request.cwd.as_deref())?;
        #[cfg(unix)]
        let _ = &elevator;
        let entry = AdminEntry {
            hash: admin_hash(
                self.names.command_hash_tag,
                &id,
                &machine,
                &cwd,
                &program,
                &argv,
            ),
            display: admin_display(&argv),
            id: id.clone(),
            request: AdminRequest {
                argv,
                cwd: (!cwd.is_empty()).then_some(cwd),
                reason,
                agent,
            },
            program,
            approver: None,
            key: None,
            cancel: Arc::new(AtomicBool::new(false)),
            machine,
            created: Instant::now(),
            created_ms: now_ms(),
            tries: 0,
            last_error: None,
            state: AdminState::Pending,
            settled: None,
        };
        let mut entries = lock(&self.admin.entries);
        Admin::sweep(&mut entries);
        let waiting = entries
            .iter()
            .filter(|e| matches!(e.state, AdminState::Pending | AdminState::Running))
            .count();
        if waiting >= ADMIN_PENDING_MAX {
            return Err(PhoneError::retry(
                "busy",
                "too many privileged requests are waiting",
            ));
        }
        entries.push(entry);
        Ok(id)
    }

    pub fn admin_wait(&self, id: &str, wait: Duration) -> Result<AdminOutcome, PhoneError> {
        let deadline = Instant::now() + wait;
        let mut entries = lock(&self.admin.entries);
        loop {
            Admin::sweep(&mut entries);
            let Some(at) = entries.iter().position(|e| e.id == id) else {
                return Err(PhoneError::new("not_found", "no such privileged request"));
            };
            if !matches!(entries[at].state, AdminState::Pending | AdminState::Running) {
                let entry = entries.remove(at);
                return match entry.state {
                    AdminState::Done(Ok(outcome)) => Ok(outcome),
                    AdminState::Done(Err((code, message))) => Err(PhoneError::new(&code, message)),
                    AdminState::Declined => Err(PhoneError::new(
                        "declined",
                        "the owner declined this on the phone",
                    )),
                    _ => Err(PhoneError::retry(
                        "ask_timeout",
                        "nobody approved it in time",
                    )),
                };
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(PhoneError::retry("still_waiting", "not approved yet"));
            }
            entries = self
                .admin
                .wake
                .wait_timeout(entries, deadline - now)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    pub fn admin_withdraw(&self, id: &str) {
        let mut entries = lock(&self.admin.entries);
        if let Some(entry) = entries
            .iter_mut()
            .find(|e| e.id == id && matches!(e.state, AdminState::Pending))
        {
            entry.state = AdminState::Declined;
            entry.settled = Some(Instant::now());
        }
        drop(entries);
        self.admin.wake.notify_all();
    }

    pub fn admin_waiting(&self) -> Value {
        let mut entries = lock(&self.admin.entries);
        Admin::sweep(&mut entries);
        let requests: Vec<Value> = entries
            .iter()
            .filter(|e| matches!(e.state, AdminState::Pending | AdminState::Running))
            .map(|e| {
                let summary: String = e.display.chars().take(200).collect();
                json!({
                    "id": e.id,
                    "summary": summary,
                    "requester": e.request.agent,
                    "ageMs": now_ms().saturating_sub(e.created_ms),
                    "state": if matches!(e.state, AdminState::Running) { "running" } else { "pending" },
                })
            })
            .collect();
        json!({ "requests": requests })
    }

    pub fn admin_cancel_waiting(&self, id: &str) -> bool {
        let waiting = lock(&self.admin.entries)
            .iter()
            .any(|e| e.id == id && matches!(e.state, AdminState::Pending));
        if waiting {
            self.admin_withdraw(id);
        }
        waiting
    }

    pub(crate) fn need_admin(&self, caller: &Caller) -> Result<(), PhoneError> {
        if self.admin_allowed(&caller.device_id, &caller.pairing_id) {
            Ok(())
        } else {
            Err(PhoneError::new(
                "denied",
                "this computer does not let this phone approve privileged commands",
            ))
        }
    }

    pub(crate) fn admin_pending(&self, caller: &Caller) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        let elevator = lock(&self.elevator).clone();
        let computer = self
            .host
            .computer()
            .unwrap_or_else(|_| "Computer".to_string());
        let mut entries = lock(&self.admin.entries);
        Admin::sweep(&mut entries);
        let requests: Vec<Value> = entries
            .iter()
            .filter(|e| matches!(e.state, AdminState::Pending))
            .map(|e| {
                json!({
                    "id": e.id,
                    "machine": e.machine,
                    "argv": e.request.argv,
                    "command": e.display,
                    "cwd": e.request.cwd,
                    "reason": e.request.reason,
                    "agent": e.request.agent,
                    "commandHash": e.hash,
                    "createdMs": e.created_ms,
                    "expiresMs": e.created_ms + ADMIN_REQUEST_WAIT.as_millis() as u64,
                    "triesLeft": ADMIN_TRIES - e.tries,
                    "lastError": e.last_error,
                })
            })
            .collect();
        Ok(json!({
            "computer": computer,
            "elevation": elevator.mode(),
            "needsPassword": elevator.needs_password(),
            "requests": requests,
            "confirms": self.confirms.pending_rows(),
        }))
    }

    pub(crate) fn admin_approve(
        &self,
        caller: &Caller,
        params: &Value,
    ) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        let id = str_param(params, "id")?;
        let hash = str_param(params, "commandHash")?;
        let elevator = self.admin_elevator()?;
        let sig_required = self.admin_sig_required(caller, &*elevator)?;
        let secret = if elevator.needs_password() {
            let typed = params.get("password").and_then(Value::as_str).unwrap_or("");
            if typed.is_empty() {
                return Err(PhoneError::new(
                    "password_required",
                    "type the administrator password",
                ));
            }
            if typed.len() > ADMIN_PASSWORD_MAX || typed.contains(['\n', '\r', '\0']) {
                return Err(PhoneError::invalid("the password cannot be sent as typed"));
            }
            Some(Secret::from_text(typed))
        } else {
            None
        };
        let (request, bound) = {
            let mut entries = lock(&self.admin.entries);
            Admin::sweep(&mut entries);
            let entry = entries
                .iter_mut()
                .find(|e| e.id == id && matches!(e.state, AdminState::Pending))
                .ok_or_else(|| {
                    PhoneError::new("not_found", "that request is gone, answered or expired")
                })?;
            if !rightkit_crypto::ct_eq(hash.as_bytes(), entry.hash.as_bytes()) {
                return Err(PhoneError::new(
                    "hash_mismatch",
                    "the command is not the one shown",
                ));
            }
            let again = admin_hash(
                self.names.command_hash_tag,
                &entry.id,
                &entry.machine,
                entry.request.cwd.as_deref().unwrap_or(""),
                &entry.program,
                &entry.request.argv,
            );
            if !rightkit_crypto::ct_eq(again.as_bytes(), entry.hash.as_bytes()) {
                return Err(PhoneError::new(
                    "hash_mismatch",
                    "the command is not the one shown",
                ));
            }
            let approval = if sig_required {
                let computer_id = lock(&self.computer_id).clone();
                match admin_sig::check(
                    &self.admin_root,
                    &self.nonces,
                    &caller.device_id,
                    &computer_id,
                    &entry.id,
                    &entry.hash,
                    params,
                    !elevator.requires_signature(),
                    now_ms(),
                ) {
                    Ok(approval) => Some(approval),
                    Err(error) => {
                        self.admin.audit(
                            entry,
                            &caller.device_id,
                            "refused",
                            None,
                            Some(&error.code),
                        );
                        return Err(error);
                    }
                }
            } else {
                None
            };
            #[cfg(unix)]
            {
                let program = Path::new(&entry.request.argv[0]);
                let folder = Path::new(entry.request.cwd.as_deref().unwrap_or("/"));
                let same = admin_root_only(program)
                    && admin_root_only(folder)
                    && admin_file_id(program).is_some_and(|now| now == entry.program);
                if !same {
                    let error = PhoneError::new(
                        "program_changed",
                        "the program or folder changed after it was shown; nothing ran",
                    );
                    entry.state =
                        AdminState::Done(Err((error.code.clone(), error.message.clone())));
                    entry.settled = Some(Instant::now());
                    drop(entries);
                    self.admin.wake.notify_all();
                    return Err(error);
                }
            }
            entry.state = AdminState::Running;
            entry.last_error = None;
            entry.approver = Some((caller.device_id.clone(), caller.pairing_id.clone()));
            entry.key = approval.as_ref().map(|a| admin_sig::fingerprint(&a.key_id));
            entry.cancel = Arc::new(AtomicBool::new(false));
            let bound = AdminBinding {
                id: entry.id.clone(),
                machine: entry.machine.clone(),
                program: entry.program.clone(),
                hash: entry.hash.clone(),
                created_ms: entry.created_ms,
                cancel: entry.cancel.clone(),
                approval,
            };
            (entry.request.clone(), bound)
        };
        let admin = self.admin.clone();
        let run_id = id.to_string();
        let started = std::thread::Builder::new()
            .name(self.names.admin_thread.into())
            .spawn(move || {
                let result = if bound.cancel.load(Ordering::SeqCst) {
                    Err(AdminFailure::Failed(PhoneError::new(
                        "revoked",
                        "the owner switched this phone's administrator access off before the command started; nothing ran",
                    )))
                } else {
                    elevator.run_bound(&request, &bound, secret)
                };
                admin.settle(&run_id, result);
            });
        if started.is_err() {
            self.admin.settle(
                id,
                Err(AdminFailure::Failed(PhoneError::retry(
                    "spawn_failed",
                    "could not start the command",
                ))),
            );
        }
        Ok(json!({ "id": id, "state": "running" }))
    }

    fn admin_sig_required(
        &self,
        caller: &Caller,
        elevator: &dyn Elevator,
    ) -> Result<bool, PhoneError> {
        let _ = caller;
        Ok(elevator.requires_signature() || admin_sig::keys_recorded()?)
    }

    pub fn set_computer_id(&self, id: &str) {
        *lock(&self.computer_id) = id.to_string();
    }

    pub(crate) fn admin_challenge(
        &self,
        caller: &Caller,
        params: &Value,
    ) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        let id = str_param(params, "id")?;
        let elevator = self.admin_elevator()?;
        let computer = lock(&self.computer_id).clone();
        if computer.is_empty() {
            return Err(PhoneError::retry(
                "not_ready",
                "this computer's device identity is not ready; try again",
            ));
        }
        {
            let mut entries = lock(&self.admin.entries);
            Admin::sweep(&mut entries);
            if !entries
                .iter()
                .any(|e| e.id == id && matches!(e.state, AdminState::Pending))
            {
                return Err(PhoneError::new(
                    "not_found",
                    "that request is gone, answered or expired",
                ));
            }
        }
        let (nonce, expires) = self.nonces.issue(id, &caller.device_id, now_ms())?;
        Ok(json!({
            "id": id,
            "nonce": nonce,
            "expiresMs": expires,
            "computerDevice": computer,
            "phoneDevice": caller.device_id,
            "signatureRequired": self.admin_sig_required(caller, &*elevator)?,
        }))
    }

    pub(crate) fn admin_offer_key(
        &self,
        caller: &Caller,
        params: &Value,
    ) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        let text = str_param(params, "publicKey")?;
        let public = admin_sig::parse_public(text)
            .ok_or_else(|| PhoneError::invalid("`publicKey` is a 65-byte P-256 point in hex"))?;
        let key_id = admin_sig::key_id(&public);
        let mut offers = lock(&self.offers);
        offers.retain(|_, o| o.at.elapsed() < KEY_OFFER_KEEP);
        if offers.len() >= 8 && !offers.contains_key(&caller.device_id) {
            return Err(PhoneError::retry("busy", "too many key offers are waiting"));
        }
        offers.insert(
            caller.device_id.clone(),
            KeyOffer {
                name: caller.name.clone(),
                public_key: rightkit_fs::digest::hex(&public),
                key_id: key_id.clone(),
                at: Instant::now(),
            },
        );
        Ok(json!({
            "keyId": key_id,
            "fingerprint": admin_sig::fingerprint(&key_id),
            "state": "offered",
        }))
    }

    pub fn admin_key_offers(&self) -> Value {
        let mut offers = lock(&self.offers);
        offers.retain(|_, o| o.at.elapsed() < KEY_OFFER_KEEP);
        json!({
            "computerId": lock(&self.computer_id).clone(),
            "revokedDevices": admin_sig::local_revoked_devices(&self.admin_root),
            "offers": offers.iter().map(|(device, o)| json!({
                "deviceId": device,
                "name": o.name,
                "keyId": o.key_id,
                "fingerprint": admin_sig::fingerprint(&o.key_id),
                "publicKey": o.public_key,
            })).collect::<Vec<_>>(),
        })
    }

    pub(crate) fn admin_deny(&self, caller: &Caller, params: &Value) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        let id = str_param(params, "id")?;
        {
            let mut entries = lock(&self.admin.entries);
            let entry = entries
                .iter_mut()
                .find(|e| e.id == id && matches!(e.state, AdminState::Pending))
                .ok_or_else(|| PhoneError::new("not_found", "that request is gone or answered"))?;
            entry.state = AdminState::Declined;
            entry.settled = Some(Instant::now());
            self.admin
                .audit(entry, &caller.device_id, "declined", None, None);
        }
        self.admin.wake.notify_all();
        Ok(json!({ "id": id, "state": "declined" }))
    }

    pub(crate) fn admin_status(
        &self,
        caller: &Caller,
        params: &Value,
    ) -> Result<Value, PhoneError> {
        self.need_admin(caller)?;
        let id = str_param(params, "id")?;
        let mut entries = lock(&self.admin.entries);
        Admin::sweep(&mut entries);
        let entry = entries
            .iter()
            .find(|e| e.id == id)
            .ok_or_else(|| PhoneError::new("not_found", "that request is gone"))?;
        Ok(match &entry.state {
            AdminState::Pending => json!({
                "id": id, "state": "pending",
                "triesLeft": ADMIN_TRIES - entry.tries, "lastError": entry.last_error,
            }),
            AdminState::Running => json!({ "id": id, "state": "running" }),
            AdminState::Declined => json!({ "id": id, "state": "declined" }),
            AdminState::Expired => json!({ "id": id, "state": "expired" }),
            AdminState::Done(Ok(o)) => json!({
                "id": id, "state": "finished", "exitCode": o.exit_code, "timedOut": o.timed_out,
            }),
            AdminState::Done(Err((code, message))) => json!({
                "id": id, "state": "failed", "code": code, "message": message,
            }),
        })
    }
}

#[cfg(all(test, unix))]
mod switched_off_tests {
    use super::*;
    use crate::chat_confirm::ConfirmConfig;

    static NAMES: PhoneNames = PhoneNames {
        app: "Test",
        enable_setting: "setting",
        enrol_command: "enrol",
        helper: "helper",
        methods: &[],
        confirm: ConfirmConfig {
            payload_tag: "payload",
            operation_tag: "operation",
            audit_file: "audit.jsonl",
        },
        command_hash_tag: "hash",
        askpass_env: "TEST_ASKPASS",
        askpass_tag: "test",
        askpass_program: "no-such-program",
        script_name: "script",
        admin_thread: "thread",
    };

    struct Unreachable;

    impl Elevator for Unreachable {
        fn mode(&self) -> &'static str {
            "test"
        }
        fn needs_password(&self) -> bool {
            true
        }
        fn run(
            &self,
            _request: &AdminRequest,
            _secret: Option<Secret>,
        ) -> Result<AdminOutcome, AdminFailure> {
            Err(AdminFailure::WrongPassword)
        }
        fn switch_off(&self, _phone_id: &str) -> Result<(), PhoneError> {
            Err(PhoneError::new("service_unreachable", "no answer"))
        }
    }

    #[test]
    fn a_switch_off_the_service_cannot_confirm_is_not_reported_as_off() {
        let error = Admin::default()
            .switch_off(&Unreachable, "phone", None)
            .unwrap_err();
        assert_eq!(error.code, "stop_unconfirmed");
        assert!(error.message.contains("may still be running"));
        assert!(
            Admin::default()
                .switch_off(&SudoElevator(&NAMES), "phone", Some("pairing"))
                .is_ok()
        );
    }

    #[test]
    fn unpairing_cancels_the_phone_s_commands_of_every_pairing() {
        let admin = Admin::default();
        let cancels: Vec<_> = [("phone", "old"), ("phone", "new"), ("other", "new")]
            .into_iter()
            .map(|(device, pairing)| {
                let cancel = Arc::new(AtomicBool::new(false));
                lock(&admin.entries).push(running(device, pairing, cancel.clone()));
                cancel
            })
            .collect();
        let error = admin.switch_off(&Unreachable, "phone", None).unwrap_err();
        assert_eq!(error.code, "stop_unconfirmed");
        let cancelled: Vec<_> = cancels.iter().map(|c| c.load(Ordering::SeqCst)).collect();
        assert_eq!(cancelled, [true, true, false]);
    }

    fn running(device: &str, pairing: &str, cancel: Arc<AtomicBool>) -> AdminEntry {
        AdminEntry {
            id: format!("{device}-{pairing}"),
            request: AdminRequest {
                argv: vec!["true".into()],
                cwd: None,
                reason: String::new(),
                agent: String::new(),
            },
            machine: "machine".into(),
            display: "true".into(),
            hash: "hash".into(),
            program: "program".into(),
            approver: Some((device.into(), pairing.into())),
            key: None,
            cancel,
            created: Instant::now(),
            created_ms: 0,
            tries: 0,
            last_error: None,
            state: AdminState::Running,
            settled: None,
        }
    }

    #[test]
    fn a_command_switched_off_between_the_steps_does_not_go_on() {
        let request = AdminRequest {
            argv: vec!["true".into()],
            cwd: None,
            reason: String::new(),
            agent: String::new(),
        };
        let bound = AdminBinding {
            id: "id".into(),
            machine: "machine".into(),
            program: "program".into(),
            hash: "hash".into(),
            created_ms: 0,
            cancel: Arc::new(AtomicBool::new(true)),
            approval: None,
        };
        let secret = Some(Secret::from_text("password"));
        let refused = SudoElevator(&NAMES).run_bound(&request, &bound, secret);
        assert!(matches!(refused, Err(AdminFailure::Failed(e)) if e.code == "revoked"));
    }
}
