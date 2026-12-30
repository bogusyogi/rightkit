//! What the host app hub runs for Chat: a heartbeat, a rescan of this
//! computer's chats, replies routed back to linked computers, and the CLI's
//! control requests.
//!
//! Why the hub posts into Claude on behalf of the CLI: a Claude chat accepts a
//! peer message only when the posting process descends from a registered
//! session (one with files in `~/.claude/sessions`). A `<cli>` started by sshd
//! descends from nothing, so its posts are dropped without a word. The hub
//! therefore registers itself there (`<pid>.json` plus a key file, named like
//! Claude's own, entrypoint `pulse-hub`) and the CLI hands local deliveries to
//! it through `control` when it runs. On Windows the chat also checks the auth
//! token, so the CLI can post directly; the hub is registered there too
//! (`pidDomain` windows, its own reply pipe as `messagingSocketPath`) so chats
//! list it and can answer it. On a computer with no host app (the Linux server) the same
//! functions are run by `headless`, started from `<cli> chat bridge-serve`.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

/// `start` has run in this process: it is the hub (the engine, or the headless host), and its scan
/// lane keeps the snapshot. Never cleared by `stop`, so a request finishing after Chat went off
/// still reads the snapshot rather than sweep on its own thread.
pub static HUB_PROCESS: AtomicBool = AtomicBool::new(false);

/// Whether this process is the hub (`HUB_PROCESS`): its lookups use the scan lane's snapshot.
pub fn is_hub_process() -> bool {
    HUB_PROCESS.load(Ordering::Acquire)
}
