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

use super::ChatError;
use super::Envelope;
use super::LocalSession;
use super::Receipt;
use super::ReceiptState;
use super::codex_hook;
use super::deliver_claude::shim;
use super::store::Store;
pub use rightkit_chat_bridge_core::chat::deliver_codex::*;
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;
use std::time::Instant;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

/// Delivery through the Codex desktop app's own IPC socket (`~/.codex/ipc/ipc.sock`), ported
/// from the Codex TUI's IDE-context client (codex-rs `tui/src/ide_context/ipc.rs`, tag
/// rust-v0.163.0) and live-tested with `ipc_client.py`.
///
/// Framing: a `u32` little-endian byte length, then one JSON object. Handshake: a request
/// `{type:"request", requestId, sourceClientId:"initializing-client", version:0,
/// method:"initialize", params:{clientType}}`; the response's `result.clientId` is this
/// client's id for every later request. Then `thread-owner-discovery` (version 1, params
/// `{hostId:"local", conversationId}`): `resultType:"success"` carries `handledByClientId`
/// when an app window owns the thread. Then `thread-follower-start-turn` (version 2,
/// `targetClientId` = that owner, params `{conversationId, turnStart:{request:{threadId,
/// input:[{type:"text",text,text_elements:[]}]}, context:{}}}`), which starts a turn, or
/// steers an active one, inside the app. Anything the router sends this client meanwhile is
/// declined (`client-discovery-request` gets `canHandle:false`, a request gets an error).
/// Nothing is sent when the socket is missing or the handshake fails.
#[cfg(unix)]
pub mod app_ipc {
    use serde_json::{Value, json};
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    /// Budget for connect, handshake and owner discovery together, so a send never blocks long.
    pub const DISCOVERY_BUDGET: Duration = Duration::from_millis(1500);
    /// How long `thread-follower-start-turn` is waited for once sent. Writing the request counts
    /// against it too (one deadline per call, see `call`).
    pub const START_TURN_BUDGET: Duration = Duration::from_secs(5);
    /// The longest the hook, wake and queue routes take after the app route declines (a hook
    /// watch of about 3 s, or a probe of 5 s, an ownership look of 1.5 s, a 10 s wake watch and a
    /// 5 s queue run, with room).
    pub const FALLBACK_RESERVE: Duration = Duration::from_secs(19);
    // A message from another computer arrives over ssh (`links::run`, which gives up at
    // `REMOTE_TIMEOUT`). This route and the slowest route after it must both end inside that, or the
    // sender sees a timeout for a message that was in fact delivered or is still being sent.
    pub const _: () = assert!(
        DISCOVERY_BUDGET.as_millis() + START_TURN_BUDGET.as_millis() + FALLBACK_RESERVE.as_millis()
            < crate::chat::links::REMOTE_TIMEOUT.as_millis()
    );
    pub const MAX_FRAME: usize = 16 * 1024 * 1024;

    pub enum Outcome {
        /// The app answered owner discovery and no window owns the thread: nothing was sent. This
        /// is the only proof that no app client holds the thread.
        NoOwner,
        /// The socket, handshake or discovery did not work, so ownership is unknown: nothing was
        /// sent, and nothing may treat the thread as unowned (a second writer could be hurt).
        Unknown,
        /// The chat was no longer provably idle when the turn was about to be sent: nothing was
        /// sent (the app would steer a running turn, #365).
        Busy,
        /// The owner accepted the turn.
        Started,
        /// The owner answered with an error: nothing was started.
        Refused,
        /// The request was sent but no answer came in time: it may have been started.
        Unconfirmed,
    }

    pub fn socket_path() -> Option<std::path::PathBuf> {
        Some(
            crate::chat::account_home()
                .join(".codex")
                .join("ipc")
                .join("ipc.sock"),
        )
    }

    pub fn request_id() -> String {
        let mut b = [0u8; 16];
        let ok = std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut b))
            .is_ok();
        if !ok {
            let n = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            b.copy_from_slice(&n.to_le_bytes());
        }
        b[6] = (b[6] & 0x0f) | 0x40;
        b[8] = (b[8] & 0x3f) | 0x80;
        let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
        format!(
            "{}-{}-{}-{}-{}",
            &h[0..8],
            &h[8..12],
            &h[12..16],
            &h[16..20],
            &h[20..32]
        )
    }

    /// Writes the whole frame before `deadline`: every write is bounded by what is left of it, so
    /// a peer that stops reading cannot hold the sender past the deadline (a plain `write_all`
    /// with one socket timeout restarts that timeout after every partial write).
    pub fn write_frame(s: &mut UnixStream, v: &Value, deadline: Instant) -> std::io::Result<()> {
        let payload = serde_json::to_vec(v)?;
        let len = u32::try_from(payload.len())
            .map_err(|_| std::io::Error::other("frame exceeds u32 length"))?;
        let mut frame = Vec::with_capacity(4 + payload.len());
        frame.extend_from_slice(&len.to_le_bytes());
        frame.extend_from_slice(&payload);
        let mut at = 0;
        while at < frame.len() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            s.set_write_timeout(Some(left))?;
            match s.write(&frame[at..]) {
                Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
                Ok(n) => at += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        s.flush()
    }

    /// Whether the router's error answer says the request timed out (its own `timeoutMs`, or the
    /// owner not answering): the turn may have started, so this is not a refusal.
    pub fn router_timed_out(response: &Value) -> bool {
        let text = match &response["error"] {
            Value::String(s) => s.to_lowercase(),
            Value::Null => String::new(),
            other => other.to_string().to_lowercase(),
        };
        text.contains("timeout") || text.contains("timed out") || text.contains("timed-out")
    }

    pub fn read_exact_by(
        s: &mut UnixStream,
        buf: &mut [u8],
        deadline: Instant,
    ) -> std::io::Result<()> {
        let mut at = 0;
        while at < buf.len() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            s.set_read_timeout(Some(left))?;
            match s.read(&mut buf[at..]) {
                Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => at += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    pub fn read_frame(s: &mut UnixStream, deadline: Instant) -> std::io::Result<Value> {
        let mut head = [0u8; 4];
        read_exact_by(s, &mut head, deadline)?;
        let len = u32::from_le_bytes(head) as usize;
        if len > MAX_FRAME {
            return Err(std::io::Error::other("frame too large"));
        }
        let mut body = vec![0u8; len];
        read_exact_by(s, &mut body, deadline)?;
        serde_json::from_slice(&body).map_err(std::io::Error::other)
    }

    /// Send one request and wait for its response, declining whatever else is routed here.
    pub fn call(
        s: &mut UnixStream,
        client: &str,
        method: &str,
        version: u32,
        params: Value,
        target: Option<&str>,
        budget: Duration,
    ) -> std::io::Result<Value> {
        let deadline = Instant::now() + budget;
        let rid = request_id();
        let mut req = json!({"type": "request", "requestId": rid, "sourceClientId": client,
            "version": version, "method": method, "params": params,
            "timeoutMs": budget.as_millis() as u64});
        if let Some(t) = target {
            req["targetClientId"] = json!(t);
        }
        write_frame(s, &req, deadline)?;
        loop {
            let m = read_frame(s, deadline)?;
            match m["type"].as_str() {
                Some("response") if m["requestId"].as_str() == Some(rid.as_str()) => return Ok(m),
                Some("client-discovery-request") => {
                    write_frame(
                        s,
                        &json!({"type": "client-discovery-response",
                            "requestId": m["requestId"], "response": {"canHandle": false}}),
                        deadline,
                    )?;
                }
                Some("request") => {
                    write_frame(
                        s,
                        &json!({"type": "response", "requestId": m["requestId"],
                            "resultType": "error", "error": "no-handler-for-request"}),
                        deadline,
                    )?;
                }
                _ => {}
            }
        }
    }

    /// Connects within `wait`. A connect the kernel holds past it is left on its own thread.
    pub fn connect_within(path: std::path::PathBuf, wait: Duration) -> std::io::Result<UnixStream> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("codex-app-connect".into())
            .spawn(move || {
                let _ = tx.send(UnixStream::connect(path));
            })?;
        rx.recv_timeout(wait)
            .map_err(|_| std::io::ErrorKind::TimedOut)?
    }

    pub fn connect_and_discover(thread: &str) -> Option<(UnixStream, String, Option<String>)> {
        let path = socket_path()?;
        let started = Instant::now();
        let mut s = connect_within(path, DISCOVERY_BUDGET).ok()?;
        let left = |used: Instant| DISCOVERY_BUDGET.saturating_sub(used.elapsed());
        let init = call(
            &mut s,
            "initializing-client",
            "initialize",
            0,
            json!({"clientType": crate::chat::brand::brand().client_type}),
            None,
            left(started),
        )
        .ok()?;
        if init["resultType"].as_str() != Some("success") {
            return None;
        }
        let client = init["result"]["clientId"].as_str()?.to_string();
        let found = call(
            &mut s,
            &client,
            "thread-owner-discovery",
            1,
            json!({"hostId": "local", "conversationId": thread}),
            None,
            left(started),
        )
        .ok()?;
        if found["resultType"].as_str() != Some("success") {
            return None;
        }
        let owner = found["handledByClientId"].as_str().map(str::to_string);
        Some((s, client, owner))
    }

    /// Whether a Codex app client may hold a chat, for the headless wake (`wake_idle`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Holder {
        /// Proven: no app is listening (no socket, or nothing accepts on it), or the app answered
        /// owner discovery and no window owns the thread. Only this lets a headless writer start.
        Nobody,
        /// An app window owns the thread.
        Held,
        /// The socket, handshake or discovery failed in some other way: ownership is unknown,
        /// which is never treated as absence (Astra F4).
        Unknown,
    }

    /// Who holds `thread` in the Codex app, looked at once, within `DISCOVERY_BUDGET`.
    pub fn holder(thread: &str) -> Holder {
        let Some(path) = socket_path() else {
            return Holder::Unknown;
        };
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Holder::Nobody,
            _ => {}
        }
        match connect_within(path, DISCOVERY_BUDGET) {
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound
                ) =>
            {
                return Holder::Nobody;
            }
            Err(_) => return Holder::Unknown,
            Ok(_) => {}
        }
        match connect_and_discover(thread) {
            None => Holder::Unknown,
            Some((_, _, Some(_))) => Holder::Held,
            Some((_, _, None)) => Holder::Nobody,
        }
    }

    /// Whether the desktop app owns `thread`; if so, start a turn with `text` there.
    /// `still_idle` is asked once more after discovery and right before the turn is sent: the app
    /// call starts a turn or steers a running one, and the router offers no idle-only admission,
    /// so a chat that is no longer provably idle is never sent to (`Outcome::Busy`).
    pub fn deliver(thread: &str, text: &str, still_idle: impl FnOnce() -> bool) -> Outcome {
        let Some((mut s, client, owner)) = connect_and_discover(thread) else {
            return Outcome::Unknown;
        };
        let Some(owner) = owner else {
            return Outcome::NoOwner;
        };
        if !still_idle() {
            return Outcome::Busy;
        }
        let params = json!({"conversationId": thread, "turnStart": {
            "request": {"threadId": thread,
                "input": [{"type": "text", "text": text, "text_elements": []}]},
            "context": {}}});
        match call(
            &mut s,
            &client,
            "thread-follower-start-turn",
            2,
            params,
            Some(owner.as_str()),
            START_TURN_BUDGET,
        ) {
            Ok(r) if r["resultType"].as_str() == Some("success") => Outcome::Started,
            // The router (or the owner) timed out waiting: the turn may have started.
            Ok(r) if router_timed_out(&r) => Outcome::Unconfirmed,
            Ok(_) => Outcome::Refused,
            Err(_) => Outcome::Unconfirmed,
        }
    }
}

mod discovery;

pub use discovery::*;

mod wake;

pub use wake::*;
