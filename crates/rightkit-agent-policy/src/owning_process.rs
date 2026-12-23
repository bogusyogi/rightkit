//! Owning-process protection for shell commands (CR1 / issue #53).
//!
//! An agent shell command must not be able to terminate the host app daemon or
//! host process, its process group, or any host process by name. This
//! check is an unconditional deny: it applies in every permission mode
//! (including bypass) because it protects the runtime that enforces policy.
//!
//! The protected identity comes only from the running process itself
//! ([`std::process::id`] and, on Unix, `getpgrp`). It is never read from the
//! network or from agent-supplied input.
//!
//! Scope is deliberately narrow. Killing any other user process stays under the
//! normal approval path. The matcher is lexical: it recognises kill-class
//! commands in command position (directly or behind common wrappers/shells) and
//! checks their arguments for the protected pid, process group, broadcast
//! targets (`-1`, `0`), `$PPID`, or a host binary name. It cannot see
//! through arbitrary indirection (computed pids, scripts on disk); OS-level
//! process-group isolation of spawned shells remains the backstop.

use crate::shell_stages::split_pipelines;

/// Identity of the process the policy must keep alive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwningProcess {
    pub pid: u32,
    /// Process group id when the platform has one (Unix).
    pub pgid: Option<u32>,
}

impl OwningProcess {
    /// The current process, read from the OS.
    pub fn current() -> Self {
        Self {
            pid: std::process::id(),
            pgid: current_pgid(),
        }
    }
}

#[cfg(unix)]
fn current_pgid() -> Option<u32> {
    // SAFETY: getpgrp has no preconditions and cannot fail.
    let pgid = unsafe { libc::getpgrp() };
    u32::try_from(pgid).ok()
}

#[cfg(not(unix))]
fn current_pgid() -> Option<u32> {
    None
}

/// Base binary name used until the host calls [`set_protected_process_name`].
pub const DEFAULT_PROTECTED_PROCESS_NAME: &str = "agenthost";

static PROTECTED_BASE: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// Set the host's own binary base name (for example `myapp`). The protected
/// set becomes `myapp`, `myappd`, `myapp-daemon`, `myapp-cli`, `myapp-tui` and
/// `myapp-host`; lifecycle commands (`myapp stop`) and service-manager commands
/// naming it are refused. Call once at startup, before any policy check.
pub fn set_protected_process_name(base: &str) {
    let base = base.trim().to_ascii_lowercase();
    if base.is_empty() {
        return;
    }
    if let Ok(mut slot) = PROTECTED_BASE.write() {
        *slot = Some(base);
    }
}

/// The current protected base name.
pub fn protected_process_name() -> String {
    PROTECTED_BASE
        .read()
        .ok()
        .and_then(|slot| slot.clone())
        .unwrap_or_else(|| DEFAULT_PROTECTED_PROCESS_NAME.to_string())
}

/// Name the denial reasons use for the host until the host calls [`set_host_product_name`].
pub const DEFAULT_HOST_PRODUCT_NAME: &str = "host";

static HOST_PRODUCT_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Set the host's product name as denial reasons spell it (for example `MyApp`). Reasons read
/// "the MyApp runtime itself", "myapp stop/serve/restart/service control" and "target is the
/// myapp process by name": the name as given, then lower-cased. Unset, all three say `host`.
/// Wording only, the protected set comes from [`set_protected_process_name`]. Call once at
/// startup; returns `false` (and changes nothing) if a name was already set or `name` is empty.
pub fn set_host_product_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && HOST_PRODUCT_NAME.set(name.to_string()).is_ok()
}

fn host_display_name() -> &'static str {
    HOST_PRODUCT_NAME
        .get()
        .map(String::as_str)
        .unwrap_or(DEFAULT_HOST_PRODUCT_NAME)
}

fn host_lower_name() -> String {
    host_display_name().to_ascii_lowercase()
}

fn protected_names() -> Vec<String> {
    let base = protected_process_name();
    ["", "d", "-daemon", "-cli", "-tui", "-host"]
        .iter()
        .map(|suffix| format!("{base}{suffix}"))
        .collect()
}

const KILL_COMMANDS: &[&str] = &[
    "kill",
    "pkill",
    "killall",
    "killall5",
    "skill",
    "taskkill",
    "tskill",
    "pskill",
    "stop-process",
    "spps",
    "wmic",
];

/// Upstream pipeline stages whose arguments commonly select the kill target.
const PID_PRODUCERS: &[&str] = &[
    "pgrep",
    "pidof",
    "ps",
    "tasklist",
    "get-process",
    "gps",
    "get-ciminstance",
    "get-wmiobject",
    "grep",
    "egrep",
    "fgrep",
    "awk",
    "select-string",
    "where-object",
    "findstr",
];

/// Tokens that may precede a kill command while it is still in command position.
const WRAPPERS: &[&str] = &[
    "sudo",
    "doas",
    "xargs",
    "env",
    "nohup",
    "timeout",
    "command",
    "exec",
    "time",
    "nice",
    "ionice",
    "setsid",
    "stdbuf",
    "builtin",
    "bash",
    "sh",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "powershell",
    "pwsh",
    "cmd",
    "call",
    "start",
    "then",
    "do",
    "else",
    "!",
    "start-process",
    "invoke-expression",
    "iex",
    "bypass",
    "unrestricted",
    "remotesigned",
];

/// Path of the daemon's exclusive lock/owner file (records the daemon pid).
/// Registered once by the daemon after it acquires ownership; the recorded pid
/// is protected in addition to this process, so a host/engine that is not the
/// daemon still refuses to signal it.
static DAEMON_LOCK_PATH: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

/// Register the daemon owner-file path whose recorded pid must stay alive.
pub fn register_daemon_lock_path(path: std::path::PathBuf) {
    if let Ok(mut slot) = DAEMON_LOCK_PATH.lock() {
        *slot = Some(path);
    }
}

fn daemon_lock_owner() -> Option<OwningProcess> {
    let path = DAEMON_LOCK_PATH.lock().ok()?.clone()?;
    let pid = std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|&pid| pid > 0)?;
    Some(OwningProcess { pid, pgid: None })
}

/// Return a deny reason when `command` tries to signal or terminate the owning
/// process, its process group, the daemon recorded in its lock file, or a
/// host process by name, or to stop/restart the daemon via the CLI or a
/// service manager.
pub fn owning_process_kill_reason(command: &str, owner: &OwningProcess) -> Option<String> {
    if let Some(reason) = owning_process_kill_reason_for(command, owner) {
        return Some(reason);
    }
    if let Some(daemon) = daemon_lock_owner() {
        if daemon.pid != owner.pid {
            if let Some(reason) = owning_process_kill_reason_for(command, &daemon) {
                return Some(reason);
            }
        }
    }
    None
}

const CLI_LIFECYCLE_VERBS: &[&str] = &[
    "stop",
    "serve",
    "restart",
    "shutdown",
    "service",
    "kill",
    "uninstall",
];

const SERVICE_MANAGERS: &[&str] = &[
    "systemctl",
    "service",
    "launchctl",
    "sc",
    "net",
    "net1",
    "stop-service",
    "restart-service",
    "remove-service",
];

const SERVICE_VERBS: &[&str] = &[
    "stop",
    "restart",
    "kill",
    "disable",
    "mask",
    "reload",
    "try-restart",
    "reload-or-restart",
    "unload",
    "bootout",
    "remove",
    "delete",
    "kickstart",
    "-k",
];

fn is_lifecycle_binary(token: &str) -> bool {
    let base = protected_process_name();
    let token = normalize_command(token);
    token == base || token == format!("{base}d") || token == format!("{base}-daemon")
}

fn owning_process_kill_reason_for(command: &str, owner: &OwningProcess) -> Option<String> {
    for pipeline in split_pipelines(command) {
        for (index, stage) in pipeline.iter().enumerate() {
            if let Some(reason) = check_lifecycle_stage(stage) {
                return Some(reason);
            }
            let Some(kill_at) = kill_command_position(stage) else {
                continue;
            };
            let head = normalize_command(&stage[kill_at]);
            let args = &stage[kill_at + 1..];
            if let Some(reason) = check_kill_args(&head, args, owner) {
                return Some(reason);
            }
            // `pgrep myapp | xargs kill`: upstream stages feed the kill.
            for upstream in &pipeline[..index] {
                let Some(first) = upstream.first() else {
                    continue;
                };
                if PID_PRODUCERS.contains(&normalize_command(first).as_str()) {
                    if let Some(reason) = check_target_tokens(&upstream[1..], owner, false) {
                        return Some(reason);
                    }
                }
            }
        }
    }
    None
}

/// `myapp stop|serve|restart|service ...` and service-manager commands
/// (`systemctl stop myapp`, `sc stop myapp`, `launchctl bootout ...`)
/// that target the daemon.
fn check_lifecycle_stage(stage: &[String]) -> Option<String> {
    if let Some(at) = command_position(stage, &is_lifecycle_binary) {
        let args = &stage[at + 1..];
        let service_status_only = args.iter().any(|a| clean(a).eq_ignore_ascii_case("status"));
        for arg in args {
            let a = clean(arg).to_ascii_lowercase();
            if CLI_LIFECYCLE_VERBS.contains(&a.as_str()) && !(a == "service" && service_status_only)
            {
                return Some(deny(&format!(
                    "{} stop/serve/restart/service control",
                    host_lower_name()
                )));
            }
        }
    }
    let base = protected_process_name();
    if let Some(at) = command_position(stage, &|t| {
        SERVICE_MANAGERS.contains(&normalize_command(t).as_str())
    }) {
        let head = normalize_command(&stage[at]);
        let args = &stage[at + 1..];
        let targets_daemon = args
            .iter()
            .any(|a| clean(a).to_ascii_lowercase().contains(base.as_str()));
        let implicit_stop = matches!(
            head.as_str(),
            "stop-service" | "restart-service" | "remove-service"
        );
        let has_verb = implicit_stop
            || args
                .iter()
                .any(|a| SERVICE_VERBS.contains(&clean(a).to_ascii_lowercase().as_str()));
        if targets_daemon && has_verb {
            return Some(deny("service manager command targets the daemon"));
        }
    }
    None
}

fn deny(what: &str) -> String {
    format!(
        "refusing to signal or terminate the {} runtime itself ({what}); \
         owning-process protection cannot be approved or bypassed",
        host_display_name()
    )
}

fn check_kill_args(head: &str, args: &[String], owner: &OwningProcess) -> Option<String> {
    if head == "wmic"
        && !args.iter().any(|a| {
            let a = a.to_ascii_lowercase();
            a == "terminate" || a == "delete"
        })
    {
        return None;
    }
    if head == "killall5" {
        return Some(deny("killall5 signals every process"));
    }
    if head == "kill" {
        if let Some(reason) = check_kill_signal_targets(args) {
            return Some(reason);
        }
    }
    check_target_tokens(args, owner, true)
}

/// POSIX `kill` argument grammar: broadcast targets after the signal spec.
fn check_kill_signal_targets(args: &[String]) -> Option<String> {
    let mut rest: &[String] = args;
    if let Some(first) = rest.first() {
        let f = first.to_ascii_lowercase();
        if matches!(f.as_str(), "-s" | "-n" | "--signal") {
            rest = &rest[2.min(rest.len())..];
        } else if f != "--" && f.starts_with('-') && rest.len() > 1 {
            rest = &rest[1..];
        }
    }
    if rest.first().map(String::as_str) == Some("--") {
        rest = &rest[1..];
    }
    for target in rest {
        let t = clean(target);
        if t == "-1" || t == "0" {
            return Some(deny("broadcast kill target includes the daemon"));
        }
    }
    None
}

fn check_target_tokens(args: &[String], owner: &OwningProcess, allow_ppid: bool) -> Option<String> {
    for raw in args {
        for candidate in candidates(raw) {
            if allow_ppid && is_ppid_reference(&candidate) {
                return Some(deny("$PPID may be the daemon"));
            }
            if let Some(reason) = match_numeric(&candidate, owner) {
                return Some(reason);
            }
            if is_protected_name(&candidate) {
                return Some(deny(&format!(
                    "target is the {} process by name",
                    host_lower_name()
                )));
            }
        }
    }
    None
}

fn match_numeric(candidate: &str, owner: &OwningProcess) -> Option<String> {
    let (negative, digits) = match candidate.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, candidate),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value: u64 = digits.parse().ok()?;
    if value == 0 {
        return None;
    }
    let is_pid = value == u64::from(owner.pid);
    let is_pgid = owner.pgid.is_some_and(|g| value == u64::from(g));
    if negative && (is_pid || is_pgid) {
        return Some(deny("target is the daemon's process group"));
    }
    if !negative && is_pid {
        return Some(deny("target pid is the daemon"));
    }
    if !negative && is_pgid {
        // A bare number equal to the group id is the group leader's pid.
        return Some(deny("target pid is the daemon's process group leader"));
    }
    None
}

fn is_ppid_reference(candidate: &str) -> bool {
    let c = candidate.trim_start_matches('-').to_ascii_lowercase();
    matches!(c.as_str(), "$ppid" | "${ppid}")
}

fn is_protected_name(candidate: &str) -> bool {
    let base = candidate.rsplit(['/', '\\']).next().unwrap_or(candidate);
    let lower = base.to_ascii_lowercase();
    let trimmed = lower.trim_matches(|c| c == '*' || c == '?');
    let stem = trimmed.strip_suffix(".exe").unwrap_or(trimmed);
    let stem = stem.trim_matches(|c| c == '*' || c == '?');
    !stem.is_empty() && protected_names().iter().any(|n| n == stem)
}

fn clean(token: &str) -> String {
    token
        .trim_matches(|c: char| c == '\'' || c == '"' || c == ',' || c == ';')
        .to_string()
}

/// Split one argument into comparable candidates: handles `-Id:123`,
/// `name='myapp.exe'`, and `Stop-Process -Id 1,2`.
fn candidates(token: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |s: &str| {
        let c = clean(s);
        if !c.is_empty() {
            out.push(c);
        }
    };
    push(token);
    for part in token.split([',', '=', ':']) {
        push(part);
    }
    out
}

fn normalize_command(token: &str) -> String {
    let base = token.rsplit(['/', '\\']).next().unwrap_or(token);
    let lower = base.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

/// Index of a kill-class command in command position, if any.
fn kill_command_position(stage: &[String]) -> Option<usize> {
    command_position(stage, &|token| {
        KILL_COMMANDS.contains(&normalize_command(token).as_str())
    })
}

/// Index of the first token matching `is_target` while every earlier token is a
/// wrapper, flag, or env assignment (i.e. still in command position).
fn command_position(stage: &[String], is_target: &dyn Fn(&str) -> bool) -> Option<usize> {
    for (index, token) in stage.iter().enumerate() {
        if is_target(token) {
            return Some(index);
        }
        let lower = token.to_ascii_lowercase();
        let passable = WRAPPERS.contains(&lower.as_str())
            || lower.starts_with('-')
            || (lower.starts_with('/') && lower.len() <= 3)
            || lower.bytes().all(|b| b.is_ascii_digit())
            || is_env_assignment(token);
        if !passable {
            return None;
        }
    }
    None
}

fn is_env_assignment(token: &str) -> bool {
    match token.split_once('=') {
        Some((key, _)) => {
            !key.is_empty()
                && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !key.chars().next().is_some_and(|c| c.is_ascii_digit())
        }
        None => false,
    }
}

// ---------------------------------------------------------------------------------------------
// Daemon self-protection (STATUS B-17): the shell may not read the daemon's discovery record or
// the state root's secrets, and may not stop the daemon that owns it, directly or through
// indirection (a variable, a concatenated name, a script on disk). It is off until the host
// turns it on with [`set_daemon_self_protection`]; once on it applies in every permission mode,
// Bypass included, and cannot be approved. The matcher is lexical and bounded. The OS sandbox
// (Landlock withhold, AppContainer scope) stays the enforcing backstop for what text cannot show.
// ---------------------------------------------------------------------------------------------

static DAEMON_SELF_PROTECTION: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Turn the daemon self-protection on or off, once per process. Returns `false` and changes
/// nothing when a choice was already made. Off until the host sets it.
pub fn set_daemon_self_protection(enabled: bool) -> bool {
    DAEMON_SELF_PROTECTION.set(enabled).is_ok()
}

/// Whether the daemon self-protection is on (`false` until the host sets it).
pub fn daemon_self_protection() -> bool {
    DAEMON_SELF_PROTECTION.get().copied().unwrap_or(false)
}

static PROTECTED_STATE_PATHS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Register a file or folder (for example the state root, or the folder holding the daemon token)
/// that a shell command must not name. Matched case-insensitively, `\` read as `/`, anywhere in
/// the command text. An empty path is ignored.
pub fn register_protected_state_path(path: &std::path::Path) {
    let text = path
        .to_string_lossy()
        .to_ascii_lowercase()
        .replace('\\', "/");
    let text = text.trim_end_matches('/').to_string();
    if text.is_empty() {
        return;
    }
    if let Ok(mut paths) = PROTECTED_STATE_PATHS.lock() {
        if !paths.contains(&text) {
            paths.push(text);
        }
    }
}

/// Programs that run a script file named in their arguments (self-protection scan).
const SCRIPT_RUNNERS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "python",
    "python3",
    "perl",
    "ruby",
    "node",
    "pwsh",
    "powershell",
    "cmd",
    "source",
    ".",
];

/// The most bytes of a script file the self-protection scan reads.
const SELF_PROTECTION_FILE_CAP: usize = 1_048_576;

/// The command text in the two spellings a shell can reduce to: quotes and backticks removed with
/// `\` read as a path separator, and with `\` and `^` dropped as escapes (`da\emon.port`).
fn guard_views(text: &str) -> [String; 2] {
    let lower = text.to_ascii_lowercase();
    let stripped: String = lower
        .chars()
        .filter(|c| !matches!(c, '\'' | '"' | '`'))
        .collect();
    let as_path = stripped.replace('\\', "/");
    let as_escape: String = stripped
        .chars()
        .filter(|c| !matches!(c, '\\' | '^'))
        .collect();
    [as_path, as_escape]
}

/// Replace each `{...}` group with `*`, so `daemon.{port,lock}` reads as `daemon.*`.
fn collapse_braces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0usize;
    for c in text.chars() {
        match c {
            '{' => {
                if depth == 0 {
                    out.push('*');
                }
                depth += 1;
            }
            '}' if depth > 0 => depth -= 1,
            _ if depth > 0 => {}
            _ => out.push(c),
        }
    }
    out
}

/// `*`, `?` and `[...]` glob match of `pattern` against `text`.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let mut flat = String::with_capacity(pattern.len());
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '[' {
            let rest: String = chars.clone().collect();
            if let Some(end) = rest.find(']').filter(|end| *end > 0) {
                for _ in 0..=rest[..end].chars().count() {
                    chars.next();
                }
                flat.push('?');
                continue;
            }
        }
        flat.push(c);
    }
    let p: Vec<char> = flat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti, mut mark) = (0usize, 0usize, 0usize);
    let mut star: Option<usize> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// A wildcard word is held to the protected names only when it is specific: a two-character
/// literal start (`da*`) or six literal characters (`?aemon.port`). `*.lock` is not, so
/// `git add *.lock` stays allowed.
fn wildcard_is_specific(pattern: &str) -> bool {
    let is_wild = |c: char| matches!(c, '*' | '?' | '[');
    let prefix = pattern.chars().take_while(|c| !is_wild(*c)).count();
    let literals = pattern.chars().filter(|c| !is_wild(*c)).count();
    prefix >= 2 || literals >= 6
}

fn secret_deny(what: &str) -> String {
    format!(
        "refusing to read or name the {} runtime's own secrets ({what}); \
         daemon self-protection cannot be approved or bypassed",
        host_display_name()
    )
}

/// A reason when `command` names the daemon discovery record or lock, the host's runtime folder,
/// or a registered state path, directly, through quotes or escapes, or through a wildcard.
fn secret_reference_reason(command: &str) -> Option<String> {
    let state = crate::deny_globs::state_dir_name().to_ascii_lowercase();
    let runtime_dir = format!("{state}/runtime");
    let registered: Vec<String> = PROTECTED_STATE_PATHS
        .lock()
        .map(|paths| paths.clone())
        .unwrap_or_default();
    for view in guard_views(command) {
        if view.contains("daemon.port") {
            return Some(secret_deny("daemon.port carries the daemon token"));
        }
        if view.contains("daemon.lock") {
            return Some(secret_deny("daemon.lock records the daemon"));
        }
        if view.contains(&runtime_dir) {
            return Some(secret_deny("the runtime folder holds daemon secrets"));
        }
        if registered.iter().any(|path| view.contains(path.as_str())) {
            return Some(secret_deny("a protected state path"));
        }
        let collapsed = collapse_braces(&view);
        for word in collapsed.split(|c: char| {
            c.is_whitespace() || matches!(c, ';' | '|' | '&' | '(' | ')' | '<' | '>' | '=')
        }) {
            if !word.contains(['*', '?', '[']) || !wildcard_is_specific(word) {
                continue;
            }
            let segments: Vec<&str> = word.split('/').collect();
            let Some(last) = segments.last().copied() else {
                continue;
            };
            if wildcard_match(last, "daemon.port") || wildcard_match(last, "daemon.lock") {
                return Some(secret_deny("a wildcard names the daemon record"));
            }
            if segments.len() >= 2
                && wildcard_match(last, "runtime")
                && wildcard_match(segments[segments.len() - 2], &state)
            {
                return Some(secret_deny("a wildcard names the runtime folder"));
            }
        }
    }
    None
}

/// A reason when `command` holds a kill-class word together with the protected binary name or the
/// owner's pid anywhere in its text, not only in command position: `NAME=myapp; pkill $NAME`,
/// `pkill my""app`, `echo 'kill 4242' > x.sh`. A kill word alone, or a name alone, is allowed.
fn kill_indirection_reason(command: &str, owner: &OwningProcess) -> Option<String> {
    let names = protected_names();
    let daemon = daemon_lock_owner();
    for view in guard_views(command) {
        let words: Vec<&str> = view
            .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
            .filter(|word| !word.is_empty())
            .collect();
        let stem = |word: &str| word.strip_suffix(".exe").unwrap_or(word).to_string();
        let kill_present = words
            .iter()
            .any(|word| KILL_COMMANDS.contains(&stem(word).as_str()));
        if !kill_present {
            continue;
        }
        let names_daemon = words.iter().any(|word| names.contains(&stem(word)));
        let pid_named = words.iter().any(|word| {
            word.parse::<u32>()
                .is_ok_and(|n| n == owner.pid || daemon.is_some_and(|d| d.pid == n))
        });
        if names_daemon || pid_named || words.contains(&"ppid") {
            return Some(deny("a kill-class command and the daemon appear together"));
        }
    }
    None
}

/// The daemon self-protection verdict for one shell command line: `None` while the protection is
/// off, otherwise a reason when the command reads the daemon's secrets or, through indirection,
/// stops the daemon. Direct kill and lifecycle commands stay with [`owning_process_kill_reason`].
pub fn daemon_self_protection_reason(command: &str, owner: &OwningProcess) -> Option<String> {
    if !daemon_self_protection() {
        return None;
    }
    secret_reference_reason(command).or_else(|| kill_indirection_reason(command, owner))
}

/// [`daemon_self_protection_reason`] for the file a launch is about to run: when `program` is a
/// script runner, or itself a script, its text (up to 1 MiB, text only) gets the same check plus
/// [`owning_process_kill_reason`], so a script written by an earlier call is judged when it runs.
/// No check is possible for a file that does not exist yet; an unreadable file returns `None`.
pub fn daemon_self_protection_exec_reason(
    program: &str,
    args: &[String],
    cwd: &std::path::Path,
    owner: &OwningProcess,
) -> Option<String> {
    use std::io::Read;

    if !daemon_self_protection() {
        return None;
    }
    let name = normalize_command(program);
    let candidate: String = if SCRIPT_RUNNERS.contains(&name.as_str()) {
        args.iter().find(|a| !a.starts_with('-'))?.clone()
    } else {
        program.to_string()
    };
    // An absolute candidate replaces `cwd` in `join`.
    let path = cwd.join(&candidate);
    let file = std::fs::File::open(&path).ok()?;
    let mut bytes = Vec::new();
    file.take(SELF_PROTECTION_FILE_CAP as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let head = &bytes[..bytes.len().min(4096)];
    if head.contains(&0) {
        return None;
    }
    if bytes.len() > SELF_PROTECTION_FILE_CAP {
        return Some(secret_deny("script too large to inspect"));
    }
    let text = String::from_utf8_lossy(&bytes);
    secret_reference_reason(&text)
        .or_else(|| kill_indirection_reason(&text, owner))
        .or_else(|| owning_process_kill_reason(&text, owner))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: OwningProcess = OwningProcess {
        pid: 4242,
        pgid: Some(4200),
    };
    const WIN_OWNER: OwningProcess = OwningProcess {
        pid: 4242,
        pgid: None,
    };

    fn denied(command: &str) -> bool {
        owning_process_kill_reason(command, &OWNER).is_some()
    }

    #[test]
    fn denies_unix_kills_of_daemon_pid_group_and_name() {
        for command in [
            "kill 4242",
            "kill -9 4242",
            "kill -KILL 4242",
            "kill -s TERM 4242",
            "kill -9 1 4242",
            "kill -- -4200",
            "kill -TERM -4200",
            "kill -9 -4242",
            "kill 4200",
            "sudo kill -9 4242",
            "echo go; kill 4242",
            "true && kill 4242",
            "bash -c 'kill -9 4242'",
            "sh -c \"cd /tmp && kill 4242\"",
            "timeout 5 kill 4242",
            "kill -9 -1",
            "kill -- -1",
            "kill -s KILL -1",
            "kill 0",
            "kill -9 $PPID",
            "kill -9 ${PPID}",
            "pkill agenthost",
            "pkill -9 -f agenthost",
            "pkill -f /usr/local/bin/agenthost",
            "killall agenthost",
            "killall -9 agenthostd",
            "killall5 -9",
            "kill $(pgrep agenthost)",
            "kill `pidof agenthost`",
            "pgrep agenthost | xargs kill",
            "pgrep -f agenthost | xargs -r kill -9",
            "ps aux | grep agenthost | awk '{print $2}' | xargs kill",
        ] {
            assert!(denied(command), "expected deny: {command}");
        }
    }

    #[test]
    fn denies_windows_kills_of_daemon() {
        for command in [
            "taskkill /PID 4242",
            "taskkill /F /PID 4242 /T",
            "taskkill /pid 4242",
            "taskkill /IM agenthost.exe /F",
            "taskkill /F /IM \"agenthost.exe\"",
            "Stop-Process -Id 4242",
            "Stop-Process -Id:4242 -Force",
            "Stop-Process -Id 1,4242",
            "Stop-Process -Name agenthost",
            "Stop-Process -Name 'agenthost*' -Force",
            "Get-Process agenthost | Stop-Process -Force",
            "Get-Process -Id 4242 | Stop-Process",
            "kill 4242",
            "powershell -NoProfile -Command \"Stop-Process -Id 4242\"",
            "cmd /c taskkill /PID 4242",
            "wmic process where \"name='agenthost.exe'\" call terminate",
            "pskill agenthost",
        ] {
            assert!(
                owning_process_kill_reason(command, &WIN_OWNER).is_some(),
                "expected deny: {command}"
            );
        }
    }

    #[test]
    fn leaves_other_process_kills_to_normal_approval() {
        for command in [
            "kill 1234",
            "kill -9 1234",
            "kill -1 1234",
            "kill -HUP 5555",
            "kill -l",
            "pkill node",
            "pkill -f /d/work/agenthost/target/debug/test-server",
            "killall python3",
            "taskkill /PID 1234 /F",
            "taskkill /IM notepad.exe",
            "Stop-Process -Name notepad",
            "Stop-Process -Id 1234",
            "Get-Process node | Stop-Process",
            "pgrep node | xargs kill",
            "grep -r kill agenthost",
            "echo 4242",
            "ls agenthost",
            "cargo build -p agenthost-policy",
            "cat agenthost.pid",
            "ps aux | grep agenthost",
        ] {
            assert!(!denied(command), "expected no deny: {command}");
        }
    }

    #[test]
    fn denies_agenthost_lifecycle_commands_and_service_managers() {
        for command in [
            "agenthost stop",
            "agenthost.exe stop",
            "agenthost serve",
            "agenthost restart",
            "agenthost service stop",
            "agenthost service uninstall",
            "./agenthost stop",
            "sudo agenthost restart",
            "x && agenthost stop",
            "x && taskkill /F /IM agenthost.exe",
            "echo hi; pkill -f agenthost",
            "systemctl stop agenthost",
            "systemctl --user restart agenthost.service",
            "sudo systemctl kill agenthost",
            "launchctl bootout gui/501/com.agenthost.daemon",
            "launchctl unload ~/Library/LaunchAgents/com.agenthost.daemon.plist",
            "sc stop agenthost",
            "sc.exe delete AgentHost",
            "net stop agenthost",
            "Stop-Service agenthost",
            "Restart-Service -Name agenthost",
            "powershell -Command \"Stop-Service agenthost\"",
        ] {
            assert!(
                owning_process_kill_reason(command, &OWNER).is_some(),
                "expected deny: {command}"
            );
        }
    }

    #[test]
    fn leaves_benign_agenthost_and_service_commands_alone() {
        for command in [
            "agenthost --version",
            "agenthost status",
            "agenthost service status",
            "agenthost run \"fix the bug\"",
            "systemctl status agenthost",
            "systemctl restart nginx",
            "sc query agenthost",
            "net stop spooler",
            "Get-Service agenthost",
            "Stop-Service spooler",
            "launchctl list",
            "kill 1234",
            "taskkill /PID 1234 /F",
        ] {
            assert!(
                owning_process_kill_reason(command, &OWNER).is_none(),
                "expected no deny: {command}"
            );
        }
    }

    #[test]
    fn daemon_pid_from_lock_file_is_protected() {
        let dir = std::env::temp_dir().join(format!("owner-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let lock = dir.join("daemon.lock");
        std::fs::write(&lock, "987654").unwrap();
        register_daemon_lock_path(lock);
        assert!(owning_process_kill_reason("kill -9 987654", &OWNER).is_some());
        assert!(owning_process_kill_reason("taskkill /F /PID 987654", &OWNER).is_some());
        assert!(owning_process_kill_reason("kill -9 987655", &OWNER).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn current_process_identity_comes_from_the_os() {
        let me = OwningProcess::current();
        assert_eq!(me.pid, std::process::id());
        #[cfg(unix)]
        assert!(me.pgid.is_some());
        #[cfg(not(unix))]
        assert!(me.pgid.is_none());
        let cmd = format!("kill -9 {}", me.pid);
        assert!(owning_process_kill_reason(&cmd, &me).is_some());
    }
}
