//! The host app chat: the cross-machine part of AI chats messaging each other.
//! Chats on one computer already talk natively (Claude to Claude over their
//! sockets, Claude to Codex with `codex queue`). the host app links computers over
//! ssh and delivers natively on the receiving side.
//!
//! Pieces
//! * `calls`: durable calls to a chat, a new model chat or a registered agent, answered on the
//!   card they were asked from.
//! * `envelope`: the JSON message (`from`, `to`, `body`).
//! * `links`: linked computers (`links.json`) and the two remote commands run
//!   over ssh: list chats, post one envelope.
//! * `mesh`: chat over the device link (paired computers as links beside ssh): its four methods,
//!   who may use them, and the stamp that names the sender from the mesh.
//! * `store`: inboxes, links, registered chats, the hub's heartbeat.
//! * `receipts`: updates sent back to the sender after a send (seen, picked up, released,
//!   refused, expired), stored per sending chat, posted over the same link as replies.
//! * `roster`: which chats exist (`LocalSession`, `Peer`).
//! * `control`: how the CLI asks the running hub to deliver (files in the state folder).
//! * `hub`: what the hub runs: registration as a Claude peer, heartbeat,
//!   replies routed back over links, control requests, status.
//! * `deliver_claude`, `deliver_codex`: native delivery into a chat here.
//! * `deliver_hook`, `muse`: Muse (and any later hook harness) chats, found in Muse's own index and
//!   reached through the host app plugin's hook.
//! * `install`: puts Chat skill where Claude and Codex load it.
//! * `said`: what a chat's user typed in that chat, read from its transcript (`<cli> chat said`).
//!
//! The agent-facing surface is the CLI (`<cli> chat peers|send|link|status`),
//! built on `all_peers`, `identify` and `send_text`. `Receipt` carries a
//! `ReceiptState`: `Delivered` (the chat has it), `Queued` (the chat's own
//! queue has it), `Sent` (posted, not confirmed), `Held` (stored in the chat's
//! chat inbox, `<cli> chat inbox`; returned only after that write was
//! verified), `Refused`, `Unsupported` (this chat can't be pushed to) and
//! `Unknown` (the outcome could not be established).
//!
//! Chat switch: when Chat is off on a computer (`Store::chat_enabled`),
//! `send_text`, `receive`, `deliver_here` and the hub's control and reply paths
//! return `Refused` (`"Chat is off on <device>"`) and keep no inbox copy.

use deliver_codex::DiscoveryError;
pub use envelope::Attachment;
pub use envelope::Envelope;
pub use envelope::EnvelopeError;
pub use envelope::Sender;
pub use envelope::Target;
pub use rightkit_device_link_types::MemberRole;
pub use roster::LocalSession;
pub use roster::Peer;
pub use roster::RosterEntry;
use serde::Serialize;
use serde_json::json;
use std::time::Duration;
pub use store::Store;

#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    /// Not possible here (for example delivery into Claude on Windows).
    #[error("{0}")]
    Unsupported(String),
    #[error("{}", not_found_text(.0))]
    NotFound(String),
    #[error("{0}")]
    Invalid(String),
    /// A name matches more than one chat. `candidates` is JSON rows: chat, id, machine,
    /// harness, liveness, lastActivityMs, lastActivity.
    #[error("{detail}")]
    Ambiguous {
        detail: String,
        candidates: Vec<serde_json::Value>,
    },
    /// The chat's last activity is older than 6 hours, or its liveness is stale.
    #[error("{0}")]
    Stale(String),
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Delivery(String),
    /// The chat closed or its files are gone.
    #[error("{0}")]
    SessionGone(String),
    /// The chat turned the connection away.
    #[error("{0}")]
    AuthRejected(String),
}

impl From<std::io::Error> for ChatError {
    fn from(error: std::io::Error) -> Self {
        ChatError::Io(error.to_string())
    }
}

impl From<EnvelopeError> for ChatError {
    fn from(error: EnvelopeError) -> Self {
        ChatError::Invalid(error.to_string())
    }
}

/// How a delivery ended, in the words Claude's cross-session messaging uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ReceiptState {
    /// The chat has the message.
    Delivered,
    /// The chat's own queue has it (it shows it at its next turn).
    Queued,
    /// Posted to the chat; receipt not confirmed.
    Sent,
    /// Stored in the chat's chat inbox, not shown yet.
    Held,
    /// The chat's side turned it away (for example too many messages).
    Refused,
    /// The chat can't be pushed to (other protocol, no Codex CLI, Windows).
    Unsupported,
    /// The outcome could not be established; it may or may not have arrived.
    Unknown,
}

impl ReceiptState {
    pub fn as_str(self) -> &'static str {
        match self {
            ReceiptState::Delivered => "delivered",
            ReceiptState::Queued => "queued",
            ReceiptState::Sent => "sent",
            ReceiptState::Held => "held",
            ReceiptState::Refused => "refused",
            ReceiptState::Unsupported => "unsupported",
            ReceiptState::Unknown => "unknown",
        }
    }

    pub fn parse(text: &str) -> Option<ReceiptState> {
        match text {
            "delivered" => Some(ReceiptState::Delivered),
            "queued" => Some(ReceiptState::Queued),
            "sent" => Some(ReceiptState::Sent),
            "held" => Some(ReceiptState::Held),
            "refused" => Some(ReceiptState::Refused),
            "unsupported" => Some(ReceiptState::Unsupported),
            "unknown" => Some(ReceiptState::Unknown),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Receipt {
    pub msg_id: String,
    /// The receiving chat.
    pub session: String,
    pub state: ReceiptState,
    pub detail: String,
}

impl Receipt {
    pub fn with(state: ReceiptState, detail: impl Into<String>) -> Receipt {
        Receipt {
            msg_id: String::new(),
            session: String::new(),
            state,
            detail: detail.into(),
        }
    }

    pub fn delivered(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Delivered, detail)
    }

    pub fn held(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Held, detail)
    }

    pub fn refused(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Refused, detail)
    }

    pub fn queued(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Queued, detail)
    }

    pub fn sent(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Sent, detail)
    }

    pub fn unknown(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Unknown, detail)
    }

    /// The chat can't be pushed to (other protocol, no Codex CLI, Windows). The
    /// delivery path then stores the message in Chat inbox and reports `Held`.
    pub fn unsupported(detail: impl Into<String>) -> Receipt {
        Receipt::with(ReceiptState::Unsupported, detail)
    }
}

/// This computer as Chat knows it: the name chats are shown under.
#[derive(Debug, Clone)]
pub struct Identity {
    pub alias: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SendOutcome {
    pub msg_id: String,
    pub to: Peer,
    /// A `ReceiptState` word, from whichever computer the chat is on.
    pub status: String,
    pub detail: String,
}

/// The chat id and name used outside any chat (a plain terminal).
pub const CLI_CALLER_ID: &str = "cli";

/// How many processes above this command are searched for the chat it runs in.
pub const ANCESTRY_DEPTH: usize = 16;

/// A process above this command: its id and its name in lowercase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ancestor {
    pub pid: u32,
    pub name: String,
}

/// One process in this command's ancestry: what the process table says of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AncestryStep {
    pub pid: u32,
    /// Lowercase image name.
    pub name: String,
    pub parent: Option<u32>,
    /// Start time in seconds since the epoch; 0 when the host would not say.
    pub start: u64,
}

/// This command and the processes above it as the process table shows them, and why the walk
/// stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ancestry {
    pub own: AncestryStep,
    /// Nearest first, at most `ANCESTRY_DEPTH`.
    pub ancestors: Vec<AncestryStep>,
    pub ended: String,
}

pub mod antigravity;

pub mod brand;

pub mod capability;

pub mod claude_inbound;

pub mod codex_hook;

pub mod confirm;

pub mod control;

pub mod deliver_claude;

pub mod deliver_codex;

pub mod deliver_hook;

pub mod envelope;

pub mod harness;

pub mod links;

pub mod mesh;

pub mod muse;

pub mod receipts;

pub mod return_address;

pub mod roster;

pub mod sendlog;

pub mod store;

pub mod tail;

pub mod trace;

mod identity;

pub use identity::*;

mod routing;

pub use routing::*;

mod replies;

pub use replies::*;
