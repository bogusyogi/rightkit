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

use super::ChatError;
use super::Envelope;
use super::LocalSession;
use super::Receipt;
use super::ReceiptState;
use super::Store;
use super::claude_inbound::Inbound;
use super::codex_hook;
pub use rightkit_chat_bridge_core::chat::deliver_claude::*;
use serde_json::Value;
use serde_json::json;
use std::io::Read;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::mpsc;
use std::time::Duration;
use std::time::Instant;

mod sessions;

pub use sessions::*;

mod reply_hub;

pub use reply_hub::*;
