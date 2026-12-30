//! Return addresses for threads an app owns (an app's own chat UI, not a harness found on disk).
//!
//! The app registers a thread and gets an address it sends as (`OwnedThread::caller`). A chat that
//! receives such a message answers it with `chat reply <id>` as usual, and the reply lands in that
//! thread's inbox (`OwnedThread::inbox_key`) and nowhere else. A revoked, expired or unknown
//! address is refused with the reason, never matched to another chat. A message id already
//! delivered is not delivered again.

use super::Identity;
use super::envelope::now_ms;
use super::roster::Peer;
use serde::Deserialize;
use serde::Serialize;
use std::time::Duration;

/// The `kind` of an app-owned thread in a peer listing.
pub const KIND: &str = "owned";

/// What every return address starts with; no harness session id does.
pub const PREFIX: &str = "return-";

pub const STATE: &str = "return-addresses.json";

/// How long a revoked or expired address is remembered, so its refusal can say which it was.
pub const DEAD_KEPT_MS: u64 = 30 * 24 * 3600 * 1000;

/// Who sees a thread in `chat peers`. Holding a message from it is enough to reply in any case.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Scope {
    /// Listed to no one.
    #[default]
    Hidden,
    /// Listed to chats on this computer.
    Computer,
    /// Listed to chats here and on linked computers.
    Linked,
    /// Listed to these chat session ids only.
    Chats(Vec<String>),
}

impl Scope {
    /// Whether `viewer` sees the thread: a proven chat's session id, or `None` for a caller that
    /// is no chat here (a terminal, a linked computer asking for the listing).
    pub fn shows(&self, viewer: Option<&str>) -> bool {
        match self {
            Scope::Hidden => false,
            Scope::Computer => viewer.is_some(),
            Scope::Linked => true,
            Scope::Chats(ids) => viewer.is_some_and(|v| ids.iter().any(|id| id == v)),
        }
    }
}

/// What an app registers.
#[derive(Debug, Clone)]
pub struct Registration<'a> {
    /// The owning app, a short fixed word.
    pub app: &'a str,
    /// The app's own id for the thread.
    pub session_id: &'a str,
    /// The thread's title, shown as the sender's name.
    pub name: &'a str,
    pub scope: Scope,
    /// How long the address lives; `None` until revoked.
    pub ttl: Option<Duration>,
}

/// Why an address takes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("no such return address here; nothing was delivered")]
    Unknown,
    #[error("that return address was revoked by its app; nothing was delivered")]
    Revoked,
    #[error("that return address has expired; nothing was delivered")]
    Expired,
}

pub fn peer(me: &Identity, address: &str, name: &str) -> Peer {
    Peer {
        id: address.to_string(),
        session: address.to_string(),
        name: name.to_string(),
        display: format!("{name} on {}", me.alias),
        device: me.alias.clone(),
        device_alias: me.alias.clone(),
        local: true,
        kind: KIND.to_string(),
        cwd: String::new(),
        status: String::new(),
        updated_ms: Some(now_ms()),
        liveness: "live".to_string(),
        last_seen_ms: None,
        wake: String::new(),
        account: String::new(),
        capability: None,
        former: Vec::new(),
    }
}
