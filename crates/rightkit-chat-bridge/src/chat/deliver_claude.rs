//! Push a Chat message into a running Claude chat on this computer, and
//! listen for the chat's replies.
//!
//! Every Claude Code / Claude Desktop (Code tab) chat process publishes
//! `~/.claude/sessions/<pid>.json` (pid, sessionId, name, peerProtocol,
//! messagingSocketPath, procStart, pidDomain) and a 0600 key file
//! `~/.claude/sessions/<pid>.<hash>.key` holding `{peerToken, procStart,
//! pidDomain}`. The chat listens on a Unix stream socket (a named pipe on
//! Windows) and speaks newline-delimited JSON:
//!
//! Wire shape (captured from a real Claude Code 2.1.293 session on macOS). One
//! newline-terminated JSON line; the sender's identity lives inside the content
//! as a wrapper tag, not in top-level fields:
//!
//! `{"msgV":1,"msg_id":..,"type":"user","message":{"role":"user","content":
//! "<cross-session-message from=\"uds:<reply>\" from-session=\"..\"
//! from-name=\"<peer> via the host app\" from-mode=\"<bypass|prompting>\">\n<text>\n</cross-session-message>"},
//! "priority":"next","from":"uds:<reply>"}`
//!
//! On macOS/Linux no auth line is sent. On native Windows the auth frame
//! `{"type":"auth","token":<peerToken>}` goes first, using the key file token.
//! The whole payload is prepared before connecting (the chat wants it within
//! 30 s). Outcomes: an explicit chat verdict is Delivered, Queued (accepted or
//! held natively, consumption unknown) or Refused; a real client is normally
//! silent, so no control frame within 3 s, or a close without one, is only Sent
//! (transport ok, no verdict). The chat may answer with `{"type":"control","action":
//! "peer_message_status"|"peer_message_hold"|..}`. The key is read but never
//! logged or put in an error.
//!
//! Replies: the chat answers to `from`, a socket this process listens on
//! (`ReplyHub`). One socket per remote peer, so a reply knows who it is for.
//! Empty connections (a liveness probe) are tolerated. Both ends use the published
//! `rightkit-daemon` transport (`Listener`, `open_stream`): on Windows the reply
//! listener is one named pipe, `\\.\pipe\LOCAL\cc-msg-<fnv>`, whose DACL grants the
//! current user only, and every accept checks the peer is the current user. The
//! stream has no timeouts of its own, so a watcher thread per stage (connect 3 s by
//! the transport, write 3 s, ACK read 10 s, reply idle 5 s and 30 s in all) aborts
//! the connection when a bound passes; a write that stalls is reported by name. The
//! `pulse-chat-noreply` placeholder `from` is advertised only when no reply route can
//! be made (no hub, or the bind failed); the receipt then says replies are unavailable.
//! ACK readers stop after 10 s or 64 KiB; reply connections after 30 s, at most 64 at once.

use super::claude_inbound::Inbound;
use super::{ChatError, Envelope, LocalSession, Receipt, ReceiptState, Store, codex_hook};
#[cfg(windows)]
use rightkit_daemon::Listener;
#[cfg(any(unix, windows))]
use rightkit_daemon::{Accepted, Conn};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

/// The only `peerProtocol` this code speaks.
pub const PEER_PROTOCOL: u64 = 1;
/// How long to wait for the chat's accept / hold / refuse.
const ACK_WINDOW: Duration = Duration::from_secs(3);
/// How often the wait for a verdict looks for the chat's notice on the reply address, and
/// how long that notice may still take once the chat has closed the connection.
const STATUS_POLL: Duration = Duration::from_millis(50);
const STATUS_GRACE: Duration = Duration::from_millis(750);
/// Absolute limit on reading a chat's ACK frames, and the most bytes read.
const ACK_DEADLINE: Duration = Duration::from_secs(10);
const ACK_MAX_BYTES: usize = 64 * 1024;
/// Absolute limit on one reply connection, how many may be open at once.
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
const REPLY_DEADLINE: Duration = Duration::from_secs(30);
/// A reply connection that sends nothing for this long is cut.
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
const REPLY_IDLE: Duration = Duration::from_secs(5);
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
const MAX_REPLY_CONNECTIONS: usize = 64;
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
const MAX_REPLY_BYTES: usize = 1024 * 1024;
/// Hook route: how long a message is watched for its claim, the gap between checks, and how
/// recent the plugin's hook run must be for the session.
const HOOK_POLLS: u32 = 8;
const HOOK_POLL_GAP: Duration = Duration::from_millis(250);
const HOOK_SEEN_WITHIN: Duration = Duration::from_secs(6 * 3600);
/// How long `ReplyHub::stop` waits for its listener threads.
const STOP_JOIN: Duration = Duration::from_secs(2);
/// A per-peer reply socket nobody asked for in this long is closed (issue #501: one socket and one
/// accept thread per remote chat ever seen grew for the engine's whole life; 22 after 46 h). The
/// same 24 hours as the routes `hub::ROUTE_WINDOW_MS` restores on start, so a route a restart
/// would bring back is never closed early; the next message from that chat listens again.
#[cfg(unix)]
const REPLY_ROUTE_IDLE: Duration = Duration::from_secs(24 * 60 * 60);
/// Per-peer reply sockets closed as idle since the process started (`reply_route_counts`).
#[cfg(unix)]
static REPLY_ROUTES_CLOSED: AtomicUsize = AtomicUsize::new(0);

/// The few places this file touches the types `chat/mod.rs` owns. If those
/// types differ, adapt here only.
///
/// `chat/mod.rs` provides `Receipt::{delivered,held,refused,unsupported}`
/// and `ChatError::{SessionGone,AuthRejected,Io}`; the envelope's text is
/// `body`; `LocalSession::pid` is optional.
pub(super) mod shim {
    use super::*;

    use crate::chat::ReceiptState;

    fn receipt(state: ReceiptState, reason: &str) -> Receipt {
        Receipt {
            msg_id: String::new(),
            session: String::new(),
            state,
            detail: reason.to_string(),
        }
    }
    /// The chat confirmed it has the message.
    pub fn delivered(reason: &str) -> Receipt {
        receipt(ReceiptState::Delivered, reason)
    }
    /// The chat's native queue accepted it; whether it was consumed is unknown.
    pub fn queued(reason: &str) -> Receipt {
        receipt(ReceiptState::Queued, reason)
    }
    /// The transport succeeded; the chat gave no verdict.
    pub fn held(reason: &str) -> Receipt {
        receipt(ReceiptState::Held, reason)
    }
    pub fn sent(reason: &str) -> Receipt {
        receipt(ReceiptState::Sent, reason)
    }
    /// The dispatch may or may not have happened.
    pub fn unknown(reason: &str) -> Receipt {
        receipt(ReceiptState::Unknown, reason)
    }
    pub fn refused(reason: &str) -> Receipt {
        receipt(ReceiptState::Refused, reason)
    }
    pub fn unsupported(reason: &str) -> Receipt {
        receipt(ReceiptState::Unsupported, reason)
    }
    pub fn gone(reason: &str) -> ChatError {
        ChatError::SessionGone(reason.to_string())
    }
    pub fn auth_rejected(reason: &str) -> ChatError {
        ChatError::AuthRejected(reason.to_string())
    }
    pub fn io(reason: &str) -> ChatError {
        ChatError::Io(reason.to_string())
    }
    pub fn env_id(env: &Envelope) -> &str {
        &env.id
    }
    pub fn env_text(env: &Envelope) -> &str {
        &env.body
    }
    /// Names one remote chat; replies to it come back to `<device>:<session>`.
    pub fn env_peer_key(env: &Envelope) -> String {
        format!("{}:{}", env.from.device, env.from.session)
    }
    pub fn session_pid(session: &LocalSession) -> u32 {
        session.pid.unwrap_or(0)
    }
}

/// What the running Claude Code processes say about where their chats live.
#[derive(Clone, Debug, Default)]
pub struct RunningScan {
    /// The config folders (`<home>/.claude`, or a `CLAUDE_CONFIG_DIR`) that hold the session
    /// registry file of a running chat, read from that process's own environment.
    pub configs: Vec<PathBuf>,
    /// `(pid, why)` for each running chat whose registry the host app could not find or read: silence
    /// about these must never look like "no chat" (`<cli> chat status` prints them).
    pub unreadable: Vec<(u32, String)>,
}

/// How long one process scan serves every caller (the roster is read several times a second
/// while the hub runs; a scan reads the command line of every process and the environment of
/// each Claude one, measured on the Dell at 3 to 4 s of CPU per scan, #449). The scan only adds
/// profile folders outside the known ones, so a new one showing up to 30 s late costs little.
const SCAN_TTL: Duration = Duration::from_secs(30);
/// A process younger than this may not have written its registry file yet.
const SCAN_SETTLE_MS: u64 = 20_000;

struct SessionFiles {
    socket: String,
    #[cfg_attr(not(windows), allow(dead_code))]
    token: String,
}

/// What the roster saw of a chat: the delivery must find the same chat, started at
/// the same time, in the same pid domain.
struct Expected {
    session_id: String,
    start: Option<String>,
    domain: Option<String>,
}

/// Why `open_session` refused. Only `KeyFileUnusable` may lead to the socket fallback.
enum OpenError {
    /// Any refusal that says the process or chat is not provably the listed one (different
    /// session id, start or domain; no registry file; no socket; no token): the refusal stands.
    Refused(ChatError),
    /// The registry file names this session and its start, but the key file is missing or
    /// unreadable, or belongs to another key generation. Carries the registry's socket.
    KeyFileUnusable { error: ChatError, socket: String },
}

type Writer = Box<dyn Write + Send>;
type Reader = Box<dyn Read + Send>;

/// An open connection to a chat: its two halves and the handle that aborts it from another thread
/// (a blocked read or write then returns).
struct ChatStream {
    writer: Writer,
    reader: Reader,
    abort: Arc<dyn Fn() + Send + Sync>,
}

/// What a `watch` thread and its stage share.
struct Watch {
    done: AtomicBool,
    fired: AtomicBool,
}

impl Watch {
    /// The stage ended by itself: the watcher stops without touching the connection.
    fn finish(&self) {
        self.done.store(true, Ordering::SeqCst);
    }

    /// The watcher cut the connection because a bound passed.
    fn fired(&self) -> bool {
        self.fired.load(Ordering::SeqCst)
    }
}

/// A reader that notes when it last got bytes, for a `watch` idle bound.
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
struct Tracked<R> {
    inner: R,
    last: Arc<Mutex<Instant>>,
}

impl<R: Read> Read for Tracked<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            *self.last.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        }
        Ok(n)
    }
}

enum Verdict {
    Delivered(String),
    /// Accepted by the chat's own queue; consumption is not confirmed.
    Queued(String),
    /// The chat holds the message for its user's approval.
    Held(String),
    Refused(String),
    AuthRejected(String),
    Protocol(String),
}

/// The longest text `wrap_content` accepts: the envelope body limit plus room for the header
/// line `agent_text` puts before it.
const MAX_WRAPPED_TEXT_BYTES: usize = super::envelope::MAX_BODY_BYTES + 16 * 1024;

const TAG_OPEN: &str = "<cross-session-message";
const TAG_CLOSE: &str = "</cross-session-message>";

/// Attributes and body of a `<cross-session-message ...>` wrapper, if `content` is one.
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
fn parse_wrapper(content: &str) -> Option<(HashMap<String, String>, String)> {
    let rest = content.trim().strip_prefix(TAG_OPEN)?;
    if !rest.starts_with(char::is_whitespace) && !rest.starts_with('>') {
        return None;
    }
    let mut attrs = HashMap::new();
    let mut chars = rest.char_indices().peekable();
    let body_start = loop {
        let (i, c) = chars.next()?;
        if c == '>' {
            break i + 1;
        }
        if c.is_whitespace() {
            continue;
        }
        let mut key = String::from(c);
        loop {
            match chars.next()? {
                (_, '=') => break,
                (_, k) => key.push(k),
            }
        }
        if chars.next()?.1 != '"' {
            return None;
        }
        let mut value = String::new();
        loop {
            match chars.next()? {
                (_, '"') => break,
                (_, v) => value.push(v),
            }
        }
        attrs.insert(key.trim().to_string(), value);
    };
    let inner = &rest[body_start..];
    let end = inner.rfind(TAG_CLOSE).unwrap_or(inner.len());
    Some((attrs, inner[..end].trim().to_string()))
}

/// How long a woken Desktop chat has to start its CLI (Desktop starts it with `--resume` when the
/// chat's page is shown; `claude_chats::FIRST_WAIT` allows a first start as long). This is the
/// hub's wait: the hub answers its caller `queued` after `HUB_VERDICT_WAIT` and finishes the wake
/// here, on its own worker, keeping the message in the chat's inbox if it fails or stops (F6).
const WAKE_WAIT: Duration = Duration::from_secs(60);
/// The wait when no hub runs (the CLI delivers in its own process and cannot go on after it
/// answers): inside the 60 s a linked computer's ssh command gives a post (`links::REMOTE_TIMEOUT`).
const WAKE_WAIT_DIRECT: Duration = Duration::from_secs(40);
const _: () =
    assert!(WAKE_WAIT_DIRECT.as_millis() + 5_000 <= super::links::REMOTE_TIMEOUT.as_millis());

/// Held by the wake of an idle Desktop chat running in this process.
static WAKE_TURN: Mutex<()> = Mutex::new(());

// ---- the chat's own notice about a message ---------------------------------------

/// What chats said about messages posted to them: (message id, status, reason), newest
/// last. Claude sends this notice to the reply address, never on the connection the
/// message came in on: `held` (parked for its owner's approval), `denied`, `expired`,
/// `refused`, `dropped`, or `delivered` once a held one is let through. A message it
/// simply takes gets no notice.
static STATUSES: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());
const STATUSES_KEPT: usize = 256;

#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
fn record_status(msg_id: &str, status: &str, reason: &str) {
    let mut all = STATUSES.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|(id, _, _)| id != msg_id);
    if all.len() >= STATUSES_KEPT {
        all.remove(0);
    }
    let reason = reason.split_whitespace().collect::<Vec<_>>().join(" ");
    all.push((msg_id.to_string(), status.to_string(), reason));
}

// ---- replies from chats ----------------------------------------------------------

/// The remote peer whose message was last posted to each chat here (chat id, peer key).
/// A reply that arrives on a pipe shared by every peer is matched to its peer with it.
static LAST_PEER: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
fn last_peer(chat: &str) -> Option<String> {
    let all = LAST_PEER.lock().unwrap_or_else(|e| e.into_inner());
    all.iter()
        .find(|(id, _)| id == chat)
        .map(|(_, peer)| peer.clone())
}

/// A chat's reply, arrived on one remote peer's reply socket.
#[derive(Clone, Debug)]
pub struct ReplyMessage {
    /// The remote peer this reply goes to (the `peer_key` the address was made for).
    pub peer_key: String,
    pub from_session_id: String,
    pub from_name: String,
    pub text: String,
    /// The frame's own message id.
    pub msg_id: String,
    /// The id of the message being answered, when the frame names one (`in_reply_to`,
    /// `reply_to` or `replyTo`; Claude's peer protocol is not known to send any).
    pub in_reply_to: Option<String>,
}

type OnReply = Arc<dyn Fn(ReplyMessage) + Send + Sync>;
type IsKnown = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Listens on one Unix socket (a named pipe on Windows) per remote peer and
/// turns frames from known local chats into `ReplyMessage`s.
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
pub struct ReplyHub {
    on_reply: OnReply,
    is_known: IsKnown,
    stop: Arc<AtomicBool>,
    paths: Mutex<HashMap<String, String>>,
    /// Per peer key: when its route was last asked for, its listener and that listener's own
    /// stop flag, so an idle route can be closed alone (`close_idle_routes`).
    #[cfg(unix)]
    routes: Mutex<HashMap<String, RouteListener>>,
    /// The listeners this hub bound, woken at `stop` so their blocked accept returns.
    #[cfg(any(unix, windows))]
    listeners: Mutex<Vec<Arc<Listener>>>,
    threads: Mutex<Vec<std::thread::JoinHandle<()>>>,
    /// The store of Chat folder this hub serves, for receipts from a chat's own notices.
    /// None for a hub made without one (no receipts are recorded then).
    store: Option<Store>,
}

/// The Unix reply listener: an owner-only socket that is accepted from with a bounded wait, so
/// closing a route never depends on the socket file still existing (#570, C2: the older
/// `rightkit_daemon::Listener::accept` blocks until a connection arrives, and the only way to wake it
/// was to connect to its path, which fails once `/tmp/cc-socks` was cleaned up and left the accept
/// thread, and the socket it holds, alive). Same rules as the published listener: a path that is
/// not our own socket is never replaced, a dead socket of ours is, the mode is 0600, and the peer's
/// user is checked before a byte is read (`verify_peer_is_current_user`).
#[cfg(unix)]
struct Listener {
    listener: std::os::unix::net::UnixListener,
    path: PathBuf,
}

/// How long one `accept` waits before it returns so the caller can look at its stop flags.
#[cfg(unix)]
const ACCEPT_POLL: Duration = Duration::from_millis(500);

#[cfg(unix)]
impl Listener {
    fn bind(endpoint: &str, _max_instances: u32) -> std::io::Result<Self> {
        use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
        let path = PathBuf::from(endpoint);
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            // SAFETY: geteuid has no preconditions and cannot fail.
            let me = unsafe { libc::geteuid() };
            if meta.uid() != me || !meta.file_type().is_socket() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AddrInUse,
                    "endpoint path is occupied by something that is not our socket",
                ));
            }
            if std::os::unix::net::UnixStream::connect(&path).is_ok() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AddrInUse,
                    "a live host already serves this endpoint",
                ));
            }
            let _ = std::fs::remove_file(&path);
        }
        let listener = std::os::unix::net::UnixListener::bind(&path)?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        Ok(Self { listener, path })
    }

    /// Waits up to `ACCEPT_POLL` for a connection. No connection in that time is
    /// `Accepted::Vanished` (nothing to do), so the caller's loop checks its flags and calls again.
    fn accept(&self) -> std::io::Result<Accepted> {
        use std::os::fd::AsRawFd;
        let mut fd = libc::pollfd {
            fd: self.listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: `fd` is one valid pollfd for the duration of the call.
        let ready = unsafe { libc::poll(&mut fd, 1, ACCEPT_POLL.as_millis() as libc::c_int) };
        if ready < 0 {
            let error = std::io::Error::last_os_error();
            return if error.kind() == std::io::ErrorKind::Interrupted {
                Ok(Accepted::Vanished)
            } else {
                Err(error)
            };
        }
        let stream = match self.listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                return Ok(Accepted::Vanished);
            }
            Err(error) => return Err(error),
        };
        // The accepted stream is used with blocking reads (the watcher cuts it by `shutdown`).
        stream.set_nonblocking(false)?;
        match rightkit_daemon::verify_peer_is_current_user(&stream) {
            Ok(peer) => {
                let reader = stream.try_clone()?;
                let writer = stream.try_clone()?;
                Ok(Accepted::Conn(Conn {
                    peer,
                    reader: Box::new(reader),
                    writer: Box::new(writer),
                    // Not used by the reply handler.
                    peer_closed: Arc::new(|| false),
                    shutdown: Arc::new(move || {
                        let _ = stream.shutdown(std::net::Shutdown::Both);
                    }),
                }))
            }
            Err(rightkit_daemon::PeerError::Query(_)) => Ok(Accepted::Vanished),
            Err(error) => Ok(Accepted::Rejected(error.to_string())),
        }
    }

    /// Pokes a waiting accept so it returns at once; the bounded wait covers a missing socket file.
    fn wake(&self) {
        let _ = std::os::unix::net::UnixStream::connect(&self.path);
    }

    fn cleanup(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// One per-peer reply listener: when its route was last asked for, the flag that ends its accept
/// thread, and the listener (woken so a blocked accept sees the flag).
#[cfg(unix)]
struct RouteListener {
    used: Instant,
    closed: Arc<AtomicBool>,
    listener: Arc<Listener>,
}

/// Where a reply to a Chat message will arrive, or why it can't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyRoute {
    /// A socket (named pipe on Windows) this process listens on.
    Listening(String),
    /// No reply route could be made; the reason.
    Unavailable(String),
}

/// Open reply connections across every hub, and the guard that counts one.
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
static OPEN_REPLIES: AtomicUsize = AtomicUsize::new(0);

#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
struct ConnectionSlot;

#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
impl ConnectionSlot {
    /// A slot, or None (logged) when 64 connections are already open.
    fn take() -> Option<ConnectionSlot> {
        let taken = OPEN_REPLIES
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_REPLY_CONNECTIONS).then_some(n + 1)
            })
            .is_ok();
        if taken {
            Some(ConnectionSlot)
        } else {
            eprintln!(
                "{}: too many open reply connections; refusing one",
                super::brand::brand().chat_marker()
            );
            None
        }
    }
}

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        OPEN_REPLIES.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Which listener generation owns each Unix socket path, so a stopped listener never
/// unlinks the socket a newer one bound at the same path.
#[cfg(unix)]
static LISTENERS: Mutex<Vec<(PathBuf, u64)>> = Mutex::new(Vec::new());
#[cfg(unix)]
static LISTENER_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

static HUB: OnceLock<Mutex<Option<Arc<ReplyHub>>>> = OnceLock::new();

/// The folder the chats' own messaging sockets live in, learnt from the last chat a
/// message was posted to.
#[cfg(unix)]
static CHAT_SOCKET_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// A message's content as plain text: a string, or the text blocks of an array.
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
fn content_text(content: &Value) -> Option<String> {
    let text = match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}

mod sessions;
pub use sessions::*;
mod reply_hub;
pub use reply_hub::*;
