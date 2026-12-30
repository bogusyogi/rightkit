//! Push a Chat message into a Codex thread on this computer, as far as the
//! bundled Codex CLI allows. Three routes, chosen by what the host app's Codex hook last showed
//! for the thread (`codex_hook::hook_activity`) and by the thread's rollout file:
//! * Hook route, when the chat is busy: the hook ran for it within six hours, and either its
//!   rollout says a turn is running or its last hook run was less than ten minutes ago and
//!   was not the end of a run. The text is left in the host app's per-thread inbox and the hook
//!   hands it to the chat after its next tool call, prompt or run end. No command-line
//!   length limit applies. A message the hook claimed within ~3 s is `delivered`; otherwise
//!   `queued`. `codex queue` is not also called. A chat its owner stopped, or one that has
//!   not run a tool for ten minutes, gets the same inbox and a `held` receipt: it reads the
//!   message with its owner's next prompt or tool call.
//! * Wake route, when the chat is idle (its last Stop hook run ended the run, or its rollout
//!   shows the last turn finished): `codex exec resume --skip-git-repo-check <thread> -` is
//!   started detached with the message on stdin, so the idle chat starts a turn on it. The
//!   setting `codexWakeIdle` (default on, the owner 2026-10-22: "Wake by default") allows it, and only a chat positively idle whose
//!   owner is positively absent is woken: a Codex app that may hold the chat (owner unknown, or a
//!   window holds it) never gets a second, headless writer, the message goes to the hook inbox or
//!   `codex queue` instead (Astra F4); a chat its owner stopped is never woken;
//!   one wake per thread runs at a time. The receipt is `delivered` once the turn is seen
//!   starting. See `wake_idle`.
//! * Queue route: `codex queue`, described next. It takes the hook-less threads (the hook
//!   never ran for the thread, or not within six hours, or the inbox can't be written) and,
//!   by default, an idle chat that is not woken: wake off, no usable Codex, or the wake hit
//!   the writer-lock Conflict (the Codex app has the thread loaded). Codex's queue watcher
//!   starts the row once the thread is loaded and idle (about every 10 s), or when the thread
//!   is next opened or resumed. The receipt is `queued`; the row is not also put in the hook
//!   inbox, and a stopped chat is never queued.
//!
//! `codex queue --thread <id> --message <text>` ("Queue a message for an
//! existing session", in the Codex CLI bundled with the ChatGPT app) delivers
//! into a thread the Codex desktop app owns; the thread processes it and can
//! reply. It runs with a 5 s limit and no terminal or console window; stdout and
//! stderr are drained concurrently into 256 KiB buffers. Exit 0 with stdout
//! `"Queued message <id> for thread <id>."` is a `queued` receipt carrying that
//! message id (the thread may not have consumed it yet); exit 0 without that
//! line, or a timeout, is `unknown`; a nonzero exit is `refused` with Codex's
//! stderr. A Codex without `queue` (probed once per binary path and mtime with
//! `queue --help`, see `codex_capability`) or without a CLI is `unsupported`.
//!
//! When a queued message is read (proven against Codex 0.161.0 with a throwaway
//! thread, see docs/chat.md): Codex keeps queued messages as rows of `queued_items` in
//! `queue_1.sqlite`; whichever app-server has the thread loaded sends the next one when a
//! turn finishes normally, or when a thread whose last turn finished is loaded. A turn the
//! user stopped (`turn_aborted` in the rollout) leaves the queue untouched, however many
//! messages are waiting, until the next turn finishes normally. So after queuing, the
//! thread's last lifecycle event (`task_started`, `task_complete`, `turn_aborted`, read
//! from the tail of its rollout file) is checked: a stopped thread gives a `held` receipt
//! saying it will not read the message until its owner continues it (the caller also keeps
//! the message in the chat inbox); a running thread is `queued`; otherwise the message's
//! queue row is watched for a second, and a row that vanished is `delivered`. A row still
//! there on an idle thread is `queued` (Codex starts it when the chat is idle and loaded, or
//! next opened), as is one whose rollout could not be read ("could not tell whether the chat
//! is running"). No
//! supported way to start a turn inside the desktop app's own app-server was found (it is a
//! stdio child with no control socket); the wake route starts the turn with `codex exec
//! resume` instead.
//! `codex queue` takes the text only as `--message <TEXT>` (no stdin form), so a message
//! longer than the command line allows (8000 bytes on Windows, 100 000 elsewhere) goes by the
//! wake route instead (message on stdin, no length limit; an idle chat is woken when
//! `codexWakeIdle` allows it, otherwise the message waits in the hook inbox as `held`), and is
//! `unsupported` ("message too long for Codex's command line") only when that cannot take it.
//!
//! Where the CLI is looked for (`codex_candidates`); the first candidate whose
//! `queue --help` mentions threads is used, at most six are probed, and when none
//! supports it the newest candidate's version is named in the `unsupported` receipt:
//! * macOS: `/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex`, then
//!   `/opt/homebrew/bin/codex`, `/usr/local/bin/codex`.
//! * Windows: `%LOCALAPPDATA%\Programs\ChatGPT\resources\codex-cli\bin\codex.exe`,
//!   `%LOCALAPPDATA%\Programs\Codex\resources\codex-cli\bin\codex.exe`, the desktop app's
//!   `%LOCALAPPDATA%\OpenAI\Codex\bin\<hash>\codex.exe` folders newest-modified first,
//!   `%LOCALAPPDATA%\OpenAI\Codex\bin\codex.exe` (can be a stale version). A packaged (WindowsApps) install is not
//!   readable and is not searched.
//!
//! Thread discovery: the highest `~/.codex/state_<N>.sqlite` (table `threads`,
//! opened read-only; the Codex app holds it open in WAL mode), not archived,
//! newest first: app chats (`source = 'vscode'` with originator `Codex Desktop`, or none on
//! older threads) and interactive terminal threads (`source = 'cli'` with originator
//! `codex-tui`, or none) that were written within `roster::TERMINAL_CHAT_WINDOW` (6 hours);
//! the roster drops the terminal ones when the setting `terminalChats` is off. `exec` runs,
//! the Chrome side panel, sub-agents and reviews (their `source` is `exec` or a sub-agent
//! object) are left out. Only when no state database exists does it fall back to
//! `~/.codex/session_index.jsonl` (one `{id, thread_name, updated_at}` per
//! line), which lags and has no archived flag. Failures are explicit
//! (`DiscoveryError`, `codex_discovery_status`); the last good list is kept with its
//! age. `find_thread_by_id` resolves one id exactly, archived included. The roster lists
//! the most recent threads as reachable peers (`roster::local_sessions`).

use super::Envelope;
#[cfg(unix)]
use super::LocalSession;
use super::Receipt;
use super::codex_hook;
use super::deliver_claude::shim;
#[cfg(unix)]
use super::store::Store;
use rightkit_child_process::OwnedCommand;
use rightkit_child_process::RunOptions;
use rightkit_db::DbError;
use rightkit_db::DbOptions;
use rightkit_db::rusqlite;
use serde::Serialize;
use serde_json::Value;
use std::io::Read;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

pub const QUEUE_TIMEOUT: Duration = Duration::from_secs(5);

pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

pub const INDEX_TAIL_BYTES: u64 = 512 * 1024;

/// Most bytes read from the end of a thread's rollout file to find its last lifecycle event.
pub const ROLLOUT_TAIL_BYTES: u64 = 512 * 1024;

/// How often, and how many times, the queue row of a just-queued message is checked.
pub const CONSUME_POLLS: u32 = 4;

pub const CONSUME_POLL_GAP: Duration = Duration::from_millis(250);

/// How long a hook-route message is watched for its claim (12 polls of 250 ms), how recent a
/// hook run must be for the hook route to apply, and how recent a run that did not end must
/// be for the chat to count as busy.
pub const HOOK_POLLS: u32 = 12;

pub const HOOK_SEEN_WITHIN: Duration = Duration::from_secs(6 * 3600);

pub const HOOK_ACTIVE_WITHIN: Duration = Duration::from_secs(10 * 60);

/// A second wake of the same thread is not started within this long of the first.
pub const WAKE_ONE_AT_A_TIME: Duration = Duration::from_secs(45);

/// How long a started turn is watched for evidence that it began, and how long a child that
/// is still running with no error in its log counts as evidence when no hook ever ran.
pub const WAKE_CONFIRM_WITHIN: Duration = Duration::from_secs(10);

pub const WAKE_QUIET_AFTER: Duration = Duration::from_secs(3);

/// Wake files (message, log, marker) are removed after this long; at most this many entries
/// of the folder are examined per send.
pub const WAKE_PRUNE_AFTER: Duration = Duration::from_secs(7 * 24 * 3600);

pub const WAKE_PRUNE_EXAMINE: usize = 200;

/// Most bytes of a wake log read back.
pub const WAKE_LOG_READ: u64 = 64 * 1024;

/// Most bytes kept from each of Codex's stdout and stderr; the rest is drained and dropped.
pub const CAPTURE_CAP: usize = 256 * 1024;

/// The longest message `codex queue --message` is given: Windows command lines are
/// short, other systems allow far more.
#[cfg(windows)]
pub const ARGV_LIMIT: usize = 8_000;

#[cfg(not(windows))]
pub const ARGV_LIMIT: usize = 100_000;

/// Most Codex binaries probed when looking for one that can queue.
pub const MAX_PROBED: usize = 6;

/// Every Codex CLI this computer has, best guess first. In a build with `test-overrides`,
/// `$RIGHTKIT_CODEX_BIN`, when it names a file, is the only entry and the search path is read
/// too; a release build reads neither.
pub fn codex_candidates() -> Vec<PathBuf> {
    #[cfg(feature = "test-overrides")]
    if let Some(chosen) = std::env::var_os("RIGHTKIT_CODEX_BIN").filter(|v| !v.is_empty()) {
        let chosen = PathBuf::from(chosen);
        if chosen.is_file() {
            return vec![chosen];
        }
    }
    let candidates: Vec<PathBuf> = Vec::new();
    #[cfg(any(target_os = "macos", windows, feature = "test-overrides"))]
    let mut candidates = candidates;
    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from(
            "/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex",
        ));
        candidates.push(PathBuf::from("/opt/homebrew/bin/codex"));
        candidates.push(PathBuf::from("/usr/local/bin/codex"));
    }
    #[cfg(windows)]
    {
        if let Some(local) = rightkit_app_host::env_var("LOCALAPPDATA").map(PathBuf::from) {
            candidates.push(local.join(r"Programs\ChatGPT\resources\codex-cli\bin\codex.exe"));
            candidates.push(local.join(r"Programs\Codex\resources\codex-cli\bin\codex.exe"));
            // The desktop app keeps each version in a hash-named folder; the newest is current.
            let bin = local.join(r"OpenAI\Codex\bin");
            let mut versions: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(&bin)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| {
                    let exe = e.path().join("codex.exe");
                    let modified = e.metadata().ok()?.modified().ok()?;
                    exe.is_file().then_some((modified, exe))
                })
                .collect();
            versions.sort_by_key(|a| std::cmp::Reverse(a.0));
            candidates.extend(versions.into_iter().map(|(_, exe)| exe));
            candidates.push(bin.join("codex.exe"));
        }
    }
    #[cfg(feature = "test-overrides")]
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let names: &[&str] = if cfg!(windows) {
                &["codex.exe", "codex.cmd"]
            } else {
                &["codex"]
            };
            for name in names {
                candidates.push(dir.join(name));
            }
        }
    }
    let mut found: Vec<PathBuf> = Vec::new();
    for candidate in candidates {
        if candidate.is_file() && !found.contains(&candidate) {
            found.push(candidate);
        }
    }
    found
}

// ---- running Codex ---------------------------------------------------------------

/// What a finished Codex process left.
pub struct Captured {
    pub success: bool,
    pub status: String,
    pub stdout: String,
    pub stderr: String,
}

pub enum RunFailure {
    /// Codex never ran.
    NotStarted(String),
    /// Codex ran but its outcome is not known (timeout, lost watch).
    Ambiguous(String),
}

// ---- capability -------------------------------------------------------------------

/// What the chosen Codex binary can do, probed once per path and mtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CodexCapability {
    /// The binary chosen, when there is one.
    pub path: Option<String>,
    /// The first line of `codex --version`, when it answered.
    pub version: Option<String>,
    /// `codex queue --help` succeeded and mentions threads.
    pub queue_supported: bool,
    /// `codex exec resume --help` succeeded, so an idle thread can be started with it.
    pub exec_resume_supported: bool,
    /// Why probing failed, when it did.
    pub error: Option<String>,
}

pub type ProbeCache = Mutex<Vec<(PathBuf, Option<SystemTime>, CodexCapability)>>;

pub static CAPABILITY: ProbeCache = Mutex::new(Vec::new());

// ---- thread discovery ------------------------------------------------------------

/// A Codex thread listed in the session index.
#[derive(Clone, Debug)]
pub struct CodexThread {
    pub id: String,
    pub name: String,
    pub updated_at: String,
    pub cwd: String,
    /// Milliseconds since the epoch of the last write (0 when unknown).
    pub updated_ms: u64,
    /// The thread is archived (only the state database knows).
    pub archived: bool,
    /// An interactive terminal thread (`source` `cli`, originator `codex-tui` or none); only
    /// the state database knows. The roster lists it only while the setting is on and it was
    /// active within `roster::TERMINAL_CHAT_WINDOW`.
    pub terminal: bool,
    /// A Codex app thread (`source` `vscode`, originator `Codex Desktop` or none), the kind the
    /// state database listing (`read_state`) always lists. Exec runs, sub-agents, reviews and
    /// side-panel threads are neither this nor `terminal`, and are never chats. Every thread of
    /// the session index (no state database) counts as one, as its listing lists them all.
    pub app: bool,
}

/// Why Codex threads could not be listed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscoveryError {
    /// Neither a state database nor a session index exists.
    #[error("no Codex state database or session index was found")]
    NoSource,
    /// The state database or index could not be read (locked, corrupt, changed schema).
    #[error("couldn't read Codex's threads: {0}")]
    Unreadable(String),
}

pub const THREAD_COLUMNS: &str = "id, name, title, first_user_message, preview, cwd, updated_at_ms, archived, source, originator";

/// SQL for an interactive terminal thread: Codex's `source` is `cli` (exec runs are `exec`,
/// sub-agents are an object), and the originator is `codex-tui` or absent.
pub const TERMINAL_THREAD: &str =
    "source = 'cli' AND (originator IS NULL OR originator = 'codex-tui')";

/// A database `highest_db` found, kept for 30 seconds.
pub struct KnownDb {
    pub home: PathBuf,
    pub prefix: String,
    pub at: Instant,
    pub found: PathBuf,
}

pub static KNOWN_DBS: Mutex<Vec<KnownDb>> = Mutex::new(Vec::new());

/// What the last discovery served and how it went.
pub struct Discovery {
    /// "state_db", "index" or "cache".
    pub source: &'static str,
    /// The state database the cached list came from.
    pub db: Option<PathBuf>,
    pub good: Vec<CodexThread>,
    pub good_at: Option<Instant>,
    pub error: Option<String>,
    /// `(mtime, len)` of the database and its WAL, and the limit, of the last good read.
    pub stamp: Option<(DbStamp, usize)>,
}

pub type DbStamp = [Option<(u64, Option<SystemTime>)>; 2];

pub static DISCOVERY: Mutex<Discovery> = Mutex::new(Discovery {
    source: "none",
    db: None,
    good: Vec::new(),
    good_at: None,
    error: None,
    stamp: None,
});

/// How recently any Codex chat on this computer must have run the host app's hook for messages to go
/// hidden: the hooks are installed and the running Codex loaded them.
pub const HOOKS_RUNNING_WITHIN: Duration = Duration::from_secs(7 * 24 * 3600);

/// Where a thread's last turn stands, from its rollout file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    /// The last lifecycle event is a turn starting.
    Running,
    /// The last turn finished normally.
    Finished,
    /// The user stopped the last turn.
    Stopped,
    /// The rollout was read to its start and has no lifecycle event: nothing is running.
    Idle,
    /// No rollout, or it could not be read, or its tail has no lifecycle event but is cut.
    Unknown,
}

pub type RolloutStamp = (u64, Option<SystemTime>);

pub struct RolloutEntry {
    pub path: PathBuf,
    pub stamp: RolloutStamp,
    pub state: RunState,
    /// When the rollout recorded that state (unix seconds), when it said.
    pub at: Option<u64>,
    /// Where the last read stopped: just after the last complete line it saw.
    pub resume: u64,
}

/// At most this many rollouts are remembered (oldest asked first out).
pub const ROLLOUT_CACHE_MAX: usize = 64;

pub static ROLLOUT_STATES: Mutex<Vec<RolloutEntry>> = Mutex::new(Vec::new());

/// What an earlier read of the same rollout found.
#[derive(Clone, Copy)]
pub struct Earlier {
    /// The file's length when it was read.
    pub length: u64,
    pub state: RunState,
    pub at: Option<u64>,
    /// Offset just after the last complete line that read saw.
    pub resume: u64,
}

/// How long a found rollout path is kept.
pub const ROLLOUT_PATH_KEEP: Duration = Duration::from_secs(300);

/// Rollout paths found in the state database, by Codex home and thread id.
pub struct KnownPath {
    pub home: PathBuf,
    pub id: String,
    pub at: Instant,
    pub path: PathBuf,
}

pub static KNOWN_PATHS: Mutex<Vec<KnownPath>> = Mutex::new(Vec::new());

/// What the hook and the rollout file together say a Codex chat is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatState {
    /// A turn is running: the rollout says so, or the hook ran within `HOOK_ACTIVE_WITHIN`,
    /// that run was not the end of a run, and the rollout has not recorded a turn ending since.
    Busy,
    /// The owner stopped the last turn (and nothing above says it is running).
    Stopped,
    /// Between turns: the hook saw a run end, or the last turn finished.
    Idle,
    /// The hook ran, but not within `HOOK_ACTIVE_WITHIN`, did not end a run, and the
    /// rollout does not say whether a turn is running.
    Quiet,
    /// Neither a hook run nor a readable rollout.
    Unknown,
}

/// How long a message waits in the hook inbox before a pass offers it a wake line.
pub const PARKED_FOR: Duration = Duration::from_secs(30);

/// What a pass does with a message the busy route parked (`codex_hook::park`), from the
/// chat's state now and this computer's delivery settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParkedStep {
    /// The chat is busy, quiet or not known to be idle: the hook hands it over; ask again later.
    Wait,
    /// Idle, with hidden delivery on: one wake line through `codex queue`, as `deliver` gives an
    /// idle chat whose message waits in the hook inbox. The hook hands the message over on the
    /// woken turn's prompt.
    Queue,
    /// Stopped by its owner, or hidden delivery off (a wake line is not how this computer
    /// delivers): the message stays for the owner's next prompt or tool call; no line.
    Leave,
}

/// How long a queued wake line is watched for the hook's claim (32 polls of 250 ms = 8 s).
#[cfg(unix)]
pub const QUEUE_TURN_POLLS: u32 = 32;

/// How long the headless wake watches for the hook's claim (40 polls of 250 ms): `codex exec`
/// needs a few seconds to load the thread before its first prompt hook runs.
#[cfg(unix)]
pub const WAKE_CLAIM_POLLS: u32 = 40;

mod discovery;

pub use discovery::*;

mod wake;

pub use wake::*;

#[cfg(test)]
mod lock_tests;

#[cfg(test)]
mod chat_state_tests;
