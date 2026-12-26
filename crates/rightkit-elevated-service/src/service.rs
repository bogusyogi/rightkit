use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs::File;
use std::io::Write;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rightkit_daemon::{
    ACCESS_PIPE_OWNER_RW, AclEntry, pipe_security_attributes, verify_pipe_peer_is_sid,
};
use serde_json::{Value, json};
use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_ELEVATION, TOKEN_QUERY,
    TokenElevation,
};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::EventLog::{
    EVENTLOG_INFORMATION_TYPE, EVENTLOG_WARNING_TYPE, RegisterEventSourceW, ReportEventW,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, CloseServiceHandle, ControlService, CreateServiceW, DeleteService,
    OpenSCManagerW, OpenServiceW, QueryServiceStatus, RegisterServiceCtrlHandlerExW, SC_HANDLE,
    SC_MANAGER_ALL_ACCESS, SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL,
    SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_HANDLE,
    SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    SetServiceStatus, StartServiceCtrlDispatcherW, StartServiceW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{PCWSTR, PWSTR};

use crate::approval;
use crate::config;
use crate::ownerkeys;
use crate::policy;
use crate::protocol::{ISSUED_MAX_MS, command_hash, read_line, refusal, same, wipe, wipe_string};
use crate::run::{self, Owned, RunError};

const USED_KEEP_MS: u64 = 30 * 24 * 60 * 60 * 1000;
const WRONG_PER_REQUEST: u32 = 3;
const WRONG_GLOBAL: usize = 5;
const WRONG_BY_ID_CAP: usize = 1024;
const WRONG_WINDOW: Duration = Duration::from_secs(60);
/// How often a stop reports progress while it waits, well inside the reported wait hint.
const STOP_POLL: Duration = Duration::from_millis(500);
/// How long a stop waits for connections to send their replies once no command is running.
const STOP_REPLY_LIMIT: Duration = Duration::from_secs(5);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn env_dir(name: &str, fallback: &str) -> PathBuf {
    PathBuf::from(std::env::var(name).unwrap_or_else(|_| fallback.to_string()))
}

fn app_dir(base: PathBuf) -> PathBuf {
    config()
        .folder
        .iter()
        .fold(base, |dir, part| dir.join(part))
}

pub fn data_dir() -> PathBuf {
    app_dir(env_dir("ProgramData", r"C:\ProgramData"))
}

pub fn install_dir() -> PathBuf {
    app_dir(env_dir("ProgramFiles", r"C:\Program Files"))
}

const LOG_MAX: u64 = 4 * 1024 * 1024;

pub(crate) fn log(kind: &str, line: &str) {
    let text = format!("{} {kind} {line}", now_ms());
    let file = data_dir().join("admin.log");
    // One earlier file is kept.
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > LOG_MAX)
        && std::fs::rename(&file, data_dir().join("admin.log.1")).is_err()
    {
        // Still open elsewhere: a later line rotates it.
    }
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
    {
        writeln!(file, "{text}").unwrap_or_default();
    }
    static SOURCE: OnceLock<usize> = OnceLock::new();
    let source = *SOURCE.get_or_init(|| {
        // SAFETY: the source name is a NUL-terminated wide string kept alive for the call; the
        // returned handle is kept (as an integer) for the life of the process.
        unsafe {
            RegisterEventSourceW(PCWSTR::null(), PCWSTR(wide(config().service_name).as_ptr()))
                .map(|h| h.0 as usize)
                .unwrap_or(0)
        }
    });
    if source != 0 {
        let message = wide(&text);
        let kind = if kind == "ran" {
            EVENTLOG_INFORMATION_TYPE
        } else {
            EVENTLOG_WARNING_TYPE
        };
        // SAFETY: `source` is the event source handle registered above and never closed;
        // `message` is a NUL-terminated wide string that outlives the call.
        let reported = unsafe {
            ReportEventW(
                HANDLE(source as *mut c_void),
                kind,
                0,
                1,
                None,
                0,
                Some(&[PCWSTR(message.as_ptr())]),
                None,
            )
        };
        reported.unwrap_or_default();
    }
}

fn owner_sid() -> Option<String> {
    let text = std::fs::read_to_string(data_dir().join("owner.sid")).ok()?;
    let sid = text.trim().to_string();
    (sid.starts_with("S-1-5-21-") || sid.starts_with("S-1-12-1-")).then_some(sid)
}

static USED: Mutex<()> = Mutex::new(());

fn used_path() -> PathBuf {
    data_dir().join("used.log")
}

fn is_used(id: &str) -> bool {
    let _guard = USED.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::read_to_string(used_path())
        .map(|text| text.lines().any(|l| l.split(' ').next() == Some(id)))
        .unwrap_or(false)
}

fn consume(id: &str) -> Result<bool, ()> {
    let _guard = USED.lock().unwrap_or_else(|e| e.into_inner());
    let known = std::fs::read_to_string(used_path()).unwrap_or_default();
    if known.lines().any(|l| l.split(' ').next() == Some(id)) {
        return Ok(false);
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(used_path())
        .map_err(|_| ())?;
    writeln!(file, "{id} {}", now_ms()).map_err(|_| ())?;
    file.sync_all().map_err(|_| ())?;
    Ok(true)
}

fn prune_used() {
    let _guard = USED.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(text) = std::fs::read_to_string(used_path()) else {
        return;
    };
    let now = now_ms();
    let kept: Vec<&str> = text
        .lines()
        .filter(|l| {
            l.split(' ')
                .nth(1)
                .and_then(|t| t.parse::<u64>().ok())
                .is_some_and(|at| now.saturating_sub(at) < USED_KEEP_MS)
        })
        .collect();
    if kept.len() != text.lines().count()
        && let Err(error) = std::fs::write(
            used_path(),
            kept.join("\n") + if kept.is_empty() { "" } else { "\n" },
        )
    {
        log(
            "failed",
            &format!("the used-request store was not pruned: {error}"),
        );
    }
}

static RUN_LOCK: Mutex<()> = Mutex::new(());
static WRONG_BY_ID: Mutex<Option<HashMap<String, u32>>> = Mutex::new(None);
static WRONG_RECENT: Mutex<Vec<Instant>> = Mutex::new(Vec::new());

fn plain_text(text: &str, max: usize) -> bool {
    !text.is_empty() && text.len() <= max && !text.chars().any(char::is_control)
}

fn str_field<'a>(request: &'a Value, key: &str, max: usize) -> Option<&'a str> {
    request.get(key)?.as_str().filter(|s| plain_text(s, max))
}

fn stopping_refusal() -> Value {
    refusal("busy", "the service is stopping; nothing ran")
}

thread_local! {
    /// The server end of the connection this thread serves; 0 outside one, where nothing is resolved.
    static CALLER_PIPE: Cell<isize> = const { Cell::new(0) };
}

fn caller() -> policy::LookUp {
    policy::LookUp::Pipe(CALLER_PIPE.get())
}

fn handle_check(request: &Value) -> Value {
    let Some(argv) = string_list(request.get("argv")) else {
        return refusal("invalid", "the command is missing");
    };
    let cwd = request.get("cwd").and_then(Value::as_str);
    match policy::resolve(&argv, cwd, caller()) {
        Ok(r) => json!({ "ok": true, "argv": r.argv, "cwd": r.cwd, "program": r.program_id }),
        Err(r) => refusal(r.code, &r.message),
    }
}

fn string_list(value: Option<&Value>) -> Option<Vec<String>> {
    let list = value?.as_array()?;
    if list.is_empty() || list.len() > 64 {
        return None;
    }
    list.iter()
        .map(|v| v.as_str().map(str::to_string))
        .collect()
}

fn handle_run(request: &Value, password: Option<String>, pid: u32) -> Value {
    let Some(secret) =
        password.filter(|p| !p.is_empty() && p.len() <= 512 && !p.contains(['\n', '\r', '\0']))
    else {
        return refusal("password_required", "the Windows password is missing");
    };
    let reply = run_checked(request, &secret, pid);
    wipe_string(secret);
    reply
}

fn run_checked(request: &Value, secret: &str, pid: u32) -> Value {
    let (Some(id), Some(machine), Some(program), Some(hash)) = (
        str_field(request, "id", 64),
        str_field(request, "machine", 256),
        str_field(request, "program", 64),
        str_field(request, "hash", 64),
    ) else {
        return refusal("invalid", "the request is incomplete");
    };
    let (Some(argv), Some(cwd), Some(issued)) = (
        string_list(request.get("argv")),
        str_field(request, "cwd", 1024),
        request.get("issuedMs").and_then(Value::as_u64),
    ) else {
        return refusal("invalid", "the request is incomplete");
    };
    if !id.starts_with(config().request_id_prefix)
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return refusal(
            "invalid",
            &format!("the request id is not one {} made", config().app_name),
        );
    }
    let now = now_ms();
    if issued > now + 60_000 || now.saturating_sub(issued) > ISSUED_MAX_MS {
        return refusal(
            "expired",
            "the request is too old or from the future; ask again",
        );
    }
    if !same(
        command_hash(id, machine, cwd, program, &argv).as_bytes(),
        hash.as_bytes(),
    ) {
        return refusal(
            "hash_mismatch",
            "the command is not the one that was approved",
        );
    }
    if is_used(id) {
        return refusal(
            "already_used",
            "this approval was already used; nothing ran",
        );
    }
    let nonce = match approval::verify(request, id, hash, now) {
        Ok(nonce) => nonce,
        Err((code, message)) => {
            log("denied", &format!("{code} id={id} hash={hash} pid={pid}"));
            return refusal(code, &message);
        }
    };
    if run::stopping() {
        return stopping_refusal();
    }
    let resolve_same = || match policy::resolve(&argv, Some(cwd), caller()) {
        Ok(r) if r.argv == argv && r.cwd == cwd && r.program_id == program => Ok(r),
        Err(r) if r.code.starts_with("caller_") => Err(refusal(r.code, &r.message)),
        _ => Err(refusal(
            "program_changed",
            "the program or folder is not the one that was approved; nothing ran",
        )),
    };
    if let Err(reply) = resolve_same() {
        return reply;
    }

    {
        let mut by_id = WRONG_BY_ID.lock().unwrap_or_else(|e| e.into_inner());
        if by_id
            .get_or_insert_with(HashMap::new)
            .get(id)
            .copied()
            .unwrap_or(0)
            >= WRONG_PER_REQUEST
        {
            return refusal(
                "too_many_tries",
                "this request already had its wrong passwords; nothing ran",
            );
        }
        let mut recent = WRONG_RECENT.lock().unwrap_or_else(|e| e.into_inner());
        recent.retain(|t| t.elapsed() < WRONG_WINDOW);
        if recent.len() >= WRONG_GLOBAL {
            return refusal(
                "locked_out",
                "too many wrong passwords just now; wait a minute (each also counts toward Windows' own lockout)",
            );
        }
    }
    let Ok(_running) = RUN_LOCK.try_lock() else {
        return refusal(
            "busy",
            "another approved command is running; try again when it ends",
        );
    };
    // Held until this function returns, so a switch-off is answered only when the command is over.
    let Some(phone) = str_field(request, "phoneId", 128) else {
        return refusal("invalid", "the request is incomplete");
    };
    let Some(_claim) = run::claim(phone, issued) else {
        return refusal(
            "revoked",
            "administrator access was switched off; nothing ran",
        );
    };
    // Used up only now: a refusal above leaves the approval to be sent again.
    match consume(&format!("n:{nonce}")) {
        Ok(true) => {}
        Ok(false) => {
            log(
                "denied",
                &format!("nonce_used id={id} hash={hash} pid={pid}"),
            );
            return refusal("nonce_used", "that approval was already used; nothing ran");
        }
        Err(()) => {
            return refusal(
                "state_unwritable",
                "the service cannot record the approval as used, so it will not run it",
            );
        }
    }

    let Some(sid) = owner_sid() else {
        return refusal(
            "not_installed",
            "the service has no owner recorded; reinstall it",
        );
    };
    let Some((user, domain)) = run::owner_account(&sid) else {
        return refusal(
            "owner_unknown",
            "the owner's Windows account cannot be found; reinstall the service",
        );
    };
    let mut wide_password: Vec<u16> = secret.encode_utf16().chain(Some(0)).collect();
    let token = match run::elevated_token(&user, &domain, &mut wide_password) {
        Ok(token) => token,
        Err(RunError::WrongPassword) => {
            {
                let mut guard = WRONG_BY_ID.lock().unwrap_or_else(|e| e.into_inner());
                let map = guard.get_or_insert_with(HashMap::new);
                if !map.contains_key(id)
                    && map.len() >= WRONG_BY_ID_CAP
                    && let Some(victim) = map
                        .iter()
                        .filter(|(_, n)| **n < WRONG_PER_REQUEST)
                        .min_by_key(|(_, n)| **n)
                        .map(|(k, _)| k.clone())
                {
                    map.remove(&victim);
                }
                map.entry(id.to_string())
                    .and_modify(|n| *n += 1)
                    .or_insert(1);
            }
            WRONG_RECENT
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(Instant::now());
            log(
                "denied",
                &format!("wrong_password id={id} hash={hash} pid={pid}"),
            );
            std::thread::sleep(Duration::from_secs(1));
            return refusal(
                "wrong_password",
                "Windows refused the password; nothing ran",
            );
        }
        Err(RunError::Refused(code, message)) => {
            log("denied", &format!("{code} id={id} hash={hash} pid={pid}"));
            return refusal(code, &message);
        }
    };

    // `approved.held` keeps the program and the named files unchangeable from this check until
    // `run::execute` has seen the process end; it is dropped after that call, below.
    let approved = match resolve_same() {
        Ok(approved) => approved,
        Err(reply) => return reply,
    };
    if run::stopping() {
        return stopping_refusal();
    }
    match consume(id) {
        Ok(true) => {}
        Ok(false) => {
            return refusal(
                "already_used",
                "this approval was already used; nothing ran",
            );
        }
        Err(()) => {
            return refusal(
                "state_unwritable",
                "the service cannot record the approval as used, so it will not run it",
            );
        }
    }
    log(
        "start",
        &format!(
            "id={id} hash={hash} program={} pid={pid} user={user}",
            argv[0]
        ),
    );
    // What runs is what is held, by the held files' own paths.
    let line = policy::command_line(&approved.argv);
    let env = policy::environment(&run::temp_dir(&data_dir()));
    let result = run::execute(
        &token,
        &approved.argv[0],
        &line,
        &approved.cwd,
        &env,
        secret.as_bytes(),
    );
    drop(approved.held);
    match result {
        Ok(out) => {
            log(
                "ran",
                &format!(
                    "id={id} hash={hash} program={} exit={} timed_out={}",
                    argv[0],
                    out.exit_code.map_or("none".to_string(), |c| c.to_string()),
                    out.timed_out
                ),
            );
            json!({
                "ok": true,
                "exitCode": out.exit_code,
                "stdout": out.stdout,
                "stderr": out.stderr,
                "truncated": out.truncated,
                "timedOut": out.timed_out,
            })
        }
        Err(RunError::Refused(code, message)) => {
            log("failed", &format!("{code} id={id} hash={hash}"));
            refusal(code, &message)
        }
        Err(RunError::WrongPassword) => {
            refusal("logon_failed", "Windows could not check the password")
        }
    }
}

/// How long a switch-off waits for the phone's command to end before saying it has not.
const SWITCH_OFF_LIMIT: Duration = Duration::from_secs(30);

fn handle_stop(request: &Value) -> Value {
    let Some(phone) = str_field(request, "phoneId", 128) else {
        return refusal("invalid", "the phone is missing");
    };
    if run::switch_off(phone, now_ms(), SWITCH_OFF_LIMIT) {
        json!({ "ok": true })
    } else {
        refusal(
            "still_running",
            "the command did not end; it may still be running",
        )
    }
}

fn handle_line(line: &[u8], pid: u32) -> Value {
    let Ok(mut request) = serde_json::from_slice::<Value>(line) else {
        return refusal("invalid", "the request is not JSON");
    };
    let password = match request.get_mut("password").map(Value::take) {
        Some(Value::String(text)) => Some(text),
        _ => None,
    };
    match request.get("op").and_then(Value::as_str) {
        Some("ping") => json!({ "ok": true, "v": 1 }),
        Some("check") => {
            if let Some(text) = password {
                wipe_string(text);
            }
            handle_check(&request)
        }
        Some("keys") => {
            if let Some(text) = password {
                wipe_string(text);
            }
            approval::list()
        }
        Some("verify") => {
            if let Some(text) = password {
                wipe_string(text);
            }
            approval::verify_message(&request)
        }
        Some("owner_keys") => {
            if let Some(text) = password {
                wipe_string(text);
            }
            ownerkeys::list()
        }
        Some("run") => handle_run(&request, password, pid),
        Some("stop") => {
            if let Some(text) = password {
                wipe_string(text);
            }
            handle_stop(&request)
        }
        _ => {
            if let Some(text) = password {
                wipe_string(text);
            }
            refusal("invalid", "unknown request")
        }
    }
}

struct SendHandle(HANDLE);
// SAFETY: a pipe handle is used by one connection thread at a time.
unsafe impl Send for SendHandle {}

const MAX_WORKERS: usize = 4;
const PIPE_INSTANCES: u32 = 8;
static WORKERS: AtomicUsize = AtomicUsize::new(0);

struct WorkerSlot;
impl Drop for WorkerSlot {
    fn drop(&mut self) {
        WORKERS.fetch_sub(1, Ordering::SeqCst);
    }
}

fn reply_busy(pipe: SendHandle) {
    let raw = pipe.0;
    let spawned = std::thread::Builder::new()
        .name("elevated-service-busy".into())
        .spawn(move || {
            let whole = pipe;
            let pipe = whole.0;
            let (done, wait) = std::sync::mpsc::channel::<()>();
            let guard = SendHandle(pipe);
            let watchdog = std::thread::Builder::new()
                .name("elevated-service-busy-wd".into())
                .spawn(move || {
                    let guard = guard;
                    if wait.recv_timeout(Duration::from_secs(1)).is_err() {
                        // SAFETY: `guard.0` is the pipe handle of this connection, still open:
                        // the thread that owns it closes it only after this watchdog is joined.
                        let cancelled =
                            unsafe { windows::Win32::System::IO::CancelIoEx(guard.0, None) };
                        if let Err(error) = cancelled {
                            log(
                                "failed",
                                &format!("the busy reply was not cancelled: {error}"),
                            );
                        }
                    }
                })
                .ok();
            // SAFETY: `pipe.0` is the connected pipe handle this thread was handed; it is owned
            // by no one else, and the `File` closes it once, when dropped below.
            let file = unsafe { File::from_raw_handle(pipe.0) };
            let mut bytes = serde_json::to_vec(&refusal(
                "busy",
                "the service is handling too many connections; try again shortly",
            ))
            .unwrap_or_default();
            bytes.push(b'\n');
            let mut writer = &file;
            if let Err(error) = writer.write_all(&bytes).and_then(|()| file.sync_all()) {
                log("failed", &format!("the busy reply was not sent: {error}"));
            }
            if done.send(()).is_err() {
                log("failed", "the busy watchdog had already ended");
            }
            if let Some(watchdog) = watchdog
                && watchdog.join().is_err()
            {
                log("failed", "the busy watchdog panicked");
            }
            // SAFETY: `pipe` is still the open handle owned by `file`, which is dropped after.
            let disconnected = unsafe { DisconnectNamedPipe(pipe) };
            if let Err(error) = disconnected {
                log(
                    "failed",
                    &format!("the busy connection did not disconnect: {error}"),
                );
            }
            drop(file);
        });
    if spawned.is_err() {
        // SAFETY: `raw` is the connected pipe handle handed to this function; no thread took it.
        let disconnected = unsafe { DisconnectNamedPipe(raw) };
        if let Err(error) = disconnected {
            log(
                "failed",
                &format!("the dropped connection did not disconnect: {error}"),
            );
        }
        // SAFETY: `raw` is owned by no one else, and this `File` closes it once, as it drops.
        drop(unsafe { File::from_raw_handle(raw.0) });
    }
}

fn serve(pipe: SendHandle) {
    let pipe = pipe.0;
    let client = owner_sid().and_then(|owner| verify_pipe_peer_is_sid(pipe.0, &owner).ok()?.pid);
    // SAFETY: `pipe.0` is the connected pipe handle this connection thread was handed; it is
    // owned by no one else, and the `File` closes it once, when dropped at the end of `serve`.
    let file = unsafe { File::from_raw_handle(pipe.0) };
    let reply = match client {
        None => refusal(
            "forbidden",
            &format!("this program is not the {} owner's", config().app_name),
        ),
        Some(_) if run::stopping() => stopping_refusal(),
        Some(pid) => match read_line(&file) {
            Ok(mut line) => {
                // Only after the read: Windows will not impersonate a client it has had no data from.
                CALLER_PIPE.set(pipe.0 as isize);
                let reply = handle_line(&line, pid);
                wipe(&mut line);
                reply
            }
            Err(_) => refusal("invalid", "the request could not be read"),
        },
    };
    let mut bytes = serde_json::to_vec(&reply).unwrap_or_default();
    bytes.push(b'\n');
    let mut writer = &file;
    if let Err(error) = writer.write_all(&bytes).and_then(|()| file.sync_all()) {
        log("failed", &format!("the reply was not sent: {error}"));
    }
    // SAFETY: `pipe` is still the open handle owned by `file`, which is dropped after.
    let disconnected = unsafe { DisconnectNamedPipe(pipe) };
    if let Err(error) = disconnected {
        log(
            "failed",
            &format!("the connection did not disconnect: {error}"),
        );
    }
    drop(file);
}

unsafe fn pipe_instance(first: bool, attributes: &SECURITY_ATTRIBUTES) -> Option<HANDLE> {
    let name = wide(config().pipe_name);
    let open = if first {
        PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE
    } else {
        PIPE_ACCESS_DUPLEX
    };
    // SAFETY: `name` is a NUL-terminated wide string and `attributes` a valid
    // `SECURITY_ATTRIBUTES` (the caller's contract), both alive for the call.
    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            open,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_INSTANCES,
            64 * 1024,
            64 * 1024,
            0,
            Some(attributes),
        )
    };
    (!handle.is_invalid()).then_some(handle)
}

fn serve_forever(owner: &str) -> Result<(), String> {
    let attributes = pipe_security_attributes(
        &[
            AclEntry::full_control("SY"),
            AclEntry::new(owner, ACCESS_PIPE_OWNER_RW),
        ],
        None,
    )
    .map_err(|_| "could not build the pipe's access list".to_string())?;
    // SAFETY: `attributes` owns the pipe's security descriptor and outlives every
    // `pipe_instance` call; `current` and `next` are pipe handles created here, each handed on
    // (to a worker or `reply_busy`) exactly once, after which this loop no longer uses it.
    unsafe {
        let mut current = pipe_instance(true, attributes.as_raw())
            .ok_or_else(|| "the pipe name is already taken".to_string())?;
        loop {
            let connected = match ConnectNamedPipe(current, None) {
                Ok(()) => true,
                Err(e) if (e.code().0 as u32) & 0xFFFF == 535 => true,
                Err(e) => {
                    log("failed", &format!("the pipe did not accept a client: {e}"));
                    std::thread::sleep(Duration::from_millis(50));
                    false
                }
            };
            if !connected {
                if let Err(error) = DisconnectNamedPipe(current) {
                    log(
                        "failed",
                        &format!("a pipe instance did not disconnect: {error}"),
                    );
                }
                continue;
            }
            let next = loop {
                match pipe_instance(false, attributes.as_raw()) {
                    Some(next) => break next,
                    None => std::thread::sleep(Duration::from_millis(200)),
                }
            };
            let handed = SendHandle(current);
            let raw = current;
            if WORKERS.fetch_add(1, Ordering::SeqCst) >= MAX_WORKERS {
                WORKERS.fetch_sub(1, Ordering::SeqCst);
                reply_busy(handed);
            } else if std::thread::Builder::new()
                .name("elevated-service-conn".into())
                .spawn(move || {
                    let _slot = WorkerSlot;
                    serve(handed)
                })
                .is_err()
            {
                WORKERS.fetch_sub(1, Ordering::SeqCst);
                log("failed", "could not start a connection thread");
                // The thread never took the pipe: disconnect it and close it here.
                // SAFETY: `raw` is the connected pipe handle; no thread took it, so it is closed once.
                unsafe {
                    if let Err(error) = DisconnectNamedPipe(raw) {
                        log(
                            "failed",
                            &format!("the dropped connection did not disconnect: {error}"),
                        );
                    }
                    drop(File::from_raw_handle(raw.0));
                }
            }
            current = next;
        }
    }
}

static STATUS_HANDLE: AtomicUsize = AtomicUsize::new(0);

fn report(state: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE, exit: u32) {
    report_checkpoint(state, exit, 0);
}

fn report_checkpoint(
    state: windows::Win32::System::Services::SERVICE_STATUS_CURRENT_STATE,
    exit: u32,
    checkpoint: u32,
) {
    let handle = SERVICE_STATUS_HANDLE(STATUS_HANDLE.load(Ordering::SeqCst) as *mut c_void);
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP
        } else {
            0
        },
        dwWin32ExitCode: exit,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: checkpoint,
        dwWaitHint: 10_000,
    };
    // SAFETY: `handle` is the status handle the service control manager gave `service_main`
    // (or null before then, which Windows refuses); `status` is a local that outlives the call.
    let set = unsafe { SetServiceStatus(handle, &status) };
    if let Err(error) = set {
        log(
            "failed",
            &format!("the service status was not reported: {error}"),
        );
    }
}

/// Returns once no command is running and the connection workers have ended, calling `pending`
/// before each wait. `run_checked` holds `RUN_LOCK` until `run::execute` has seen its process end
/// and the pinned files are released, so that wait has no limit. The workers then only have their
/// result to log and their reply to send; one still busy after `reply_limit` (a client that never
/// writes or reads) is left behind. The lock is returned so that no command starts afterwards.
fn wait_until_idle(
    poll: Duration,
    reply_limit: Duration,
    mut pending: impl FnMut(),
) -> MutexGuard<'static, ()> {
    let idle = loop {
        match RUN_LOCK.try_lock() {
            Ok(guard) => break guard,
            Err(TryLockError::Poisoned(poisoned)) => break poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => {
                pending();
                std::thread::sleep(poll);
            }
        }
    };
    let since = Instant::now();
    while WORKERS.load(Ordering::SeqCst) > 0 && since.elapsed() < reply_limit {
        pending();
        std::thread::sleep(poll);
    }
    idle
}

/// Ends the running program's job, then exits once the run is over and its reply has been sent,
/// reporting stop-pending progress to the service manager meanwhile.
fn stop_and_exit() {
    run::stop();
    let mut checkpoint = 0;
    let _idle = wait_until_idle(STOP_POLL, STOP_REPLY_LIMIT, || {
        checkpoint += 1;
        report_checkpoint(SERVICE_STOP_PENDING, 0, checkpoint);
    });
    report(SERVICE_STOPPED, 0);
    std::process::exit(0);
}

unsafe extern "system" fn control(
    code: u32,
    _kind: u32,
    _data: *mut c_void,
    _ctx: *mut c_void,
) -> u32 {
    if code == SERVICE_CONTROL_STOP {
        report(SERVICE_STOP_PENDING, 0);
        // The wait is on its own thread, so this handler returns to the service manager at once.
        let spawned = std::thread::Builder::new()
            .name("elevated-service-stop".into())
            .spawn(stop_and_exit);
        if spawned.is_err() {
            stop_and_exit();
        }
    }
    0
}

fn start_checks() -> Result<String, String> {
    let exe = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .ok()
        .and_then(|p| policy::plain(&p))
        .ok_or("cannot tell where the service runs from")?;
    let expected = install_dir().join(config().exe_name);
    let same_path = |a: &Path, b: &Path| {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    };
    if !same_path(&exe, &expected) || !policy::locked_down(&exe, false) {
        return Err("the service is not running from its locked install folder".to_string());
    }
    if !policy::locked_down(&data_dir(), true) {
        return Err("the service's data folder can be changed by non-administrators".to_string());
    }
    owner_sid().ok_or_else(|| "no owner recorded".to_string())
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut PWSTR) {
    // SAFETY: called by the service control manager on its own thread; `name` is a NUL-terminated
    // wide string alive for the call, and `control` has the handler signature Windows expects.
    unsafe {
        let name = wide(config().service_name);
        let Ok(handle) = RegisterServiceCtrlHandlerExW(PCWSTR(name.as_ptr()), Some(control), None)
        else {
            return;
        };
        STATUS_HANDLE.store(handle.0 as usize, Ordering::SeqCst);
        report(SERVICE_START_PENDING, 0);
        match start_checks() {
            Ok(owner) => {
                prune_used();
                report(SERVICE_RUNNING, 0);
                log("start", "service started");
                if let Err(why) = serve_forever(&owner) {
                    log("failed", &why);
                    report(SERVICE_STOPPED, 1);
                }
            }
            Err(why) => {
                log("failed", &why);
                report(SERVICE_STOPPED, 1);
            }
        }
    }
}

pub fn run_as_service() -> Result<(), String> {
    let name = wide(config().service_name);
    let table = [
        SERVICE_TABLE_ENTRYW {
            lpServiceName: PWSTR(name.as_ptr() as *mut u16),
            lpServiceProc: Some(service_main),
        },
        SERVICE_TABLE_ENTRYW::default(),
    ];
    // SAFETY: `table` is a table of entries ended by a zeroed one, and `name` (which the first
    // entry points at) stays alive until this call, which blocks for the life of the service, returns.
    unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) }
        .map_err(|e| format!("not started by the service manager: {e}"))
}

struct Sc(SC_HANDLE);

impl Drop for Sc {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a service or service-manager handle this `Sc` alone owns; it is
        // closed once, as the value is dropped.
        let closed = unsafe { CloseServiceHandle(self.0) };
        if let Err(error) = closed {
            log(
                "failed",
                &format!("a service handle did not close: {error}"),
            );
        }
    }
}

pub(crate) fn is_elevated() -> bool {
    // SAFETY: the process pseudo-handle is always valid; `token` is owned by the `Owned` made
    // from it (closed once); `elevation` and `returned` are locals that outlive the call.
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let token = Owned(token);
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some(std::ptr::addr_of_mut!(elevation).cast::<c_void>()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
        .is_ok()
            && elevation.TokenIsElevated != 0
    }
}

fn create_locked_dir(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path.parent()
        && !parent.is_dir()
        && parent.parent().is_some()
    {
        create_locked_dir(parent)?;
    }
    // SAFETY: `sddl` and `name` are NUL-terminated wide strings that outlive the calls;
    // `descriptor` is allocated by Windows, referenced only by `attributes` for the one
    // `CreateDirectoryW` call, and freed once with `LocalFree` right after it.
    unsafe {
        let sddl = wide("D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )
        .map_err(|_| "could not build the folder's access list".to_string())?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let name = wide(&path.to_string_lossy());
        let made = windows::Win32::Storage::FileSystem::CreateDirectoryW(
            PCWSTR(name.as_ptr()),
            Some(&attributes),
        );
        let _ = LocalFree(Some(HLOCAL(descriptor.0)));
        made.map_err(|e| format!("could not create {}: {e}", path.display()))
    }
}

fn stop_service(scm: &Sc) {
    // SAFETY: `scm.0` is the open service-manager handle; `name` is a NUL-terminated wide string
    // alive for the call; the service handle is owned by `Sc` (closed once); `status` is a local.
    unsafe {
        let name = wide(config().service_name);
        let Ok(service) = OpenServiceW(scm.0, PCWSTR(name.as_ptr()), SERVICE_ALL_ACCESS) else {
            return;
        };
        let service = Sc(service);
        let mut status = SERVICE_STATUS::default();
        ControlService(service.0, SERVICE_CONTROL_STOP, &mut status).unwrap_or_default();
        rightkit_daemon::poll_until(Duration::from_millis(250 * 40), || {
            QueryServiceStatus(service.0, &mut status).is_ok()
                && status.dwCurrentState == SERVICE_STOPPED
        });
    }
}

pub fn install(owner: &str) -> Result<(), String> {
    if !is_elevated() {
        return Err("install must run elevated".to_string());
    }
    if !(owner.starts_with("S-1-5-21-") || owner.starts_with("S-1-12-1-"))
        || !owner
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'-' || b == b'S')
        || run::owner_account(owner).is_none()
    {
        return Err("the owner is not a user account on this computer".to_string());
    }
    let source = std::env::current_exe().map_err(|e| e.to_string())?;

    let data = data_dir();
    create_locked_dir(&data)?;
    if !policy::locked_down(&data, true) {
        return Err(format!(
            "{} can be changed by non-administrators; remove it and retry",
            data.display()
        ));
    }
    // Keys with no owner on record are not this owner's either.
    if owner_sid().is_none_or(|before| before != owner) {
        forget(&["phones.json", "owner-keys.json"]);
    }
    std::fs::write(data.join("owner.sid"), format!("{owner}\n")).map_err(|e| e.to_string())?;

    let dir = install_dir();
    create_locked_dir(&dir)?;
    let target = dir.join(config().exe_name);
    // SAFETY: every handle opened here is wrapped in `Sc` (closed once); the wide strings are
    // NUL-terminated and live to the end of the block; `description` points at `text`, which
    // outlives the `ChangeServiceConfig2W` call; the service handle is valid for each call.
    unsafe {
        let scm = Sc(
            OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS)
                .map_err(|e| format!("cannot open the service manager: {e}"))?,
        );
        stop_service(&scm);

        let staged = dir.join(format!("{}.new", config().exe_name));
        File::open(&source)
            .and_then(|mut from| {
                let mut to = File::create(&staged)?;
                std::io::copy(&mut from, &mut to)?;
                to.sync_all()
            })
            .map_err(|e| format!("cannot copy the service: {e}"))?;
        rightkit_fs::publish_file(&staged, &target)
            .map_err(|e| format!("cannot place the service: {e}"))?;
        if !policy::locked_down(&target, false) {
            if let Err(error) = std::fs::remove_file(&target) {
                log(
                    "failed",
                    &format!("the rejected service file was not removed: {error}"),
                );
            }
            return Err(format!(
                "{} can be changed by non-administrators; install removed",
                dir.display()
            ));
        }

        let name = wide(config().service_name);
        let quoted = wide(&format!("\"{}\" --service", target.display()));
        let service = match OpenServiceW(scm.0, PCWSTR(name.as_ptr()), SERVICE_ALL_ACCESS) {
            Ok(service) => Sc(service),
            Err(_) => Sc(CreateServiceW(
                scm.0,
                PCWSTR(name.as_ptr()),
                PCWSTR(wide(config().display_name).as_ptr()),
                SERVICE_ALL_ACCESS,
                SERVICE_WIN32_OWN_PROCESS,
                SERVICE_AUTO_START,
                SERVICE_ERROR_NORMAL,
                PCWSTR(quoted.as_ptr()),
                PCWSTR::null(),
                None,
                PCWSTR::null(),
                PCWSTR::null(),
                PCWSTR::null(),
            )
            .map_err(|e| format!("cannot register the service: {e}"))?),
        };
        let mut text = wide(config().description);
        let description = SERVICE_DESCRIPTIONW {
            lpDescription: PWSTR(text.as_mut_ptr()),
        };
        if let Err(error) = ChangeServiceConfig2W(
            service.0,
            SERVICE_CONFIG_DESCRIPTION,
            Some(std::ptr::addr_of!(description).cast::<c_void>()),
        ) {
            log(
                "failed",
                &format!("the service description was not set: {error}"),
            );
        }
        StartServiceW(service.0, None).map_err(|e| format!("cannot start the service: {e}"))?;
    }
    log("install", &format!("installed for {owner}"));
    Ok(())
}

fn forget(names: &[&str]) {
    for name in names {
        if let Err(error) = std::fs::remove_file(data_dir().join(name))
            && error.kind() != std::io::ErrorKind::NotFound
        {
            log("failed", &format!("{name} was not removed: {error}"));
        }
    }
}

pub fn uninstall() -> Result<(), String> {
    if !is_elevated() {
        return Err("uninstall must run elevated".to_string());
    }
    // SAFETY: the service-manager and service handles are wrapped in `Sc` (closed once); `name`
    // is a NUL-terminated wide string that outlives the calls.
    unsafe {
        let scm = Sc(
            OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS)
                .map_err(|e| format!("cannot open the service manager: {e}"))?,
        );
        stop_service(&scm);
        let name = wide(config().service_name);
        if let Ok(service) = OpenServiceW(scm.0, PCWSTR(name.as_ptr()), SERVICE_ALL_ACCESS) {
            let service = Sc(service);
            DeleteService(service.0).map_err(|e| format!("cannot remove the service: {e}"))?;
        }
    }
    let install = install_dir();
    let leftover = match rightkit_fs::remove_tree(&install, &rightkit_fs::RemoveOptions::new()) {
        Ok(report) if report.retained == 0 => None,
        Ok(report) => Some(format!(
            "{} entries of {} could not be removed",
            report.retained,
            install.display()
        )),
        Err(error) => Some(format!("cannot remove {}: {error}", install.display())),
    };
    // The approval keys go with the owner record: a later install may be another person's.
    forget(&["owner.sid", "phones.json", "owner-keys.json"]);
    log("install", "uninstalled");
    leftover.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    // Only paths that refuse before any disk write, log line, event-log entry or elevated logon
    // are exercised here. Anything that would reach `log`, `consume`, `run::execute` or a
    // machine-changing call (install, uninstall, enrol, revoke) is out of reach by design.
    use super::*;

    fn request(id: &str, issued: u64, hash: &str) -> Value {
        json!({
            "id": id,
            "machine": "machine-1",
            "program": "prog-1",
            "hash": hash,
            "argv": ["cmd", "/c", "x"],
            "cwd": r"C:\Windows\System32",
            "issuedMs": issued,
        })
    }

    #[test]
    fn a_stop_waits_for_the_running_command_and_its_worker_but_not_for_a_stuck_one() {
        static RELEASED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        WORKERS.fetch_add(1, Ordering::SeqCst);
        let (locked, is_locked) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let slot = WorkerSlot;
            let running = RUN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            locked.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(100));
            drop(running);
            // The reply is sent after the command's lock is free.
            std::thread::sleep(Duration::from_millis(100));
            RELEASED.store(true, Ordering::SeqCst);
            drop(slot);
        });
        is_locked.recv().unwrap();
        let mut reports = 0;
        let idle = wait_until_idle(Duration::from_millis(10), Duration::from_secs(30), || {
            reports += 1
        });
        assert!(RELEASED.load(Ordering::SeqCst));
        assert!(reports > 0);
        drop(idle);
        worker.join().unwrap();

        WORKERS.fetch_add(1, Ordering::SeqCst);
        let stuck = WorkerSlot;
        drop(wait_until_idle(
            Duration::from_millis(10),
            Duration::from_millis(50),
            || {},
        ));
        drop(stuck);
    }

    #[test]
    fn a_stop_names_its_phone_and_answers_at_once_when_nothing_runs() {
        assert_eq!(handle_line(br#"{"op":"stop"}"#, 1)["code"], "invalid");
        let reply = handle_line(br#"{"op":"stop","phoneId":"dev_idle"}"#, 1);
        assert_eq!(reply["ok"], true);
    }

    #[test]
    fn a_line_that_is_not_json_is_refused() {
        crate::install_test_config();
        let reply = handle_line(b"ping", 1);
        assert_eq!(reply["code"], "invalid");
        assert_eq!(reply["message"], "the request is not JSON");
    }

    #[test]
    fn unknown_and_missing_operations_are_refused() {
        crate::install_test_config();
        assert_eq!(
            handle_line(br#"{"op":"reboot"}"#, 1)["message"],
            "unknown request"
        );
        assert_eq!(
            handle_line(br#"{"argv":["cmd"]}"#, 1)["message"],
            "unknown request"
        );
    }

    #[test]
    fn ping_answers_with_the_protocol_version() {
        assert_eq!(
            handle_line(br#"{"op":"ping"}"#, 1),
            json!({ "ok": true, "v": 1 })
        );
    }

    #[test]
    fn a_verify_request_without_its_signed_fields_is_refused() {
        crate::install_test_config();
        let reply = handle_line(br#"{"op":"verify","keyId":"k1"}"#, 1);
        assert_eq!(reply["code"], "sig_invalid");
        assert_eq!(reply["message"], "the signed answer is incomplete");
    }

    #[test]
    fn a_run_without_a_usable_password_is_refused_before_anything_else() {
        crate::install_test_config();
        let no_password = handle_line(br#"{"op":"run","argv":["cmd","/c","x"]}"#, 1);
        assert_eq!(no_password["code"], "password_required");
        let not_text = handle_line(br#"{"op":"run","password":5,"argv":["cmd"]}"#, 1);
        assert_eq!(not_text["code"], "password_required");
        let empty = handle_line(br#"{"op":"run","password":""}"#, 1);
        assert_eq!(empty["code"], "password_required");
        let two_lines = handle_line(br#"{"op":"run","password":"two\nlines"}"#, 1);
        assert_eq!(two_lines["code"], "password_required");
        let too_long = format!(r#"{{"op":"run","password":"{}"}}"#, "x".repeat(513));
        assert_eq!(
            handle_line(too_long.as_bytes(), 1)["code"],
            "password_required"
        );
    }

    #[test]
    fn a_run_with_a_password_but_no_request_fields_is_incomplete() {
        crate::install_test_config();
        let reply = handle_line(br#"{"op":"run","password":"x"}"#, 1);
        assert_eq!(reply["code"], "invalid");
        assert_eq!(reply["message"], "the request is incomplete");
    }

    #[test]
    fn a_check_without_a_usable_command_list_is_refused() {
        crate::install_test_config();
        assert_eq!(
            handle_line(br#"{"op":"check"}"#, 1)["message"],
            "the command is missing"
        );
        assert_eq!(
            handle_line(br#"{"op":"check","argv":[]}"#, 1)["message"],
            "the command is missing"
        );
        assert_eq!(
            handle_line(br#"{"op":"check","argv":["cmd", 4]}"#, 1)["message"],
            "the command is missing"
        );
        let too_many = format!(
            r#"{{"op":"check","argv":[{}]}}"#,
            vec!["\"x\""; 65].join(",")
        );
        assert_eq!(
            handle_line(too_many.as_bytes(), 1)["message"],
            "the command is missing"
        );
    }

    #[test]
    fn a_command_list_has_between_one_and_sixty_four_text_items() {
        assert_eq!(string_list(None), None);
        assert_eq!(string_list(Some(&json!("cmd"))), None);
        assert_eq!(string_list(Some(&json!([]))), None);
        assert_eq!(string_list(Some(&json!(["cmd", 1]))), None);
        assert_eq!(
            string_list(Some(&json!(["cmd", "/c"]))),
            Some(vec!["cmd".to_string(), "/c".to_string()])
        );
        let full: Vec<Value> = (0..64).map(|i| json!(format!("a{i}"))).collect();
        assert_eq!(
            string_list(Some(&Value::Array(full))).map(|v| v.len()),
            Some(64)
        );
        let over: Vec<Value> = (0..65).map(|i| json!(format!("a{i}"))).collect();
        assert_eq!(string_list(Some(&Value::Array(over))), None);
    }

    #[test]
    fn plain_text_is_non_empty_bounded_and_free_of_control_characters() {
        assert!(plain_text("abc", 3));
        assert!(!plain_text("abcd", 3));
        assert!(!plain_text("", 3));
        assert!(!plain_text("a\tb", 3));
        assert!(!plain_text("a\0b", 3));
    }

    #[test]
    fn the_state_folder_sits_under_the_base_folder_named_by_the_config() {
        crate::install_test_config();
        assert_eq!(
            app_dir(PathBuf::from(r"C:\ProgramData")),
            PathBuf::from(r"C:\ProgramData\Testapp")
        );
    }

    #[test]
    fn run_refuses_a_request_id_that_is_not_one_the_app_made() {
        crate::install_test_config();
        let now = now_ms();
        let hash = "0".repeat(64);
        assert_eq!(
            run_checked(&request("other-0001", now, &hash), "pw", 1)["code"],
            "invalid"
        );
        assert_eq!(
            run_checked(&request("req-0001_x", now, &hash), "pw", 1)["code"],
            "invalid"
        );
    }

    #[test]
    fn run_refuses_a_request_that_is_too_old_or_from_the_future() {
        crate::install_test_config();
        let now = now_ms();
        let hash = "0".repeat(64);
        let old = request("req-0001", now - ISSUED_MAX_MS - 1_000, &hash);
        assert_eq!(run_checked(&old, "pw", 1)["code"], "expired");
        let future = request("req-0001", now + 120_000, &hash);
        assert_eq!(run_checked(&future, "pw", 1)["code"], "expired");
    }

    #[test]
    fn run_refuses_a_request_with_a_missing_field() {
        crate::install_test_config();
        let mut missing = request("req-0001", now_ms(), &"0".repeat(64));
        missing.as_object_mut().unwrap().remove("issuedMs");
        assert_eq!(run_checked(&missing, "pw", 1)["code"], "invalid");
    }

    #[test]
    fn run_refuses_a_command_that_is_not_the_approved_hash() {
        crate::install_test_config();
        let reply = run_checked(&request("req-0001", now_ms(), &"0".repeat(64)), "pw", 1);
        assert_eq!(reply["code"], "hash_mismatch");
    }

    #[test]
    fn install_refuses_an_owner_that_is_not_a_user_account_before_changing_anything() {
        crate::install_test_config();
        for owner in ["S-1-5-32-544", "not-a-sid", "S-1-5-21-1-2-3 x"] {
            let err = install(owner).unwrap_err();
            assert!(
                err == "install must run elevated"
                    || err == "the owner is not a user account on this computer",
                "{owner}: {err}"
            );
        }
    }
}
