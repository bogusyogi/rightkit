//! The part of `rightkit-remote-gateway` that acts on this computer and the policy it needs:
//! settings and owner settings, the protected store, local approvals, the per-chat unlock, the
//! activity trail, folder confinement, and the files, terminal, process, screen, app, media and
//! clipboard tools. Hosts depend on `rightkit-remote-gateway`, which re-exports all of it.

pub mod approvals;
pub mod apps;
pub mod audit;
mod b64;
pub mod clipboard;
pub mod config;
pub mod confine;
pub mod files;
pub mod files_write;
pub mod foreground;
pub mod media;
pub mod owner_settings;
pub mod procs;
pub mod protected_store;
pub mod screen;
// What is never typed or handed over for the user: rightkit-automation's rules, the one copy.
use rightkit_automation::sensitive;
pub mod settings;
pub mod take_over;
pub mod term;
pub mod unlock;

pub use rightkit_agent_gateway::{Origin, redact};
pub use rightkit_owner_approvals::{Refusal, Result, approval_sig, protected_guard};
pub use unlock::Requester;

/// The chat kinds remote tools can read and name: `<kind>:<id>` with one of these kinds.
pub const CHAT_KINDS: &[&str] = &["claude", "codex", "muse"];

/// The client name the ChatGPT gateway gives every call. The tunnel's key is never a requester
/// identity: the gateway is one local principal, and Activity shows it under this name. The
/// name is a label the caller supplies (the engine takes `client` from its own callers), so a
/// reader that must tell the gateway's calls apart goes by `origin`, never by `client`.
pub const GATEWAY_CLIENT: &str = "chatgpt-gateway";

/// One remote call, as the CLI, the engine or the gateway received it.
#[derive(Clone, Debug, Default)]
pub struct Call {
    /// Who asked: `cli`, `engine`, `chatgpt-gateway`, or a name the caller gave (letters,
    /// digits, `.`, `_`, `-`).
    pub client: String,
    /// The door the call came in by; `Local` unless the gateway made it.
    pub origin: Origin,
    /// The manifest tool name: `files.info`, `files.read`, `files.find`, `files.image`,
    /// `docs.read`, `chat_read`, `chat_peers`, and for structured arguments `files.patch`,
    /// `term.exec`, `chat_send`, `chat_start`, `files.fetch` and the rest of the manifest.
    pub tool: String,
    pub path: Option<String>,
    pub offset: Option<u64>,
    pub limit: Option<u64>,
    pub query: Option<String>,
    pub root: Option<String>,
    pub ext: Vec<String>,
    pub chat: Option<String>,
    pub max_pixel: Option<u64>,
    /// `docs.read`: the pages wanted, `N` or `A-B`.
    pub pages: Option<String>,
    /// `docs.read`: the most characters of text to return.
    pub max_chars: Option<u64>,
    /// Who asks on the local door: an external chat by its session id, or the agent the engine
    /// started. Set by the process that makes the call (`unlock::Requester::from_params` for a
    /// request, `Agent` and `AgentFor` only inside the engine, from its sealed stamp of the task's
    /// submitter), never taken as a claim of being the agent. The
    /// tools that change this computer need an unlocked chat (`unlock`).
    pub requester: Requester,
    /// The process that made the call, as the engine's socket reported it; `None` when the door
    /// cannot tell. The unlock checks it descends from the chat it names (`unlock.rs`).
    pub caller_pid: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::{CHAT_KINDS, Call, Origin};

    #[test]
    fn a_call_is_local_until_the_gateway_says_otherwise() {
        assert!(matches!(Call::default().origin, Origin::Local));
        assert!(CHAT_KINDS.contains(&"claude"));
    }
}
