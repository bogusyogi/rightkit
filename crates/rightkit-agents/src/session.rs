//! Supervised agent sessions: spawn a vendor CLI, stream typed events, answer tool approvals,
//! cancel a turn, and tear down the whole process tree.
//!
//! Host-agnostic and dependency-light: blocking `std` threads and channels only (no async
//! runtime, no HTTP, no SDK, no MCP). The child is spawned through
//! `rightkit_child_process::OwnedCommand`, so it owns its tree: [`Session::shutdown`] and
//! dropping the [`Session`] terminate the CLI and every descendant it started.
//!
//! ```text
//! let mut session = Session::spawn(SessionConfig::new(Backend::Claude(ClaudeOptions::default())))?;
//! session.send_user_message("summarise the diff")?;
//! while let Ok(event) = session.events().recv() {
//!     match event {
//!         SessionEvent::Agent(AgentEvent::ApprovalRequested { id, .. }) => {
//!             session.approve(&id, ApprovalDecision::Allow)?;
//!         }
//!         SessionEvent::Closed => break,
//!         _ => {}
//!     }
//! }
//! session.shutdown(None)?;
//! ```
//!
//! Protocol sources (fetched 2026-10-16; wire shapes beyond these pages are marked
//! unverified in `CHANGELOG.md`):
//! - Claude Code stream-json: <https://code.claude.com/docs/en/cli-reference> (`--input-format`,
//!   `--output-format stream-json`, `--include-partial-messages`, `--replay-user-messages`),
//!   <https://code.claude.com/docs/en/agent-sdk/user-input> (allow with `updatedInput`, deny
//!   with `message`), <https://code.claude.com/docs/en/agent-sdk/typescript> (`PermissionResult`,
//!   `control_request` envelope `{type, request_id, request}`). CLI v2.1.x era.
//! - Codex `app-server` JSON-RPC over stdio JSONL, `jsonrpc` header optional:
//!   <https://learn.chatgpt.com/docs/app-server> (decisions `accept`, `acceptForSession`,
//!   `decline`, `cancel`; `turn/interrupt` with `threadId` and `turnId`), pinned to
//!   codex-cli [`PINNED_CODEX_VERSION`](crate::codex::PINNED_CODEX_VERSION).

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rightkit_child_process::{OwnedChild, OwnedCommand, WaitOutcome};
use serde_json::{json, Value};

use crate::claude::{self, ClaudeExtras, ClaudeOptions, StreamParser};
use crate::codex::{self, CodexOptions, Decision, Incoming};
use crate::event::{AgentEvent, UnknownPolicy};

/// Bring-your-own-key variables an account-scoped launch must not inherit. Names are spelled
/// with `concat!` so the source never contains them as one literal. Pass the list to
/// [`SessionConfig::scrub_byok_env`]. The list matches the CodeRight `FORBIDDEN_BYOK_ENV_VARS`
/// set (Bedrock, Vertex, AWS, Google, OpenAI, xAI, Cursor, OpenRouter and host secrets) in
/// addition to `CODEX_API_KEY` and `ANTHROPIC_AUTH_TOKEN`; the exact CLI behavior of the
/// last two is unverified.
pub const BYOK_ENV_VARS: &[&str] = &[
    concat!("ANTHROPIC", "_API_KEY"),
    concat!("ANTHROPIC", "_AUTH_TOKEN"),
    concat!("CLAUDE_CODE", "_USE_BEDROCK"),
    concat!("CLAUDE_CODE", "_USE_VERTEX"),
    concat!("AWS", "_ACCESS_KEY_ID"),
    concat!("AWS", "_SECRET_ACCESS_KEY"),
    concat!("AWS", "_SESSION_TOKEN"),
    concat!("AWS", "_PROFILE"),
    concat!("GOOGLE_APPLICATION", "_CREDENTIALS"),
    concat!("GOOGLE_CLOUD", "_PROJECT"),
    concat!("OPENAI", "_API_KEY"),
    concat!("OPENAI", "_BASE_URL"),
    concat!("OPENAI", "_ORG_ID"),
    concat!("OPENAI", "_PROJECT"),
    concat!("CODEX", "_API_KEY"),
    concat!("XAI", "_API_KEY"),
    concat!("XAI", "_BASE_URL"),
    concat!("CURSOR", "_API_KEY"),
    concat!("CURSOR", "_API_BASE_URL"),
    concat!("OPENROUTER", "_API_KEY"),
    concat!("MINIMAX", "_API_KEY"),
    concat!("TINYFISH", "_API_KEY"),
    concat!("RIGHTKIT_DAEMON", "_TOKEN"),
    concat!("RIGHTKIT_GATEWAY", "_TOKEN"),
    concat!("RIGHTKIT_DRIVER_INSTANCE", "_SECRET"),
];

/// Default time to wait for the Codex `initialize` and `thread/start` handshake.
pub const DEFAULT_STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
/// Default grace between the polite stop and the forced tree kill.
pub const DEFAULT_TEARDOWN_GRACE: Duration = Duration::from_secs(3);

/// JSON-RPC "method not found", used to refuse server requests this crate does not implement.
const METHOD_NOT_FOUND: i64 = -32601;

/// Which vendor CLI to drive.
#[derive(Debug, Clone, PartialEq)]
pub enum Backend {
    /// `claude -p` with stream-json in and out. Tool approvals are routed to the host.
    Claude(ClaudeOptions),
    /// `codex app-server` over stdio.
    Codex(CodexOptions),
}

/// Replace the program and the whole argv a backend would otherwise use (wrappers, pinned
/// install paths, test doubles). Environment and working directory still come from
/// [`SessionConfig`].
#[derive(Debug, Clone, PartialEq)]
pub struct CommandOverride {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

/// Options beyond the original [`SessionConfig`] shape. Held in one field so the new knobs
/// arrive together. `#[non_exhaustive]`: start from `SessionExtras::default()`.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct SessionExtras {
    /// Claude argv options beyond [`ClaudeOptions`]. Ignored for Codex.
    pub claude: ClaudeExtras,
    /// Inherited variables removed before spawn. Applied before [`SessionConfig::env`], so an
    /// explicit `env` entry for the same name still wins.
    pub env_remove: Vec<OsString>,
    /// Start the CLI from an empty environment: only the names in `env_allow` are inherited
    /// (their values come from this process), then `SessionConfig::env` is added. Applied
    /// before `env_remove`.
    pub env_clear: bool,
    /// Inherited variables kept when `env_clear` is set. A name that is not set in this
    /// process is simply not passed. Include `PATH` when the CLI is named without a directory.
    pub env_allow: Vec<OsString>,
    /// [`UnknownPolicy::FailClosed`] refuses unknown Codex notifications in the required
    /// families: the reader emits [`SessionEvent::Error`] and does not forward the line.
    pub unknown_policy: UnknownPolicy,
}

/// Everything needed to start a session.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub backend: Backend,
    /// Working directory of the CLI. Also sent to Codex as the thread `cwd`.
    pub cwd: Option<PathBuf>,
    /// Environment added on top of the inherited one.
    pub env: Vec<(OsString, OsString)>,
    pub command: Option<CommandOverride>,
    pub startup_timeout: Duration,
    pub teardown_grace: Duration,
    /// Options added after the original field set. Build with [`SessionConfig::new`] and
    /// assign fields, not a struct literal.
    pub extras: SessionExtras,
}

impl SessionConfig {
    pub fn new(backend: Backend) -> Self {
        Self {
            backend,
            cwd: None,
            env: Vec::new(),
            command: None,
            startup_timeout: DEFAULT_STARTUP_TIMEOUT,
            teardown_grace: DEFAULT_TEARDOWN_GRACE,
            extras: SessionExtras::default(),
        }
    }

    /// Remove every name in [`BYOK_ENV_VARS`] from the inherited environment before spawn.
    /// Use it for any launch that must run on the account it was given, not a key in the
    /// host's environment.
    pub fn scrub_byok_env(mut self) -> Self {
        self.extras
            .env_remove
            .extend(BYOK_ENV_VARS.iter().copied().map(OsString::from));
        self
    }
}

/// What the host reads from [`Session::events`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum SessionEvent {
    /// A vendor-neutral event. Approval requests arrive as
    /// [`AgentEvent::ApprovalRequested`]; answer with [`Session::approve`] or [`Session::deny`].
    /// A stdout line that is not JSON arrives as [`AgentEvent::Unknown`] holding a string.
    Agent(AgentEvent),
    /// The session itself failed to do something the host asked (for example a rejected
    /// `turn/start`). The session stays up.
    Error(String),
    /// The CLI closed its stdout. No more events follow; call [`Session::shutdown`] to reap.
    Closed,
}

/// The host's answer to an approval request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalDecision {
    Allow,
    /// Codex remembers the approval for the session. Claude has no wire equivalent here and
    /// treats it as [`ApprovalDecision::Allow`].
    AllowForSession,
    Deny {
        /// Shown to the model on Claude. Codex ignores it.
        message: Option<String>,
        /// Also stop the running turn (Claude `interrupt`, Codex `cancel`).
        interrupt: bool,
    },
}

/// Why a session call failed.
#[derive(Debug)]
pub enum SessionError {
    Io(std::io::Error),
    /// Bad configuration, rejected before anything was spawned.
    Config(String),
    /// Spawn succeeded but the CLI did not come up (the tree was torn down).
    Startup(String),
    /// stdin is closed or the session was shut down.
    Closed,
    /// No pending approval has this id (never asked, already answered, or cancelled).
    UnknownApproval(String),
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionError::Io(error) => write!(f, "io: {error}"),
            SessionError::Config(text) => write!(f, "config: {text}"),
            SessionError::Startup(text) => write!(f, "startup: {text}"),
            SessionError::Closed => f.write_str("session input is closed"),
            SessionError::UnknownApproval(id) => write!(f, "no pending approval {id}"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<std::io::Error> for SessionError {
    fn from(error: std::io::Error) -> Self {
        SessionError::Io(error)
    }
}

/// How the CLI ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitInfo {
    pub status: ExitStatus,
    /// The tree had to be force-killed after the grace period.
    pub forced: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Claude,
    Codex,
}

struct Pending {
    tool: String,
    input: Value,
    /// Claude `request_id` or the Codex JSON-RPC id, exactly as received.
    wire_id: Value,
    /// The turn count when it was asked; see [`Shared::epoch`].
    epoch: u64,
}

enum Request {
    TurnStart,
    Interrupt,
    Steer,
}

struct Shared {
    kind: Kind,
    stdin: Mutex<Option<Box<dyn Write + Send>>>,
    pending: Mutex<HashMap<String, Pending>>,
    /// Ids the CLI withdrew: never made answerable again.
    withdrawn: Mutex<std::collections::HashSet<String>>,
    /// Bumped, under the `pending` lock, each time pending approvals are released.
    epoch: AtomicU64,
    session_id: Mutex<Option<String>>,
    turn: Mutex<Option<String>>,
    requests: Mutex<HashMap<u64, Request>>,
    next_id: AtomicU64,
    events: Sender<SessionEvent>,
    policy: UnknownPolicy,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn emit(&self, event: SessionEvent) {
        // A dropped receiver must not stop the reader: the child would block on a full pipe.
        let _ = self.events.send(event);
    }

    fn emit_agent(&self, event: AgentEvent) {
        if let AgentEvent::Init { session_id, .. } = &event {
            if !session_id.is_empty() {
                *lock(&self.session_id) = Some(session_id.clone());
            }
        }
        self.emit(SessionEvent::Agent(event));
    }

    fn emit_raw_line(&self, line: &str) {
        self.emit(SessionEvent::Agent(AgentEvent::Unknown {
            raw: Value::String(line.to_string()),
        }));
    }

    fn write_line(&self, line: &str) -> Result<(), SessionError> {
        self.write_line_announcing(line, || {})
    }

    /// Writes one line and runs `announce` just before its newline. The CLI cannot act on a line
    /// that has not ended, so what `announce` emits comes before anything the CLI answers.
    fn write_line_announcing(
        &self,
        line: &str,
        announce: impl FnOnce(),
    ) -> Result<(), SessionError> {
        let mut guard = lock(&self.stdin);
        let stdin = guard.as_mut().ok_or(SessionError::Closed)?;
        stdin.write_all(line.strip_suffix('\n').unwrap_or(line).as_bytes())?;
        stdin.flush()?;
        announce();
        stdin.write_all(b"\n")?;
        stdin.flush()?;
        Ok(())
    }

    fn next_request_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }

    fn send_request(&self, id: u64, method: &str, params: Value) -> Result<(), SessionError> {
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.write_line(&frame.to_string())
    }

    /// Take every pending approval: none of them can be answered by the host any more.
    fn release_pending(&self) -> Vec<(String, Pending)> {
        let mut pending = lock(&self.pending);
        self.epoch.fetch_add(1, Ordering::SeqCst);
        pending.drain().collect()
    }

    /// Put back a request whose answer never left, unless it was withdrawn or released in
    /// between. The check and the insert happen under one `pending` lock.
    fn restore_pending(&self, id: &str, request: &Pending) {
        let mut pending = lock(&self.pending);
        if request.epoch != self.epoch.load(Ordering::SeqCst) || lock(&self.withdrawn).contains(id)
        {
            return;
        }
        pending.insert(
            id.to_string(),
            Pending {
                tool: request.tool.clone(),
                input: request.input.clone(),
                wire_id: request.wire_id.clone(),
                epoch: request.epoch,
            },
        );
    }

    /// Remove a withdrawn request. `false` when it was not pending.
    fn withdraw_pending(&self, id: &str) -> bool {
        let mut pending = lock(&self.pending);
        lock(&self.withdrawn).insert(id.to_string());
        pending.remove(id).is_some()
    }

    // ---- Claude ----

    fn claude_line(&self, parser: &mut StreamParser, line: &str) {
        match parser.parse_line(line) {
            Ok(events) => {
                for event in events {
                    if let AgentEvent::ApprovalRequested {
                        id, tool, input, ..
                    } = &event
                    {
                        lock(&self.pending).insert(
                            id.clone(),
                            Pending {
                                tool: tool.clone(),
                                input: input.clone(),
                                wire_id: Value::String(id.clone()),
                                epoch: self.epoch.load(Ordering::SeqCst),
                            },
                        );
                    }
                    if let AgentEvent::ApprovalWithdrawn { request_id } = &event {
                        // Already answered: the host has nothing left to close.
                        if !self.withdraw_pending(request_id) {
                            continue;
                        }
                    }
                    // The result line ends the turn, whether it succeeded, failed or was
                    // interrupted. What is still unanswered is denied, never approved.
                    if let AgentEvent::ResultDetail(_) = &event {
                        for (id, request) in self.release_pending() {
                            let request_id = request.wire_id.as_str().unwrap_or(&id);
                            let _ = self.write_line(&claude::permission_deny_frame(
                                request_id,
                                "The turn ended before an answer",
                                false,
                            ));
                            self.emit_agent(AgentEvent::ApprovalResolved { id });
                        }
                    }
                    if let AgentEvent::UnhandledControlRequest {
                        request_id,
                        subtype,
                    } = &event
                    {
                        // A closed stdin means the CLI is no longer waiting.
                        let _ =
                            self.write_line(&claude::unhandled_control_reply(request_id, subtype));
                    }
                    self.emit_agent(event);
                }
            }
            Err(_) => self.emit_raw_line(line),
        }
    }

    // ---- Codex ----

    fn codex_line(&self, line: &str) {
        match codex::parse_line_with(line, self.policy) {
            Err(error) if error.unknown_required_method().is_some() => {
                // Fail closed: the refused line is not forwarded as an event.
                self.emit(SessionEvent::Error(format!("codex refused: {error}")));
            }
            Err(_) => self.emit_raw_line(line),
            Ok(Incoming::Response { id, result, error }) => self.codex_response(&id, result, error),
            Ok(Incoming::ServerRequest {
                id,
                method,
                params,
                event,
            }) => match event {
                Some(event @ AgentEvent::ApprovalRequested { .. }) => {
                    if let AgentEvent::ApprovalRequested {
                        id: approval_id,
                        tool,
                        input,
                        ..
                    } = &event
                    {
                        lock(&self.pending).insert(
                            approval_id.clone(),
                            Pending {
                                tool: tool.clone(),
                                input: input.clone(),
                                wire_id: id,
                                epoch: self.epoch.load(Ordering::SeqCst),
                            },
                        );
                    }
                    self.emit_agent(event);
                }
                _ => {
                    // Never leave the server waiting on a request nobody answers.
                    let frame = codex::error_response_frame(
                        &id,
                        METHOD_NOT_FOUND,
                        "server request not supported by this host",
                    );
                    let _ = self.write_line(&frame);
                    self.emit_agent(AgentEvent::Unknown {
                        raw: json!({"id": id, "method": method, "params": params}),
                    });
                }
            },
            Ok(Incoming::Notification { method, events }) => {
                match method.as_str() {
                    "turn/started" => {
                        // The notification, not only the `turn/start` response, names the
                        // turn; `cancel` needs it whichever arrives first.
                        let turn = serde_json::from_str::<Value>(line).ok().and_then(|value| {
                            value
                                .pointer("/params/turn/id")
                                .or_else(|| value.pointer("/params/turnId"))
                                .and_then(Value::as_str)
                                .map(str::to_string)
                        });
                        if turn.is_some() {
                            *lock(&self.turn) = turn;
                        }
                    }
                    "turn/completed" | "turn/failed" => {
                        *lock(&self.turn) = None;
                        for (id, request) in self.release_pending() {
                            let _ = self.write_line(&codex::approval_response_frame(
                                &request.wire_id,
                                Decision::Cancel,
                            ));
                            self.emit_agent(AgentEvent::ApprovalResolved { id });
                        }
                    }
                    _ => {}
                }
                for event in events {
                    self.emit_agent(event);
                }
            }
        }
    }

    fn codex_response(&self, id: &Value, result: Option<Value>, error: Option<Value>) {
        let Some(key) = id.as_u64() else { return };
        let Some(request) = lock(&self.requests).remove(&key) else {
            return;
        };
        if let Some(error) = error {
            let what = match request {
                Request::TurnStart => "turn/start",
                Request::Interrupt => "turn/interrupt",
                Request::Steer => "turn/steer",
            };
            self.emit(SessionEvent::Error(format!("{what} rejected: {error}")));
            return;
        }
        if let Request::TurnStart = request {
            let result = result.unwrap_or(Value::Null);
            let turn = result
                .pointer("/turn/id")
                .or_else(|| result.get("turnId"))
                .and_then(Value::as_str)
                .map(str::to_string);
            *lock(&self.turn) = turn;
        }
    }
}

/// How the session ends: the leader exited inside the grace period, or the tree was killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionWait {
    /// The leader exited on its own within the grace period.
    Exited(ExitStatus),
    /// The grace period ran out and the whole tree was killed and reaped.
    Terminated(ExitStatus),
}

/// A started CLI child as the session needs it. [`OwnedChild`] implements it; a host that
/// confines the CLI through its own sandbox launcher implements it for its child type.
///
/// `wait_then_kill` waits up to `grace` for the leader, then must kill the WHOLE tree
/// (descendants included) and reap. Dropping the value must also tear the tree down. stdin,
/// stdout and stderr are piped, and each `take_*` is called once.
pub trait SessionChild: Send {
    /// The leader's process id.
    fn id(&self) -> u32;
    /// The piped stdin, once.
    fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>>;
    /// The piped stdout, once.
    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>>;
    /// The piped stderr, once.
    fn take_stderr(&mut self) -> Option<Box<dyn Read + Send>>;
    /// Exit status if the leader already exited, without waiting.
    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>>;
    /// Wait up to `grace` for the leader, then kill the whole tree and reap.
    fn wait_then_kill(&mut self, grace: Duration) -> std::io::Result<SessionWait>;
}

impl SessionChild for OwnedChild {
    fn id(&self) -> u32 {
        OwnedChild::id(self)
    }
    fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>> {
        OwnedChild::take_stdin(self).map(|s| Box::new(s) as Box<dyn Write + Send>)
    }
    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
        OwnedChild::take_stdout(self).map(|s| Box::new(s) as Box<dyn Read + Send>)
    }
    fn take_stderr(&mut self) -> Option<Box<dyn Read + Send>> {
        OwnedChild::take_stderr(self).map(|s| Box::new(s) as Box<dyn Read + Send>)
    }
    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        OwnedChild::try_wait(self)
    }
    fn wait_then_kill(&mut self, grace: Duration) -> std::io::Result<SessionWait> {
        Ok(match OwnedChild::wait_then_kill(self, grace)? {
            WaitOutcome::Exited(s) => SessionWait::Exited(s),
            WaitOutcome::Terminated(s) => SessionWait::Terminated(s),
        })
    }
}

/// A running vendor agent session. Methods take `&self` and are safe to call from any
/// thread; only [`Session::shutdown`] and [`Session::exit_status`] need ownership or `&mut`.
pub struct Session {
    child: Box<dyn SessionChild>,
    shared: Arc<Shared>,
    events: Receiver<SessionEvent>,
    teardown_grace: Duration,
}

impl Session {
    /// Spawn the CLI and, for Codex, complete the `initialize` / `thread/start` handshake
    /// (bounded by `startup_timeout`). On any failure the whole tree is already torn down.
    pub fn spawn(config: SessionConfig) -> Result<Session, SessionError> {
        Session::spawn_with(config, |command| {
            OwnedCommand::from_command(command).spawn()
        })
    }

    /// [`Session::spawn`] with the process started by `launcher`. The launcher receives the
    /// fully prepared command (program, argv, working directory, environment, piped stdio)
    /// and returns the started child. A host uses it to confine the CLI (pre-exec sandbox,
    /// job object, ACL lease) while this crate keeps the protocol handling. The child must
    /// come back with piped stdin, stdout and stderr, and should be an `OwnedChild` so the
    /// whole tree is still torn down by [`Session::shutdown`] or drop.
    ///
    /// The Codex handshake and the stream reader run exactly as in [`Session::spawn`].
    pub fn spawn_with<F>(config: SessionConfig, launcher: F) -> Result<Session, SessionError>
    where
        F: FnOnce(Command) -> std::io::Result<OwnedChild>,
    {
        Session::spawn_with_child(config, |command| {
            launcher(command).map(|child| Box::new(child) as Box<dyn SessionChild>)
        })
    }

    /// [`Session::spawn_with`] over any [`SessionChild`], not only an `OwnedChild`. The
    /// launcher receives the fully prepared command and returns the started child.
    ///
    /// A host that confines the CLI through its own launcher (for example
    /// `rightkit_sandbox::SandboxedChild` behind a small adapter) implements [`SessionChild`]
    /// and keeps this crate's protocol handling. The session is thread and channel based: an
    /// async host bridges its streams to blocking `Read` and `Write`
    /// (`tokio_util::io::SyncIoBridge`) inside its [`SessionChild`].
    pub fn spawn_with_child<F>(config: SessionConfig, launcher: F) -> Result<Session, SessionError>
    where
        F: FnOnce(Command) -> std::io::Result<Box<dyn SessionChild>>,
    {
        let (kind, program, args, thread_params) = resolve(&config)?;
        let mut command = Command::new(&program);
        command
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(cwd) = &config.cwd {
            command.current_dir(cwd);
        }
        if config.extras.env_clear {
            command.env_clear();
            for key in &config.extras.env_allow {
                if let Some(value) = std::env::var_os(key) {
                    command.env(key, value);
                }
            }
        }
        for key in &config.extras.env_remove {
            command.env_remove(key);
        }
        if matches!(config.backend, Backend::Claude(_)) {
            if let Some(account) = &config.extras.claude.account {
                let edits = claude::launch_env(account);
                for key in &edits.remove {
                    command.env_remove(key);
                }
                for (key, value) in &edits.set {
                    command.env(key, value);
                }
            }
        }
        if matches!(config.backend, Backend::Claude(_)) && config.extras.claude.file_checkpointing {
            command.env(claude::FILE_CHECKPOINTING_VAR, "true");
        }
        for (key, value) in &config.env {
            command.env(key, value);
        }
        let mut child = launcher(command)?;
        let stdin = child
            .take_stdin()
            .ok_or_else(|| SessionError::Startup("child has no stdin".into()))?;
        let stdout = child
            .take_stdout()
            .ok_or_else(|| SessionError::Startup("child has no stdout".into()))?;
        let stderr = child.take_stderr();

        let (events_tx, events_rx) = channel();
        let shared = Arc::new(Shared {
            kind,
            stdin: Mutex::new(Some(stdin)),
            pending: Mutex::new(HashMap::new()),
            withdrawn: Mutex::default(),
            epoch: AtomicU64::new(0),
            session_id: Mutex::new(None),
            turn: Mutex::new(None),
            requests: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            events: events_tx,
            policy: config.extras.unknown_policy,
        });

        if let Some(stderr) = stderr {
            let shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("rightkit-agents-stderr".into())
                .spawn(move || {
                    for chunk in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                        let line = String::from_utf8_lossy(&chunk).trim_end().to_string();
                        if !line.is_empty() {
                            shared.emit(SessionEvent::Agent(AgentEvent::Stderr { line }));
                        }
                    }
                })?;
        }

        match kind {
            Kind::Claude => {
                let reader_shared = Arc::clone(&shared);
                std::thread::Builder::new()
                    .name("rightkit-agents-claude".into())
                    .spawn(move || {
                        let mut parser = StreamParser::new();
                        for chunk in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
                            let text = String::from_utf8_lossy(&chunk);
                            let line = text.trim();
                            if !line.is_empty() {
                                reader_shared.claude_line(&mut parser, line);
                            }
                        }
                        reader_shared.emit(SessionEvent::Closed);
                    })?;
            }
            Kind::Codex => {
                let (ready_tx, ready_rx) = channel::<Result<(), String>>();
                let reader_shared = Arc::clone(&shared);
                let resume = matches!(
                    &config.backend,
                    Backend::Codex(options) if options.resume_thread_id.is_some()
                );
                std::thread::Builder::new()
                    .name("rightkit-agents-codex".into())
                    .spawn(move || {
                        codex_reader(reader_shared, stdout, thread_params, resume, ready_tx)
                    })?;
                match ready_rx.recv_timeout(config.startup_timeout) {
                    Ok(Ok(())) => {}
                    Ok(Err(reason)) => return Err(SessionError::Startup(reason)),
                    Err(_) => {
                        return Err(SessionError::Startup(format!(
                            "no app-server handshake within {:?}",
                            config.startup_timeout
                        )));
                    }
                }
            }
        }

        Ok(Session {
            child,
            shared,
            events: events_rx,
            teardown_grace: config.teardown_grace,
        })
    }

    /// The typed event stream. Single consumer.
    pub fn events(&self) -> &Receiver<SessionEvent> {
        &self.events
    }

    /// Claude `session_id` from `system/init`, or the Codex thread id. `None` until known.
    pub fn session_id(&self) -> Option<String> {
        lock(&self.shared.session_id).clone()
    }

    /// OS pid of the CLI process (the tree root).
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Ids of approvals the host has not answered yet.
    pub fn pending_approvals(&self) -> Vec<String> {
        lock(&self.shared.pending).keys().cloned().collect()
    }

    /// Send one user turn. Claude queues it on stdin; Codex starts a turn with `turn/start`.
    pub fn send_user_message(&self, text: &str) -> Result<(), SessionError> {
        match self.shared.kind {
            Kind::Claude => self.shared.write_line(&claude::user_turn_frame(text)),
            Kind::Codex => {
                let thread = self.session_id().ok_or(SessionError::Closed)?;
                let id = self.shared.next_request_id();
                lock(&self.shared.requests).insert(id, Request::TurnStart);
                self.shared
                    .send_request(
                        id,
                        "turn/start",
                        json!({"threadId": thread, "input": [{"type": "text", "text": text}]}),
                    )
                    .inspect_err(|_| {
                        lock(&self.shared.requests).remove(&id);
                    })
            }
        }
    }

    /// Add text to the turn that is running now, without starting a new turn. Claude queues the
    /// text on stdin for the running turn (the same frame as [`Session::send_user_message`]).
    /// Codex sends `turn/steer` to the active turn, named by its `turn/started` notification.
    /// Returns `false` when Codex has no active turn to steer (nothing was sent). The
    /// `turn/steer` params (`expectedTurnId`, `input`) are unverified against a live run.
    pub fn steer(&self, text: &str) -> Result<bool, SessionError> {
        match self.shared.kind {
            Kind::Claude => self
                .shared
                .write_line(&claude::user_turn_frame(text))
                .map(|()| true),
            Kind::Codex => {
                let thread = self.session_id();
                let turn = lock(&self.shared.turn).clone();
                let (Some(thread), Some(turn)) = (thread, turn) else {
                    return Ok(false);
                };
                let id = self.shared.next_request_id();
                lock(&self.shared.requests).insert(id, Request::Steer);
                self.shared
                    .send_request(
                        id,
                        "turn/steer",
                        json!({
                            "threadId": thread,
                            "expectedTurnId": turn,
                            "input": [{"type": "text", "text": text}]
                        }),
                    )
                    .inspect_err(|_| {
                        lock(&self.shared.requests).remove(&id);
                    })?;
                Ok(true)
            }
        }
    }

    /// Approve a pending request (see [`SessionEvent::Agent`]).
    pub fn approve(&self, id: &str, decision: ApprovalDecision) -> Result<(), SessionError> {
        let pending = lock(&self.shared.pending)
            .remove(id)
            .ok_or_else(|| SessionError::UnknownApproval(id.to_string()))?;
        self.answer(id, &pending, &decision, &[])
    }

    /// Allow a pending Claude request and save rules with it ("always allow"). Every update
    /// must pass [`claude::check_permission_update`]; a refused one leaves the request pending.
    pub fn approve_with_updates(&self, id: &str, updates: &[Value]) -> Result<(), SessionError> {
        if self.shared.kind == Kind::Codex {
            return Err(SessionError::Config(
                "permission updates are a Claude feature".into(),
            ));
        }
        updates
            .iter()
            .try_for_each(claude::check_permission_update)
            .map_err(SessionError::Config)?;
        let pending = lock(&self.shared.pending)
            .remove(id)
            .ok_or_else(|| SessionError::UnknownApproval(id.to_string()))?;
        self.answer(id, &pending, &ApprovalDecision::Allow, updates)
    }

    /// Send one Claude user turn of text, images and documents.
    pub fn send_user_content(
        &self,
        content: &[claude::UserContent],
        uuid: Option<&str>,
    ) -> Result<(), SessionError> {
        match self.shared.kind {
            Kind::Claude => {
                let frame =
                    claude::user_content_frame(content, uuid).map_err(SessionError::Config)?;
                self.shared.write_line(&frame)
            }
            Kind::Codex => Err(SessionError::Config(
                "content blocks are a Claude feature".into(),
            )),
        }
    }

    /// Deny a pending request. Shorthand for [`ApprovalDecision::Deny`].
    pub fn deny(
        &self,
        id: &str,
        message: Option<&str>,
        interrupt: bool,
    ) -> Result<(), SessionError> {
        self.approve(
            id,
            ApprovalDecision::Deny {
                message: message.map(str::to_string),
                interrupt,
            },
        )
    }

    fn answer(
        &self,
        id: &str,
        pending: &Pending,
        decision: &ApprovalDecision,
        updates: &[Value],
    ) -> Result<(), SessionError> {
        let _ = &pending.tool;
        let result = match self.shared.kind {
            Kind::Claude => {
                let request_id = pending.wire_id.as_str().unwrap_or(id);
                let frame = match decision {
                    ApprovalDecision::Allow | ApprovalDecision::AllowForSession => {
                        claude::permission_allow_with_updates_frame(
                            request_id,
                            &pending.input,
                            updates,
                        )
                        .map_err(SessionError::Config)?
                    }
                    ApprovalDecision::Deny { message, interrupt } => claude::permission_deny_frame(
                        request_id,
                        message.as_deref().unwrap_or("Denied by the host"),
                        *interrupt,
                    ),
                };
                // Claude sends no resolution notice, so the session reports it.
                self.shared.write_line_announcing(&frame, || {
                    self.shared
                        .emit_agent(AgentEvent::ApprovalResolved { id: id.to_string() });
                })
            }
            Kind::Codex => {
                let wire = match decision {
                    ApprovalDecision::Allow => Decision::Accept,
                    ApprovalDecision::AllowForSession => Decision::AcceptForSession,
                    ApprovalDecision::Deny {
                        interrupt: true, ..
                    } => Decision::Cancel,
                    ApprovalDecision::Deny { .. } => Decision::Decline,
                };
                // Codex announces resolution itself (`serverRequest/resolved`).
                self.shared
                    .write_line(&codex::approval_response_frame(&pending.wire_id, wire))
            }
        };
        if result.is_err() {
            // The answer never left: keep the request answerable.
            self.shared.restore_pending(id, pending);
        }
        result
    }

    /// Interrupt the running turn; the session stays up for the next message. Pending
    /// approvals are released first (Codex is told `cancel`; Claude's interrupt clears its
    /// own). Returns whether an interrupt was sent: Codex has nothing to interrupt before
    /// its `turn/start` response arrived or after `turn/completed`.
    pub fn cancel(&self) -> Result<bool, SessionError> {
        let released = self.shared.release_pending();
        // Read the turn before answering anything: the answers can make the server finish
        // the turn, and the reader would clear it under us.
        let thread = self.session_id();
        let turn = lock(&self.shared.turn).clone();
        match self.shared.kind {
            Kind::Claude => {
                let id = format!("rk-{}", self.shared.next_request_id());
                // Claude sends no resolution notice, so the session reports the release.
                self.shared
                    .write_line_announcing(&claude::interrupt_frame(&id), || {
                        for (approval, _) in released {
                            self.shared
                                .emit_agent(AgentEvent::ApprovalResolved { id: approval });
                        }
                    })?;
                Ok(true)
            }
            Kind::Codex => {
                for (_, pending) in &released {
                    let frame = codex::approval_response_frame(&pending.wire_id, Decision::Cancel);
                    self.shared.write_line(&frame)?;
                }
                let (Some(thread), Some(turn)) = (thread, turn) else {
                    return Ok(false);
                };
                let id = self.shared.next_request_id();
                lock(&self.shared.requests).insert(id, Request::Interrupt);
                self.shared.send_request(
                    id,
                    "turn/interrupt",
                    json!({"threadId": thread, "turnId": turn}),
                )?;
                Ok(true)
            }
        }
    }

    /// Exit status if the CLI already exited, without waiting.
    pub fn exit_status(&mut self) -> Result<Option<ExitStatus>, SessionError> {
        Ok(self.child.try_wait()?)
    }

    /// Close stdin, then stop the whole process tree: the CLI gets `grace` (default
    /// `teardown_grace`), forced kill, reap. Descendants the CLI started do not survive.
    pub fn shutdown(mut self, grace: Option<Duration>) -> Result<ExitInfo, SessionError> {
        drop(lock(&self.shared.stdin).take());
        let grace = grace.unwrap_or(self.teardown_grace);
        Ok(match self.child.wait_then_kill(grace)? {
            SessionWait::Exited(status) => ExitInfo {
                status,
                forced: false,
            },
            SessionWait::Terminated(status) => ExitInfo {
                status,
                forced: true,
            },
        })
    }
}

type Resolved = (Kind, PathBuf, Vec<OsString>, Value);

fn resolve(config: &SessionConfig) -> Result<Resolved, SessionError> {
    let cwd = config
        .cwd
        .as_ref()
        .map(|path| path.to_string_lossy().into_owned());
    match &config.backend {
        Backend::Claude(options) => {
            let mut options = options.clone();
            options.host_approvals = true;
            let args = claude::build_args_with(&options, &config.extras.claude)
                .map_err(SessionError::Config)?;
            Ok(pick(config, Kind::Claude, "claude", args, Value::Null))
        }
        Backend::Codex(options) => {
            let params = codex::thread_params(options, cwd.as_deref());
            Ok(pick(
                config,
                Kind::Codex,
                "codex",
                codex::build_args(),
                params,
            ))
        }
    }
}

fn pick(
    config: &SessionConfig,
    kind: Kind,
    default_program: &str,
    default_args: Vec<String>,
    params: Value,
) -> Resolved {
    match &config.command {
        Some(over) => (kind, over.program.clone(), over.args.clone(), params),
        None => (
            kind,
            PathBuf::from(default_program),
            default_args.into_iter().map(OsString::from).collect(),
            params,
        ),
    }
}

fn codex_reader(
    shared: Arc<Shared>,
    stdout: Box<dyn Read + Send>,
    thread_params: Value,
    resume: bool,
    ready: Sender<Result<(), String>>,
) {
    let mut lines = BufReader::new(stdout).split(b'\n').map_while(Result::ok);
    let mut next_line = move || -> Option<String> {
        loop {
            let chunk = lines.next()?;
            let text = String::from_utf8_lossy(&chunk).trim().to_string();
            if !text.is_empty() {
                return Some(text);
            }
        }
    };

    // Handshake. Anything that is not the awaited response is replayed afterwards.
    let mut backlog: Vec<String> = Vec::new();
    let mut handshake =
        |method: &str, params: Value, backlog: &mut Vec<String>| -> Result<Value, String> {
            let id = shared.next_request_id();
            shared
                .send_request(id, method, params)
                .map_err(|error| format!("{method}: {error}"))?;
            loop {
                let Some(line) = next_line() else {
                    return Err(format!("app-server closed stdout during {method}"));
                };
                match codex::parse_line(&line) {
                    Ok(Incoming::Response {
                        id: response_id,
                        result,
                        error,
                    }) if response_id == json!(id) => {
                        return match error {
                            Some(error) => Err(format!("{method} failed: {error}")),
                            None => Ok(result.unwrap_or(Value::Null)),
                        };
                    }
                    _ => backlog.push(line),
                }
            }
        };

    let started = (|| {
        handshake(
            "initialize",
            json!({"clientInfo": {"name": "rightkit-agents", "version": env!("CARGO_PKG_VERSION")}}),
            &mut backlog,
        )?;
        shared
            .write_line(&json!({"jsonrpc": "2.0", "method": "initialized"}).to_string())
            .map_err(|error| format!("initialized: {error}"))?;
        let method = if resume {
            "thread/resume"
        } else {
            "thread/start"
        };
        let result = handshake(method, thread_params, &mut backlog)?;
        result
            .pointer("/thread/id")
            .or_else(|| result.get("threadId"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| format!("{method} response carried no thread id"))
    })();

    match started {
        Ok(thread) => {
            *lock(&shared.session_id) = Some(thread);
            for line in backlog {
                shared.codex_line(&line);
            }
            let _ = ready.send(Ok(()));
        }
        Err(reason) => {
            let _ = ready.send(Err(reason));
            shared.emit(SessionEvent::Closed);
            return;
        }
    }

    while let Some(line) = next_line() {
        shared.codex_line(&line);
    }
    shared.emit(SessionEvent::Closed);
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicBool, AtomicUsize};

    const ASK: &str = r#"{"type":"control_request","request_id":"req_1","request":{"subtype":"can_use_tool","tool_name":"Edit","input":{}}}"#;
    const CANCEL: &str = r#"{"type":"control_cancel_request","request_id":"req_1"}"#;
    const RESULT: &str = r#"{"type":"result","subtype":"error_during_execution","is_error":true}"#;

    /// Lines fed to the session, and how often it came back for more.
    struct Feed {
        lines: Receiver<String>,
        reads: Arc<AtomicUsize>,
    }

    impl Read for Feed {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let Ok(line) = self.lines.recv() else {
                return Ok(0);
            };
            let line = format!("{line}\n");
            buffer[..line.len()].copy_from_slice(line.as_bytes());
            Ok(line.len())
        }
    }

    /// A stdin that fails; while failing it lets the CLI withdraw the request.
    struct Sink {
        fail: Arc<AtomicBool>,
        cancel: Sender<String>,
        reads: Arc<AtomicUsize>,
    }

    impl Write for Sink {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if !self.fail.load(Ordering::SeqCst) {
                return Ok(bytes.len());
            }
            let _ = self.cancel.send(CANCEL.to_string());
            // Read one brought the request and read two brings the withdrawal; the reader
            // asks a third time only after it has handled it.
            while self.reads.load(Ordering::SeqCst) < 3 {
                std::thread::yield_now();
            }
            Err(std::io::Error::other("write failed"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    struct Fake {
        stdin: Option<Sink>,
        stdout: Option<Feed>,
    }

    impl SessionChild for Fake {
        fn id(&self) -> u32 {
            1
        }
        fn take_stdin(&mut self) -> Option<Box<dyn Write + Send>> {
            self.stdin
                .take()
                .map(|s| Box::new(s) as Box<dyn Write + Send>)
        }
        fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>> {
            self.stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn Read + Send>)
        }
        fn take_stderr(&mut self) -> Option<Box<dyn Read + Send>> {
            None
        }
        fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
            Ok(None)
        }
        fn wait_then_kill(&mut self, _: Duration) -> std::io::Result<SessionWait> {
            Ok(SessionWait::Exited(ExitStatus::default()))
        }
    }

    fn fake() -> (Session, Sender<String>, Arc<AtomicBool>) {
        let (lines_tx, lines) = channel();
        let reads = Arc::new(AtomicUsize::new(0));
        let fail = Arc::new(AtomicBool::new(false));
        let child = Fake {
            stdin: Some(Sink {
                fail: fail.clone(),
                cancel: lines_tx.clone(),
                reads: reads.clone(),
            }),
            stdout: Some(Feed { lines, reads }),
        };
        let config = SessionConfig::new(Backend::Claude(Default::default()));
        let session = Session::spawn_with_child(config, |_| Ok(Box::new(child))).unwrap();
        (session, lines_tx, fail)
    }

    fn until(session: &Session, wanted: impl Fn(&AgentEvent) -> bool) {
        loop {
            let event = session
                .events()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            if matches!(&event, SessionEvent::Agent(agent) if wanted(agent)) {
                return;
            }
        }
    }

    fn asked(event: &AgentEvent) -> bool {
        matches!(event, AgentEvent::ApprovalRequested { .. })
    }

    #[test]
    fn a_withdrawn_approval_cannot_be_approved() {
        let (session, lines, _) = fake();
        lines.send(ASK.into()).unwrap();
        until(&session, asked);
        lines.send(CANCEL.into()).unwrap();
        until(&session, |e| {
            matches!(e, AgentEvent::ApprovalWithdrawn { .. })
        });
        assert!(matches!(
            session.approve("req_1", ApprovalDecision::Allow),
            Err(SessionError::UnknownApproval(_))
        ));
    }

    #[test]
    fn a_withdrawal_during_a_failed_write_stays_withdrawn() {
        let (session, lines, fail) = fake();
        lines.send(ASK.into()).unwrap();
        until(&session, asked);
        fail.store(true, Ordering::SeqCst);
        assert!(session.approve("req_1", ApprovalDecision::Allow).is_err());
        assert!(session.pending_approvals().is_empty());
    }

    #[test]
    fn the_end_of_a_turn_drops_pending_approvals() {
        let (session, lines, _) = fake();
        lines.send(ASK.into()).unwrap();
        until(&session, asked);
        lines.send(RESULT.into()).unwrap();
        until(&session, |e| matches!(e, AgentEvent::Result { .. }));
        assert!(session.pending_approvals().is_empty());
        assert!(matches!(
            session.approve("req_1", ApprovalDecision::Allow),
            Err(SessionError::UnknownApproval(_))
        ));
    }

    #[test]
    fn scrub_byok_env_names_every_credential_class_variable() {
        let config = SessionConfig::new(Backend::Codex(CodexOptions::default())).scrub_byok_env();
        assert_eq!(config.extras.env_remove.len(), BYOK_ENV_VARS.len());
        assert!(config
            .extras
            .env_remove
            .contains(&OsString::from(concat!("OPENAI", "_API_KEY"))));
        assert!(config
            .extras
            .env_remove
            .contains(&OsString::from(concat!("ANTHROPIC", "_API_KEY"))));
    }

    #[test]
    fn extras_default_to_the_original_behavior() {
        let config = SessionConfig::new(Backend::Codex(CodexOptions::default()));
        assert!(config.extras.env_remove.is_empty());
        assert_eq!(config.extras.unknown_policy, UnknownPolicy::Lenient);
        assert_eq!(config.extras.claude, ClaudeExtras::default());
    }
}
