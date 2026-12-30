//! Delivery into a running Codex or Claude chat through the tool's hooks.
//!
//! One claim-and-print routine serves both tools; they differ only in folder names
//! (`codex-inbox`/`codex-hook-seen`, `claude-inbox`/`claude-hook-seen`) and in the subagent
//! guard. `<cli> chat claude-hook` is run by the host app plugin for Claude Code (UserPromptSubmit,
//! PostToolUse, Stop, and PreToolUse for the permission mode only; the output shapes are the
//! same as Codex's). Nothing delivers into Claude through it unless `Store::claude_hook_delivery`
//! is on (an explicit `claudeHookDelivery` key, or,
//! when the key is absent, a hook run here within 7 days; `deliver_claude::deliver_via` then uses
//! `enqueue_claude`, only for a busy chat whose hook ran recently). If the plugin and the loose hooks
//! both run for one session, the claim is a rename, so only one run gets each message.
//!
//! Any other harness that installs the host app plugin (Muse first, then any name `valid_hook_harness` accepts) runs
//! `<cli> chat hook --harness <name>` from its Claude-format hooks. Its inbox and heartbeat live in
//! `hook-inbox/<name>/<session>` and `hook-seen/<name>/<session>`; the claim, the receipts and the
//! output shapes are the same as the others'. Besides handing messages over, that hook registers the
//! chat with the host app (`store.register_session`, with the harness process as its pid), so the chat is
//! listed and reachable before and between its turns (`deliver_hook`, `roster::add_hook_harness_sessions`).
//!
//! `<cli> chat send` to a Codex chat that is running leaves the text in
//! `<state>/chat/codex-inbox/<thread-id>/<message-id>.txt`. `<cli> chat codex-hook`, which
//! Codex runs for PostToolUse, Stop and UserPromptSubmit (entries merged into
//! `<codex home>/hooks.json` by `<cli> chat install`), claims those files and hands the text
//! to the chat: as added context after a tool call or a prompt, or as the next prompt when
//! a run ends. A message goes persisted (`<id>.txt`), claimed (`claimed/<id>.<secs>.claimed`),
//! emitted (`claimed/<id>.<secs>.sent`, after the output was written; the sender's `seen` receipt
//! is sent then, and `claimed/<id>.pending` says the body is not confirmed yet) and confirmed
//! (a later run finds the message header in the chat's transcript, `confirm_bodies`: the mark goes
//! and the sender gets `picked-up`). A claim never emitted (crash, closed pipe) is
//! given back to the inbox after 120 s, and so is a body still unconfirmed after 120 s when the
//! transcript was read and did not show it (the harness threw the output away), once
//! (`claimed/<id>.resent`); `unconfirmed` lists what still is, for `<cli> chat inbox`. A message
//! is never cut: one over 131,072 bytes is set aside
//! as `.refused` and its sender gets a `refused` receipt. Each run also writes `codex-hook-seen/<session-id>` so the sender knows the
//! hook is installed and trusted, and what the chat was last doing: `<unix seconds> <tag>`,
//! the tag being the hook event name (`PostToolUse`, `UserPromptSubmit`, `Stop`, ...). A Stop
//! run rewrites it once it knows the outcome: `StopContinued` when it handed messages back
//! (the run goes on) and `StopEnded` when it did not (the run ends and the chat is idle).
//! Codex skips a new hook until its owner trusts it (`/hooks`); the host app never writes trust state. The session id
//! Codex reports is taken to be the thread id.

use super::envelope::BodyProof;
use rightkit_child_process::RunOptions;
use rightkit_hooks::HookEvent;
use rightkit_hooks::Reply;
#[cfg(unix)]
use rightkit_hooks::STDIN_CAP;
use rightkit_hooks::Wire;
use serde_json::Value;
#[cfg(unix)]
use serde_json::json;
use std::io::Read;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

/// Harnesses the host app ships a plugin for (and has a history reader and a switch for). Any other name
/// `valid_hook_harness` accepts works the same way once its plugin runs `<cli> chat hook --harness
/// <name>`: it is registered, listed while its process lives, and reached through its hook
/// inbox; it has no history reader, so `read` and `said` say so.
pub const HOOK_HARNESSES: &[&str] = &["muse"];

/// What one hook run hands over at most, counting whole messages; the first message is always
/// taken whole so no accepted message waits forever behind the budget.
pub const TEXT_CAP: usize = 60_000;

/// The largest single message a hook hands over. A message body is at most 65,536 bytes
/// (`envelope`), so anything larger was not accepted through the host app; it is refused with a receipt
/// rather than cut.
pub const MESSAGE_CAP: usize = 131_072;

pub const SIBLING_SLACK_SECS: u64 = 5;

pub const CONTINUED_MARK: &str = "stop.continued";

/// A claim whose output was never confirmed written (crash, closed pipe) is given back to the
/// inbox after this long. A hook run takes seconds, so a longer wait only means the next run.
pub const CLAIM_TIMEOUT_SECS: u64 = 120;

/// How long a hook run may take before it must not hand messages over. Codex and Claude are
/// installed with a 10-second hook timeout (`install.rs`, the plugins' `hooks.json`), and on Windows
/// the plugin's PowerShell launcher spends part of it before this process starts. Output written
/// after the harness gave up is thrown away while the write itself succeeds, so a late run marked
/// its messages handed over and they never arrived (#855). A late run gives them back instead.
pub const EMIT_BUDGET: Duration = Duration::from_secs(6);

pub const MODE_MAX_AGE: Duration = Duration::from_secs(10 * 60);

pub const PRUNE_AFTER: Duration = Duration::from_secs(24 * 3600);

pub const PRUNE_TIME: Duration = Duration::from_secs(1);

pub const PRUNE_EXAMINE: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Codex,
    Claude,
    /// A harness that passes `valid_hook_harness`, which sends Claude's hook JSON.
    Hook(&'static str),
}

impl Tool {
    pub fn wire(self) -> Wire {
        match self {
            Tool::Codex => Wire::Codex,
            Tool::Claude | Tool::Hook(_) => Wire::Claude,
        }
    }

    pub fn inbox_root(self) -> Option<PathBuf> {
        Some(match self {
            Tool::Codex => chat_root()?.join("codex-inbox"),
            Tool::Claude => chat_root()?.join("claude-inbox"),
            Tool::Hook(name) => chat_root()?.join("hook-inbox").join(name),
        })
    }

    pub fn seen_root(self) -> Option<PathBuf> {
        Some(match self {
            Tool::Codex => chat_root()?.join("codex-hook-seen"),
            Tool::Claude => chat_root()?.join("claude-hook-seen"),
            Tool::Hook(name) => chat_root()?.join("hook-seen").join(name),
        })
    }
}

/// What the Codex hook recorded for a message: `Sent` (`claimed/<id>.<secs>.sent`, written only
/// after its output was written; the `seen` receipt follows it), `Refused` (`claimed/<id>.refused`,
/// too large to hand over whole), or `None` (still waiting, claimed in flight, or returned to
/// the inbox after a failed claim). A missing inbox file alone proves nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HookOutcome {
    Sent,
    Refused,
}

/// Heartbeats not written for this long are removed.
pub const SEEN_MAX_AGE: Duration = Duration::from_secs(14 * 24 * 3600);

/// Heartbeat files kept at most, by count (about two weeks at the Mac's rate of new chats). Past
/// it the least recently written go first, so the newest always survive. The folder is bounded
/// by this cap, so every entry is read each write.
pub const SEEN_MAX_FILES: usize = 1000;

/// Heartbeat bytes kept at most (file lengths summed). A heartbeat is a few bytes, so this only
/// bounds a folder that someone else filled; the least recently written go first.
pub const SEEN_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// What a chat's last hook run says about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookActivity {
    /// When the hook last ran for the chat (unix seconds).
    pub seen_secs: u64,
    /// Seconds since then.
    pub age_secs: u64,
    /// The last run was a Stop that handed nothing back: the run ended and the chat is idle.
    /// False for every other event.
    pub ended: bool,
}

/// A message a hook run holds: persisted -> claimed (`claimed/<id>.<secs>.claimed`, the claim time
/// in the name so a crash leaves the age readable) -> emitted (`claimed/<id>.sent`, once the hook's
/// output was written) -> confirmed (the transcript shows its header, `confirm_bodies`).
pub struct Claimed {
    pub id: String,
    pub path: PathBuf,
    pub text: String,
}

/// What `claim` took: messages to hand over, and ids refused for being too large.
pub struct Claims {
    pub held: Vec<Claimed>,
    pub refused: Vec<String>,
}

pub const SCAN_CHUNK: usize = 1024 * 1024;

/// A body the Codex hook emitted that its chat's transcript did not show within
/// `CLAIM_TIMEOUT_SECS` (see `confirm_bodies`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unconfirmed {
    pub id: String,
    /// When the hook claimed (and wrote) it, in unix seconds.
    pub emitted_secs: u64,
    /// The whole text the hook wrote, header first.
    pub text: String,
}

/// Messages a hook run claimed and is about to print: where they were claimed from, and which.
pub struct Emission {
    pub dir: PathBuf,
    pub held: Vec<Claimed>,
}

/// A Stop run's output continues the turn and its heartbeat already says `StopContinued`: where
/// that heartbeat is, so a run that turns out too late can say the turn ended instead.
pub struct StopBeat {
    pub seen: PathBuf,
    pub session: String,
}

/// A message the busy route left in a Codex chat's hook inbox (`park`), still waiting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parked {
    pub thread: String,
    pub id: String,
    /// The sender as its envelope line names it.
    pub sender: String,
}

/// A process as `harness_pid` saw it.
pub struct Seen {
    pub pid: u32,
    pub name: String,
    pub cmd: Vec<String>,
}

mod queue;

pub use queue::*;

mod parking;

pub use parking::*;

#[cfg(test)]
mod harness_tests;

#[cfg(test)]
mod parked_tests;

#[cfg(test)]
mod body_tests;
