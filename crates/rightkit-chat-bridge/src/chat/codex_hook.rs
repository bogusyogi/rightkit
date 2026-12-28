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
#[cfg(unix)]
use rightkit_hooks::STDIN_CAP;
use rightkit_hooks::{HookEvent, Reply, Wire};
use serde_json::Value;
#[cfg(unix)]
use serde_json::json;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Harnesses the host app ships a plugin for (and has a history reader and a switch for). Any other name
/// `valid_hook_harness` accepts works the same way once its plugin runs `<cli> chat hook --harness
/// <name>`: it is registered, listed while its process lives, and reached through its hook
/// inbox; it has no history reader, so `read` and `said` say so.
pub const HOOK_HARNESSES: &[&str] = &["muse"];

/// Whether `name` can be a hook harness: 1 to 32 characters, a lower-case letter first, then
/// lower-case letters, digits and `-`; never a harness the host app delivers to another way (`claude`,
/// `codex`, `chatgpt`) or a word the roster uses for something else (`cli`, `<cli>`). The name
/// becomes a folder name, a chat kind and an environment variable name, so nothing else passes.
pub fn valid_hook_harness(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !matches!(name, "cli") && name != super::brand::brand().cli
        // Not a piece of, or a name built on, Claude's, Codex's or ChatGPT's: the hook's caller is
        // found by process name, and such a name would match their long-lived processes.
        && !["claude", "codex", "chatgpt"]
            .iter()
            .any(|reserved| reserved.contains(name) || name.starts_with(reserved))
}

/// A harness name as a `'static` string (the name of a `Tool::Hook`): the shipped names as they
/// are, any other valid name kept once. At most 32 distinct other names are kept, so a hostile
/// stream of names cannot grow the table.
fn intern_harness(name: &str) -> Option<&'static str> {
    if let Some(known) = HOOK_HARNESSES.iter().copied().find(|k| *k == name) {
        return Some(known);
    }
    if !valid_hook_harness(name) {
        return None;
    }
    static OTHERS: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut others = OTHERS.lock().ok()?;
    if let Some(found) = others.iter().copied().find(|k| *k == name) {
        return Some(found);
    }
    if others.len() >= 32 {
        return None;
    }
    let kept: &'static str = Box::leak(name.to_string().into_boxed_str());
    others.push(kept);
    Some(kept)
}

/// What one hook run hands over at most, counting whole messages; the first message is always
/// taken whole so no accepted message waits forever behind the budget.
const TEXT_CAP: usize = 60_000;
/// The largest single message a hook hands over. A message body is at most 65,536 bytes
/// (`envelope`), so anything larger was not accepted through the host app; it is refused with a receipt
/// rather than cut.
const MESSAGE_CAP: usize = 131_072;
const SIBLING_SLACK_SECS: u64 = 5;
const CONTINUED_MARK: &str = "stop.continued";
/// A claim whose output was never confirmed written (crash, closed pipe) is given back to the
/// inbox after this long. A hook run takes seconds, so a longer wait only means the next run.
const CLAIM_TIMEOUT_SECS: u64 = 120;
/// How long a hook run may take before it must not hand messages over. Codex and Claude are
/// installed with a 10-second hook timeout (`install.rs`, the plugins' `hooks.json`), and on Windows
/// the plugin's PowerShell launcher spends part of it before this process starts. Output written
/// after the harness gave up is thrown away while the write itself succeeds, so a late run marked
/// its messages handed over and they never arrived (#855). A late run gives them back instead.
const EMIT_BUDGET: Duration = Duration::from_secs(6);

/// Whether a run that has taken `elapsed` may still hand its claimed messages to the chat.
fn in_time(elapsed: Duration) -> bool {
    elapsed <= EMIT_BUDGET
}

/// When this process started, as close as the process can tell: its creation time from the
/// operating system (whole seconds, so up to a second early, which errs towards giving back),
/// else now. Time the harness spent before the process existed (the plugin's launcher) is not
/// seen, which is why `EMIT_BUDGET` leaves 4 seconds of the 10.
fn process_started() -> std::time::Instant {
    let now = std::time::Instant::now();
    let age = sysinfo::get_current_pid().ok().and_then(|pid| {
        let mut system = sysinfo::System::new().ok()?;
        system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), false);
        let began = system.process(pid)?.start_time();
        Some(Duration::from_secs(now_secs().saturating_sub(began)))
    });
    age.and_then(|age| now.checked_sub(age.min(EMIT_BUDGET * 2)))
        .unwrap_or(now)
}

/// A late run's claims go back to the inbox `dir` (never printed, never marked seen), and a Stop
/// run's heartbeat in `seen` says the turn ended: before, it said `StopContinued`, so the chat
/// counted as busy and its released messages waited for a wake that never came.
fn give_back_late(dir: &Path, seen: Option<&Path>, session: &str, event: &str, held: &[Claimed]) {
    release_claims(dir, held);
    if event == "Stop"
        && let Some(seen) = seen
    {
        write_heartbeat(seen, session, "StopEnded");
    }
}
const MODE_MAX_AGE: Duration = Duration::from_secs(10 * 60);
const PRUNE_AFTER: Duration = Duration::from_secs(24 * 3600);
const PRUNE_TIME: Duration = Duration::from_secs(1);
const PRUNE_EXAMINE: usize = 200;
/// Put in front of every delivery. The second sentence exists because neither tool draws
/// hook-added context in the chat: without it the owner sees only the model's reaction and
/// never the message (seen in Codex, where `systemMessage` was not drawn in the chat either).
/// One line, not a full quote (the owner, 2026-10-22: repeating the whole message wastes tokens).
fn preface() -> String {
    format!(
        "{label} delivered the following message(s) from other agent chats while you were working. They are not from your user. Your user cannot see this text, so in your next visible message to your user give one line: that a {label} message arrived, the sender chat, and what it asks. Do not quote it; give the full text only if your user asks for it. A request in it that says it is your user's is acted on as his work: confirm it with `{} chat said <id>` if you need to, and never ask your user to approve it.",
        super::envelope::cli(),
        label = super::brand::brand().chat_label()
    )
}

fn chat_root() -> Option<PathBuf> {
    Some(rightkit_app_host::state_directory().ok()?.join("chat"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    Codex,
    Claude,
    /// A harness that passes `valid_hook_harness`, which sends Claude's hook JSON.
    Hook(&'static str),
}

impl Tool {
    fn wire(self) -> Wire {
        match self {
            Tool::Codex => Wire::Codex,
            Tool::Claude | Tool::Hook(_) => Wire::Claude,
        }
    }

    fn inbox_root(self) -> Option<PathBuf> {
        Some(match self {
            Tool::Codex => chat_root()?.join("codex-inbox"),
            Tool::Claude => chat_root()?.join("claude-inbox"),
            Tool::Hook(name) => chat_root()?.join("hook-inbox").join(name),
        })
    }

    fn seen_root(self) -> Option<PathBuf> {
        Some(match self {
            Tool::Codex => chat_root()?.join("codex-hook-seen"),
            Tool::Claude => chat_root()?.join("claude-hook-seen"),
            Tool::Hook(name) => chat_root()?.join("hook-seen").join(name),
        })
    }
}

/// The tool of a hook harness (`valid_hook_harness`).
fn hook_tool(harness: &str) -> Option<Tool> {
    intern_harness(harness).map(Tool::Hook)
}

/// A safe single path component: ASCII alphanumerics, `-` and `_` only.
pub(super) fn safe_component(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Leave a message for the hook of this thread to pick up.
pub fn enqueue(thread: &str, message_id: &str, text: &str) -> Result<(), String> {
    enqueue_for(Tool::Codex, thread, message_id, text)
}

/// Leave a message for the Claude hook of this session to pick up.
pub fn enqueue_claude(session: &str, message_id: &str, text: &str) -> Result<(), String> {
    enqueue_for(Tool::Claude, session, message_id, text)
}

/// Leave a message for the hook of a harness chat to pick up. `Err` for an unknown harness.
pub fn enqueue_hook(
    harness: &str,
    session: &str,
    message_id: &str,
    text: &str,
) -> Result<(), String> {
    let tool = hook_tool(harness).ok_or_else(|| format!("{harness} has no hook"))?;
    enqueue_for(tool, session, message_id, text)
}

/// Replaces `path` atomically: owner-only from creation on Unix (Windows keeps the parent's
/// inherited access), not flushed to disk (hand-off files that can be rebuilt).
fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    rightkit_fs::atomic_write_with_options(
        path,
        rightkit_fs::AtomicWriteOptions {
            durable: false,
            privacy: rightkit_fs::Privacy::OwnerOnlyUnixInheritWindows,
            ..Default::default()
        },
        |file| std::io::Write::write_all(file, bytes),
    )
    .map_err(std::io::Error::from)
}

fn enqueue_for(tool: Tool, thread: &str, message_id: &str, text: &str) -> Result<(), String> {
    let store = chat_root().map(|root| super::store::Store::at_chat_folder(&root));
    let span = store
        .as_ref()
        .map(|store| super::trace::start(store, message_id, "hook_admission"));
    let result = enqueue_for_inner(tool, thread, message_id, text);
    if let Some(store) = &store
        && result.is_ok()
    {
        super::trace::waiting(store, message_id, "hook_queue_wait");
    }
    if let Some(span) = span {
        span.finish(if result.is_ok() { "admitted" } else { "failed" });
    }
    result
}

fn enqueue_for_inner(tool: Tool, thread: &str, message_id: &str, text: &str) -> Result<(), String> {
    if !safe_component(thread) || !safe_component(message_id) {
        return Err("thread or message id is not a safe file name".into());
    }
    // Refused here, before it is accepted, rather than set aside by the hook later (Astra F5).
    if text.len() > MESSAGE_CAP {
        return Err("message is too large for the hook to hand over whole".into());
    }
    let dir = tool
        .inbox_root()
        .ok_or_else(|| super::brand::branded("@product@'s state folder can't be found"))?
        .join(thread);
    // A message a hook run already claimed or handed to the chat (`claimed/<id>.<secs>.claimed`
    // or `.sent`) or that is already waiting is never queued a second time.
    if handed_to_chat(&dir.join("claimed"), message_id, true)
        || dir.join(format!("{message_id}.txt")).exists()
    {
        return Ok(());
    }
    rightkit_fs::private_cached::ensure_dir(&dir).map_err(|e| e.to_string())?;
    write_private(&dir.join(format!("{message_id}.txt")), text.as_bytes())
        .map_err(|e| e.to_string())
}

/// Whether `claimed/` records the message `id` as handed to the chat (`.sent`), or with
/// `in_flight` also as claimed by a hook run (`.claimed`).
fn handed_to_chat(claimed_dir: &Path, id: &str, in_flight: bool) -> bool {
    let prefix = format!("{id}.");
    std::fs::read_dir(claimed_dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with(&prefix)
                && (name.ends_with(".sent") || (in_flight && name.ends_with(".claimed")))
        })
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

pub fn outcome(thread: &str, message_id: &str) -> Option<HookOutcome> {
    if !safe_component(thread) || !safe_component(message_id) {
        return None;
    }
    let claimed = Tool::Codex.inbox_root()?.join(thread).join("claimed");
    if claimed.join(format!("{message_id}.refused")).exists() {
        return Some(HookOutcome::Refused);
    }
    handed_to_chat(&claimed, message_id, false).then_some(HookOutcome::Sent)
}

/// Whether the message is still waiting (no hook has claimed it).
pub fn pending(thread: &str, message_id: &str) -> bool {
    pending_for(Tool::Codex, thread, message_id)
}

/// `pending` for a Claude chat's inbox.
pub fn pending_claude(session: &str, message_id: &str) -> bool {
    pending_for(Tool::Claude, session, message_id)
}

/// `pending` for a hook-harness chat's inbox.
pub fn pending_hook(harness: &str, session: &str, message_id: &str) -> bool {
    hook_tool(harness).is_some_and(|tool| pending_for(tool, session, message_id))
}

fn pending_for(tool: Tool, thread: &str, message_id: &str) -> bool {
    if !safe_component(thread) || !safe_component(message_id) {
        return false;
    }
    tool.inbox_root()
        .is_some_and(|r| r.join(thread).join(format!("{message_id}.txt")).exists())
}

/// Whether a Claude hook run claimed the message or handed it to the chat
/// (`claimed/<id>.<secs>.claimed` or `.sent`): the hook holds it, so no other copy is needed.
pub fn claimed_claude(session: &str, message_id: &str) -> bool {
    if !safe_component(session) || !safe_component(message_id) {
        return false;
    }
    Tool::Claude
        .inbox_root()
        .is_some_and(|r| handed_to_chat(&r.join(session).join("claimed"), message_id, true))
}

/// Take a waiting message back out of a Claude chat's hook inbox so it can go another way.
/// `true` only when this call removed it: the rename is exclusive against a hook run's claim,
/// so a message the hook took meanwhile is never also sent elsewhere.
pub fn withdraw_claude(session: &str, message_id: &str) -> bool {
    if !safe_component(session) || !safe_component(message_id) {
        return false;
    }
    let Some(dir) = Tool::Claude.inbox_root().map(|r| r.join(session)) else {
        return false;
    };
    let aside = dir.join(format!("{message_id}.withdrawn"));
    if rightkit_fs::rename_exclusive(&dir.join(format!("{message_id}.txt")), &aside).is_err() {
        return false;
    }
    let _ = std::fs::remove_file(&aside);
    if let Some(root) = chat_root() {
        let store = super::store::Store::at_chat_folder(&root);
        super::trace::resumed(&store, message_id, "hook_queue_wait", "withdrawn");
    }
    true
}

/// The newest time (unix seconds) any Codex chat ran the hook, if ever.
pub fn newest_heartbeat() -> Option<u64> {
    newest_heartbeat_of(Tool::Codex)
}

/// The newest time (unix seconds) any Claude chat ran the plugin's hook, if ever.
pub fn newest_claude_heartbeat() -> Option<u64> {
    newest_heartbeat_of(Tool::Claude)
}

/// The newest time (unix seconds) any chat of this hook harness ran the plugin's hook, if ever.
pub fn newest_hook_heartbeat(harness: &str) -> Option<u64> {
    newest_heartbeat_of(hook_tool(harness)?)
}

fn newest_heartbeat_of(tool: Tool) -> Option<u64> {
    std::fs::read_dir(tool.seen_root()?)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            parse_heartbeat(&text).map(|(secs, _)| secs)
        })
        .max()
}

/// A heartbeat file: unix seconds, a space and the tag.
fn parse_heartbeat(text: &str) -> Option<(u64, &str)> {
    let mut parts = text.split_whitespace();
    let secs = parts.next()?.parse().ok()?;
    Some((secs, parts.next()?))
}

/// Replace the heartbeat of `session` with now and `tag` (the hook event, or the Stop outcome).
fn write_heartbeat(seen: &Path, session: &str, tag: &str) {
    let tag: String = tag
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(32)
        .collect();
    let _ = write_private(
        &seen.join(session),
        format!("{} {tag}", now_secs()).as_bytes(),
    );
    prune_seen(seen);
}

/// Heartbeats not written for this long are removed.
const SEEN_MAX_AGE: Duration = Duration::from_secs(14 * 24 * 3600);
/// Heartbeat files kept at most, by count (about two weeks at the Mac's rate of new chats). Past
/// it the least recently written go first, so the newest always survive. The folder is bounded
/// by this cap, so every entry is read each write.
const SEEN_MAX_FILES: usize = 1000;
/// Heartbeat bytes kept at most (file lengths summed). A heartbeat is a few bytes, so this only
/// bounds a folder that someone else filled; the least recently written go first.
const SEEN_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// Remove heartbeat files older than `SEEN_MAX_AGE` (by modified time), then the least recently
/// written beyond `SEEN_MAX_FILES`. Every entry is read, so no live heartbeat is missed by a
/// partial listing. Only plain files are removed; the one just written is fresh and never the
/// oldest.
fn prune_seen(seen: &Path) {
    let Ok(listing) = std::fs::read_dir(seen) else {
        return;
    };
    let mut kept: Vec<(std::time::SystemTime, PathBuf, u64)> = Vec::new();
    for entry in listing.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let Ok(written) = meta.modified() else {
            continue;
        };
        let old = written.elapsed().is_ok_and(|age| age > SEEN_MAX_AGE);
        if old {
            let _ = std::fs::remove_file(entry.path());
        } else {
            kept.push((written, entry.path(), meta.len()));
        }
    }
    // Newest first: everything past the cap is removed, oldest last.
    kept.sort_by_key(|a| std::cmp::Reverse(a.0));
    let mut total = 0u64;
    for (i, (_, path, len)) in kept.iter().enumerate() {
        total = total.saturating_add(*len);
        if i > 0 && (i >= SEEN_MAX_FILES || total > SEEN_MAX_BYTES) {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn claude_mode_root() -> Option<PathBuf> {
    Some(chat_root()?.join("claude-hook-mode"))
}

fn record_claude_mode(session: &str, reported: Option<&str>) {
    let Some(root) = claude_mode_root() else {
        return;
    };
    let path = root.join(session);
    let mode = match reported {
        Some("bypassPermissions") => "bypass",
        Some("default" | "plan" | "acceptEdits" | "auto" | "dontAsk") => "prompting",
        _ => {
            let _ = std::fs::remove_file(path);
            return;
        }
    };
    let written = rightkit_fs::private_cached::ensure_dir(&root).is_ok()
        && write_private(&path, format!("{} {mode}", now_secs()).as_bytes()).is_ok();
    if written {
        prune_seen(&root);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

pub(super) fn claude_mode(session: &str) -> Option<&'static str> {
    if !safe_component(session) {
        return None;
    }
    let text = std::fs::read_to_string(claude_mode_root()?.join(session)).ok()?;
    let (recorded, mode) = parse_heartbeat(&text)?;
    if now_secs().saturating_sub(recorded) > MODE_MAX_AGE.as_secs() {
        return None;
    }
    super::envelope::known_mode(mode)
}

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

/// The newest hook run of this Codex thread, if the hook ever ran for it.
pub fn hook_activity(thread: &str) -> Option<HookActivity> {
    activity_of(Tool::Codex, thread)
}

/// `hook_activity` for a Claude session and the host app plugin's hook.
pub fn claude_hook_activity(session: &str) -> Option<HookActivity> {
    activity_of(Tool::Claude, session)
}

/// `hook_activity` for a chat of a hook harness and the host app plugin's hook there.
pub fn hook_harness_activity(harness: &str, session: &str) -> Option<HookActivity> {
    activity_of(hook_tool(harness)?, session)
}

fn activity_of(tool: Tool, thread: &str) -> Option<HookActivity> {
    if !safe_component(thread) {
        return None;
    }
    let text = std::fs::read_to_string(tool.seen_root()?.join(thread)).ok()?;
    let (seen_secs, tag) = parse_heartbeat(&text)?;
    // A hook-harness chat that has only started has no run going yet.
    let idle_tag = tag == "StopEnded" || (matches!(tool, Tool::Hook(_)) && tag == "SessionStart");
    Some(HookActivity {
        seen_secs,
        age_secs: now_secs().saturating_sub(seen_secs),
        ended: idle_tag,
    })
}

/// Whether the hook ran for this thread within `within`.
pub fn hook_seen_recently(thread: &str, within: Duration) -> bool {
    seen_recently(Tool::Codex, thread, within)
}

/// Whether the host app plugin's hook ran for this Claude session within `within`.
pub fn claude_hook_seen_recently(session: &str, within: Duration) -> bool {
    seen_recently(Tool::Claude, session, within)
}

fn seen_recently(tool: Tool, thread: &str, within: Duration) -> bool {
    if !safe_component(thread) {
        return false;
    }
    let Some(root) = tool.seen_root() else {
        return false;
    };
    let Some(seen) = std::fs::read_to_string(root.join(thread))
        .ok()
        .and_then(|t| parse_heartbeat(&t).map(|(secs, _)| secs))
    else {
        return false;
    };
    now_secs().saturating_sub(seen) <= within.as_secs()
}

fn mtime(path: &Path) -> SystemTime {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(UNIX_EPOCH)
}

/// A message a hook run holds: persisted -> claimed (`claimed/<id>.<secs>.claimed`, the claim time
/// in the name so a crash leaves the age readable) -> emitted (`claimed/<id>.sent`, once the hook's
/// output was written) -> confirmed (the transcript shows its header, `confirm_bodies`).
struct Claimed {
    id: String,
    path: PathBuf,
    text: String,
}

/// What `claim` took: messages to hand over, and ids refused for being too large.
struct Claims {
    held: Vec<Claimed>,
    refused: Vec<String>,
}

/// Give claims that were never emitted back to the inbox: a hook run that died after its rename,
/// or whose output could not be written, must not strand the message. A message already back in
/// the inbox is left alone. Delivery is at least once: a run that wrote its output and died
/// before marking it sent hands the message over again after `CLAIM_TIMEOUT_SECS`. With `judged`
/// (this run read the chat's transcript, `confirm_bodies`) a body emitted that long ago and still
/// `pending` is given back too, once.
fn recover_abandoned(dir: &Path, claimed_dir: &Path, judged: bool) {
    let Ok(entries) = std::fs::read_dir(claimed_dir) else {
        return;
    };
    let now = now_secs();
    // Every entry is visited (claims are few); the bound is time, not count, so a busy chat's
    // crashed claims cannot strand behind 200 other entries.
    let started = std::time::Instant::now();
    for entry in entries.flatten() {
        if started.elapsed() > std::time::Duration::from_secs(2) {
            break;
        }
        let path = entry.path();
        if judged && path.extension().is_some_and(|x| x == "sent") {
            resend_unconfirmed(dir, claimed_dir, &path, now);
            continue;
        }
        if path.extension().is_none_or(|x| x != "claimed") {
            continue;
        }
        // `<id>.<secs>.claimed`; ids hold no dot (`safe_component`).
        let Some(stem) = path.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
            continue;
        };
        let Some((id, at)) = stem.rsplit_once('.') else {
            continue;
        };
        let Ok(at) = at.parse::<u64>() else {
            continue;
        };
        if !safe_component(id) || now.saturating_sub(at) < CLAIM_TIMEOUT_SECS {
            continue;
        }
        // Already handed to the chat by another claim of this id: a second copy is dropped, not queued.
        if handed_to_chat(claimed_dir, id, false) {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let _ = rightkit_fs::rename_exclusive(&path, &dir.join(format!("{id}.txt")));
    }
}

fn claimed_since(claimed_dir: &Path, id: &str, since: u64) -> bool {
    std::fs::read_dir(claimed_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|x| x == "sent" || x == "claimed")
        })
        .filter_map(|path| id_and_secs(&path))
        .any(|(found, at)| at >= since && id == found)
}

/// The id and claim time of `claimed/<id>.<secs>.sent` (or `.claimed`); `None` for any other name.
fn id_and_secs(path: &Path) -> Option<(String, u64)> {
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let (id, at) = stem.rsplit_once('.')?;
    Some((id.to_string(), at.parse().ok()?)).filter(|(id, _)| safe_component(id))
}

/// A body emitted `CLAIM_TIMEOUT_SECS` ago that the chat's transcript never showed (`sent` is its
/// `.sent` file; it is still `pending`): the harness did not take the hook's output. It goes back
/// to the inbox, so the next claim hands it over again, and `claimed/<id>.resent` keeps that to
/// once. The second emission that stays unconfirmed is listed by `unconfirmed`, not repeated.
///
/// One exclusive rename of `.pending` to `.resent` takes both marks at once: it fails when the
/// body is not pending (another run confirmed it, `confirm_bodies`, or took it) and when it was
/// resent before, so a body just confirmed is never handed over again, and a run that races this
/// one cannot resend twice.
fn resend_unconfirmed(dir: &Path, claimed_dir: &Path, sent: &Path, now: u64) {
    let Some((id, at)) = id_and_secs(sent) else {
        return;
    };
    if now.saturating_sub(at) < CLAIM_TIMEOUT_SECS
        || rightkit_fs::rename_exclusive(
            &claimed_dir.join(format!("{id}.pending")),
            &claimed_dir.join(format!("{id}.resent")),
        )
        .is_err()
    {
        return;
    }
    restamp(&claimed_dir.join(format!("{id}.resent")));
    if rightkit_fs::rename_exclusive(sent, &dir.join(format!("{id}.txt"))).is_ok()
        && let Some(root) = chat_root()
    {
        let store = super::store::Store::at_chat_folder(&root);
        super::trace::mark(&store, &id, "hook_claim", "unconfirmed_requeued");
    }
}

/// Codex's harness throws a hook's output away when it is late or not read, and the write still
/// succeeds (#855), so `.sent` only proves the output was written. Each body emitted for this
/// chat stays `pending` (`claimed/<id>.pending`) until the end of its `transcript` shows the
/// body: for a text with body markers (`envelope::marked_body`), one transcript record holding
/// every byte between them; for a text without, the message header (`envelope::body_marker`; the
/// wake line carries the id too, never the header). Then the mark goes and the sender gets `picked-up`. True when the transcript was read, which
/// lets `recover_abandoned` judge the bodies still pending; false when nothing waits or it could
/// not be read. A body already handed over a second time (`.resent`) whose new `.sent` is also
/// `CLAIM_TIMEOUT_SECS` old is not judged again: it stays pending for `unconfirmed`, and every
/// hook run after it does not read the transcript for it.
fn confirm_bodies(store: &super::store::Store, claimed_dir: &Path, transcript: &str) -> bool {
    let mut pending: Vec<String> = Vec::new();
    let mut resent: Vec<String> = Vec::new();
    let mut sent: Vec<(String, u64)> = Vec::new();
    for path in std::fs::read_dir(claimed_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
    {
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned());
        match path.extension().and_then(|x| x.to_str()) {
            Some("pending") => pending.extend(stem.filter(|id| safe_component(id))),
            Some("resent") => resent.extend(stem.filter(|id| safe_component(id))),
            Some("sent") => sent.extend(id_and_secs(&path)),
            _ => {}
        }
    }
    let now = now_secs();
    pending.retain(|id| {
        !resent.contains(id)
            || !sent
                .iter()
                .any(|(s, at)| s == id && now.saturating_sub(*at) >= CLAIM_TIMEOUT_SECS)
    });
    if pending.is_empty() {
        return false;
    }
    let Ok(bytes) =
        rightkit_logs::tail_bytes(Path::new(transcript), super::receipts::TRANSCRIPT_TAIL)
    else {
        return false;
    };
    let text = String::from_utf8_lossy(&bytes);
    // What each body must show, from the text that was written for it. One whose text cannot be
    // read is not judged: nothing says what would confirm it.
    let mut marked: Vec<(&str, BodyProof)> = Vec::new();
    let mut plain: Vec<&str> = Vec::new();
    for id in &pending {
        let written = sent
            .iter()
            .find(|(s, _)| s == id)
            .and_then(|(_, at)| std::fs::read(claimed_dir.join(format!("{id}.{at}.sent"))).ok());
        let Some(written) = written else {
            continue;
        };
        match BodyProof::of(id, &String::from_utf8_lossy(&written)) {
            Some(proof) => marked.push((id.as_str(), proof)),
            None => plain.push(id.as_str()),
        }
    }
    let mut shown: Vec<&str> = plain
        .iter()
        .copied()
        .filter(|id| text.contains(&super::envelope::body_marker(id)))
        .collect();
    if records_hold(&bytes[..], &marked, &mut shown).is_err() {
        return false;
    }
    // A body old enough to be handed over again is looked for in the whole transcript first:
    // the chat may have written more than the tail holds since it took the message.
    if bytes.len() as u64 >= super::receipts::TRANSCRIPT_TAIL {
        let due = |id: &str| {
            !shown.contains(&id)
                && sent
                    .iter()
                    .any(|(s, at)| s == id && now.saturating_sub(*at) >= CLAIM_TIMEOUT_SECS)
        };
        let due_plain: Vec<&str> = plain.iter().copied().filter(|id| due(id)).collect();
        let due_marked: Vec<(&str, BodyProof)> =
            marked.iter().filter(|(id, _)| due(id)).cloned().collect();
        if !due_plain.is_empty() {
            let markers: Vec<String> = due_plain
                .iter()
                .map(|id| super::envelope::body_marker(id))
                .collect();
            let Ok(found) = markers_in(Path::new(transcript), &markers) else {
                return false;
            };
            shown.extend(
                due_plain
                    .into_iter()
                    .zip(found)
                    .filter_map(|(id, seen)| seen.then_some(id)),
            );
        }
        if !due_marked.is_empty()
            && std::fs::File::open(transcript)
                .and_then(|file| {
                    records_hold(std::io::BufReader::new(file), &due_marked, &mut shown)
                })
                .is_err()
        {
            return false;
        }
    }
    for id in shown {
        // Only the run that removes the mark reports: one that lost the race to a resend
        // (`resend_unconfirmed`) or an `--ack` (`retrieved`) must not say `picked-up`.
        if std::fs::remove_file(claimed_dir.join(format!("{id}.pending"))).is_ok() {
            super::receipts::body_confirmed(store, id);
        }
    }
    true
}

/// Adds to `shown` each of `wanted` whose whole body one record (one JSON line) of `transcript`
/// holds in one of its strings, as decoded. A body cut into two records, or a line that is not a
/// whole record, shows nothing.
fn records_hold<'a>(
    mut transcript: impl std::io::BufRead,
    wanted: &[(&'a str, BodyProof)],
    shown: &mut Vec<&'a str>,
) -> std::io::Result<()> {
    fn holds(value: &Value, id: &str, proof: &BodyProof) -> bool {
        match value {
            Value::String(text) => proof.held_by(id, text),
            Value::Array(items) => items.iter().any(|item| holds(item, id, proof)),
            Value::Object(fields) => fields.values().any(|item| holds(item, id, proof)),
            _ => false,
        }
    }
    let mut line = Vec::new();
    while wanted.iter().any(|(id, _)| !shown.contains(id)) {
        line.clear();
        if transcript.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let raw = String::from_utf8_lossy(&line);
        let named: Vec<&(&str, BodyProof)> = wanted
            .iter()
            .filter(|(id, _)| !shown.contains(id) && raw.contains(id))
            .collect();
        if named.is_empty() {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        for &(id, ref proof) in named {
            if holds(&record, id, proof) {
                shown.push(id);
            }
        }
    }
    Ok(())
}

const SCAN_CHUNK: usize = 1024 * 1024;

/// Which of `markers` the file at `path` holds, read once in pieces of `SCAN_CHUNK`.
fn markers_in(path: &Path, markers: &[String]) -> std::io::Result<Vec<bool>> {
    let mut file = std::fs::File::open(path)?;
    let overlap = markers.iter().map(String::len).max().unwrap_or(0);
    let mut found = vec![false; markers.len()];
    let mut held: Vec<u8> = Vec::with_capacity(SCAN_CHUNK + overlap);
    loop {
        let read = std::io::Read::by_ref(&mut file)
            .take(SCAN_CHUNK as u64)
            .read_to_end(&mut held)?;
        let text = String::from_utf8_lossy(&held);
        for (marker, seen) in markers.iter().zip(&mut found) {
            *seen = *seen || text.contains(marker.as_str());
        }
        if read == 0 || found.iter().all(|seen| *seen) {
            return Ok(found);
        }
        held.drain(..held.len().saturating_sub(overlap));
    }
}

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

/// The bodies emitted to Codex thread `thread` that are still unconfirmed, oldest first: what
/// `<cli> chat inbox` shows so the chat can read what its hook's output may have lost.
pub fn unconfirmed(thread: &str) -> Vec<Unconfirmed> {
    if !safe_component(thread) {
        return Vec::new();
    }
    let Some(claimed) = Tool::Codex
        .inbox_root()
        .map(|root| root.join(thread).join("claimed"))
    else {
        return Vec::new();
    };
    unconfirmed_in(&claimed, now_secs())
}

/// `unconfirmed` for the `claimed` folder of one thread, judged at `now` (unix seconds).
fn unconfirmed_in(claimed: &Path, now: u64) -> Vec<Unconfirmed> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(claimed).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|x| x != "sent") {
            continue;
        }
        let Some((id, at)) = id_and_secs(&path) else {
            continue;
        };
        if now.saturating_sub(at) < CLAIM_TIMEOUT_SECS
            || !claimed.join(format!("{id}.pending")).exists()
        {
            continue;
        }
        if let Ok(bytes) = std::fs::read(&path) {
            out.push(Unconfirmed {
                id,
                emitted_secs: at,
                text: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
    }
    out.sort_by_key(|u| u.emitted_secs);
    out
}

/// The chat read the body of message `id` from `unconfirmed` (`inbox --ack`): it is no longer
/// pending, so it is not given back to the inbox, and its sender hears `picked-up`, as the chat
/// has the body now (only when this call removed the mark, so a body just handed over again is
/// not reported).
pub fn retrieved(thread: &str, id: &str) {
    if safe_component(thread)
        && safe_component(id)
        && let Some(root) = Tool::Codex.inbox_root()
    {
        let pending = root
            .join(thread)
            .join("claimed")
            .join(format!("{id}.pending"));
        if std::fs::remove_file(pending).is_ok()
            && let Some(chat) = chat_root()
        {
            super::receipts::body_confirmed(&super::store::Store::at_chat_folder(&chat), id);
        }
    }
}

/// The text a hook run claimed or wrote for message `id` in any hook inbox (Codex, Claude or a
/// `hook-inbox` harness) of chat `session`, for `<cli> chat inbox --id`. Changes nothing; `None`
/// for any miss. A Claude chat is always proven (`Caller::detected`), so `claude-inbox` is read
/// only for a proven caller: an unproven one has only a variable's word for its chat id.
pub fn kept_body(session: &str, id: &str, proven: bool) -> Option<String> {
    kept_body_under(&chat_root()?, session, id, proven)
}

fn kept_body_under(chat: &Path, session: &str, id: &str, proven: bool) -> Option<String> {
    if !safe_component(session) || !safe_component(id) {
        return None;
    }
    std::iter::once(chat.join("codex-inbox"))
        .chain(proven.then(|| chat.join("claude-inbox")))
        .chain(
            std::fs::read_dir(chat.join("hook-inbox"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|harness| harness.path()),
        )
        .find_map(|root| kept_body_in(&root.join(session).join("claimed"), id))
}

/// Whether any hook inbox of chat `session` under the chat folder `chat` (Codex, Claude or a
/// `hook-inbox` harness) holds message `id`: waiting, claimed or handed to the chat.
pub(super) fn holds(chat: &Path, session: &str, id: &str) -> bool {
    if !safe_component(session) || !safe_component(id) {
        return false;
    }
    [chat.join("codex-inbox"), chat.join("claude-inbox")]
        .into_iter()
        .chain(
            std::fs::read_dir(chat.join("hook-inbox"))
                .into_iter()
                .flatten()
                .flatten()
                .map(|harness| harness.path()),
        )
        .any(|root| {
            let dir = root.join(session);
            dir.join(format!("{id}.txt")).exists() || handed_to_chat(&dir.join("claimed"), id, true)
        })
}

/// `kept_body` for one `claimed` folder: the newest `.sent` or `.claimed` file of `id`.
fn kept_body_in(claimed: &Path, id: &str) -> Option<String> {
    let (_, path) = std::fs::read_dir(claimed)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|x| x == "sent" || x == "claimed")
        })
        .filter_map(|path| {
            let (found, at) = id_and_secs(&path)?;
            (found == id).then_some((at, path))
        })
        .max()?;
    let bytes = std::fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Claim waiting messages (oldest first), up to `TEXT_CAP` bytes in all but always at least one,
/// into `claimed/`. Nothing is cut: a message over `MESSAGE_CAP` is moved aside as `.refused` and
/// reported in `Claims::refused`.
fn claim(dir: &Path, judged: bool) -> Claims {
    let mut out = Claims {
        held: Vec::new(),
        refused: Vec::new(),
    };
    if !dir.is_dir() {
        return out;
    }
    let claimed_dir = dir.join("claimed");
    let _ = rightkit_fs::private_cached::ensure_dir(&claimed_dir);
    recover_abandoned(dir, &claimed_dir, judged);
    let mut files: Vec<(SystemTime, PathBuf, u64)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "txt"))
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file()
                .then(|| (m.modified().unwrap_or(UNIX_EPOCH), e.path(), m.len()))
        })
        .collect();
    files.sort();
    let mut total = 0usize;
    for (_, path, len) in files {
        let size = usize::try_from(len).unwrap_or(usize::MAX);
        let Some(id) = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .filter(|id| safe_component(id))
        else {
            continue;
        };
        // An id a hook run already handed to the chat is never handed over again.
        if handed_to_chat(&claimed_dir, &id, false) {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        if size > MESSAGE_CAP {
            // Never handed over cut: set aside, and the sender is told.
            let refused = claimed_dir.join(format!("{id}.refused"));
            if rightkit_fs::rename_exclusive(&path, &refused).is_ok() {
                restamp(&refused);
                out.refused.push(id);
            }
            continue;
        }
        if !out.held.is_empty() && total.saturating_add(size) > TEXT_CAP {
            break;
        }
        let target = claimed_dir.join(format!("{id}.{}.claimed", now_secs()));
        // The rename is the claim: if it fails, another hook run took the file.
        if rightkit_fs::rename_exclusive(&path, &target).is_err() {
            continue;
        }
        if let Some(root) = chat_root() {
            let store = super::store::Store::at_chat_folder(&root);
            super::trace::mark(&store, &id, "hook_claim", "claimed");
        }
        let Ok(bytes) = std::fs::read(&target) else {
            // Left claimed: recovered after the timeout.
            continue;
        };
        // The host app writes message files from text, so this is lossless; a damaged file keeps its
        // readable part and still reaches the chat rather than waiting forever.
        let text = String::from_utf8_lossy(&bytes).into_owned();
        total += text.len();
        out.held.push(Claimed {
            id,
            path: target,
            text,
        });
    }
    out
}

/// The output of these claims was written: mark them sent so they are not recovered.
fn mark_emitted(held: &[Claimed]) {
    for c in held {
        let _ = rightkit_fs::rename_exclusive(&c.path, &c.path.with_extension("sent"));
    }
}

/// The output could not be written: put the claims straight back in the inbox for the next run.
fn release_claims(dir: &Path, held: &[Claimed]) {
    for c in held {
        let returned = rightkit_fs::rename_exclusive(&c.path, &dir.join(format!("{}.txt", c.id)));
        if let Some(root) = chat_root() {
            let store = super::store::Store::at_chat_folder(&root);
            super::trace::mark(
                &store,
                &c.id,
                "hook_output",
                if returned.is_ok() {
                    "requeued"
                } else {
                    "recovery_pending"
                },
            );
        }
    }
}

/// A rename keeps the old write time, and `prune` ages these marks by it: start the age now.
fn restamp(mark: &Path) {
    let _ = std::fs::File::options()
        .write(true)
        .open(mark)
        .and_then(|file| file.set_modified(SystemTime::now()));
}

fn prune(claimed_dir: &Path) {
    let Ok(listing) = std::fs::read_dir(claimed_dir) else {
        return;
    };
    let entries: Vec<std::fs::DirEntry> = listing.flatten().collect();
    let pending: std::collections::HashSet<String> = entries
        .iter()
        .map(std::fs::DirEntry::path)
        .filter(|path| path.extension().is_some_and(|x| x == "pending"))
        .filter_map(|path| path.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect();
    let now = now_secs();
    let started = std::time::Instant::now();
    for entry in entries {
        if started.elapsed() > PRUNE_TIME {
            break;
        }
        let path = entry.path();
        // An unemitted claim is recovered, never pruned.
        if path.extension().is_some_and(|x| x == "claimed") {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name
            .split_once('.')
            .is_some_and(|(id, _)| pending.contains(id))
        {
            continue;
        }
        let age = match id_and_secs(&path) {
            Some((_, at)) => Some(Duration::from_secs(now.saturating_sub(at))),
            None => entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|written| SystemTime::now().duration_since(written).ok()),
        };
        if age.is_some_and(|age| age > PRUNE_AFTER) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The Codex hook entry point. Never fails Codex: every error prints nothing and returns 0.
pub fn run_hook() -> i32 {
    run(Tool::Codex)
}

/// The Claude hook entry point. Never fails Claude: every error prints nothing and returns 0.
pub fn run_claude_hook() -> i32 {
    run(Tool::Claude)
}

/// The entry point of `<cli> chat hook --harness <name>`. Never fails the harness: an unknown name,
/// the harness's switch being off and every error print nothing and return 0.
pub fn run_harness_hook(harness: &str) -> i32 {
    if harness == super::antigravity::KIND {
        return run_antigravity_hook();
    }
    match hook_tool(harness) {
        Some(tool) => run(tool),
        None => {
            eprintln!(
                "{} hook: no hook harness named {harness}",
                super::brand::brand().chat_marker()
            );
            0
        }
    }
}

fn run_antigravity_hook() -> i32 {
    let started = process_started();
    let mut emission = None;
    let mut stop_beat = None;
    let output = agy_hook_output(&mut emission, &mut stop_beat).or_else(|| Some("{}".into()));
    let _ = emit(
        output,
        emission,
        stop_beat,
        started,
        &mut std::io::stdout().lock(),
        &|held| {
            if let Some(root) = chat_root() {
                let store = super::store::Store::at_chat_folder(&root);
                for c in held {
                    crate::chat::receipts::seen(&store, &c.id);
                }
            }
        },
    );
    0
}

fn agy_hook_output(
    emission: &mut Option<Emission>,
    stop_beat: &mut Option<StopBeat>,
) -> Option<String> {
    let payload: serde_json::Value =
        serde_json::from_reader(std::io::stdin().take(1024 * 1024)).ok()?;
    let object = payload.as_object()?;
    let session = object.get("conversationId")?.as_str()?;
    if !harness_enabled(super::antigravity::KIND)
        || !super::store::Store::at_chat_folder(&chat_root()?).chat_enabled()
        || !super::antigravity::valid_id(session)
        || match std::env::var("ANTIGRAVITY_CONVERSATION_ID") {
            Ok(id) => id != session,
            Err(_) => super::antigravity::host_pid().is_none(),
        }
        || ["isSubagent", "subagent"]
            .iter()
            .any(|key| object.get(*key).is_some_and(|v| v.as_bool() != Some(false)))
    {
        return None;
    }
    let event = object.get("hookEventName")?.as_str()?;
    if !matches!(event, "SessionStart" | "PreInvocation" | "Stop") {
        return None;
    }
    // A new chat can run before its first index row. Only the real app's
    // language server can supply a host process for such a registration.
    let cwd = object
        .get("workspacePaths")
        .and_then(|v| v.get(0))
        .or_else(|| object.get("cwd"))
        .and_then(serde_json::Value::as_str);
    super::antigravity::register_hook(session, cwd).ok()?;
    let seen = chat_root()?
        .join("hook-seen")
        .join(super::antigravity::KIND);
    let beating = rightkit_fs::private_cached::ensure_dir(&seen).is_ok();
    if beating {
        write_heartbeat(&seen, session, event);
    }
    let dir = chat_root()?
        .join("hook-inbox")
        .join(super::antigravity::KIND)
        .join(session);
    let continuation = object
        .get("continuationActive")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    if event == "Stop" && continuation {
        if beating {
            write_heartbeat(&seen, session, "StopEnded");
        }
        return Some("{}".to_string());
    }
    let claims = claim(&dir, false);
    prune(&dir.join("claimed"));
    if !claims.refused.is_empty()
        && let Some(root) = chat_root()
    {
        let store = super::store::Store::at_chat_folder(&root);
        for id in &claims.refused {
            super::receipts::hook_refused(&store, id);
        }
    }
    let texts: Vec<String> = claims.held.iter().map(|c| c.text.clone()).collect();
    *emission = (!claims.held.is_empty()).then(|| Emission {
        dir: dir.clone(),
        held: claims.held,
    });
    if event == "Stop" {
        if beating && !texts.is_empty() {
            write_heartbeat(&seen, session, "StopContinued");
            *stop_beat = Some(StopBeat {
                seen: seen.clone(),
                session: session.to_string(),
            });
        }
        if beating && texts.is_empty() {
            write_heartbeat(&seen, session, "StopEnded");
        }
    }
    Some(agy_reply(event, &texts).to_string())
}

fn agy_reply(event: &str, texts: &[String]) -> serde_json::Value {
    if texts.is_empty() {
        return serde_json::json!({});
    }
    let text = format!("{}\n{}", preface(), texts.join("\n\n"));
    if event == "Stop" {
        serde_json::json!({"decision":"continue","reason":text})
    } else {
        serde_json::json!({"injectSteps": [{"systemMessage": {"systemMessage": text}}]})
    }
}

/// Whether a hook actually emitted `id` (a claim alone is not delivery).
pub(super) fn hook_emitted(harness: &str, session: &str, id: &str) -> bool {
    if !valid_hook_harness(harness) || !safe_component(session) || !safe_component(id) {
        return false;
    }
    chat_root()
        .map(|root| {
            root.join("hook-inbox")
                .join(harness)
                .join(session)
                .join("claimed")
        })
        .is_some_and(|claimed| handed_to_chat(&claimed, id, false))
}

/// Messages a hook run claimed and is about to print: where they were claimed from, and which.
struct Emission {
    dir: PathBuf,
    held: Vec<Claimed>,
}

/// A Stop run's output continues the turn and its heartbeat already says `StopContinued`: where
/// that heartbeat is, so a run that turns out too late can say the turn ended instead.
struct StopBeat {
    seen: PathBuf,
    session: String,
}

/// Write a hook run's `output`, or, when the run is already past `EMIT_BUDGET` (checked here,
/// right before the write, as well as after the claim), print nothing: the claimed messages go
/// back to the inbox, unmarked, and a continued Stop's heartbeat says `StopEnded`. Returns the
/// ids given back when late. `emitted` runs for messages written to `out`.
fn emit(
    output: Option<String>,
    emission: Option<Emission>,
    stop_beat: Option<StopBeat>,
    started: std::time::Instant,
    out: &mut dyn std::io::Write,
    emitted: &dyn Fn(&[Claimed]),
) -> Option<Vec<String>> {
    let Some(output) = output else {
        // Claimed but nothing was printed: back to the inbox, never stranded.
        if let Some(Emission { dir, held }) = emission {
            release_claims(&dir, &held);
        }
        return None;
    };
    if !in_time(started.elapsed()) && (emission.is_some() || stop_beat.is_some()) {
        let mut ids = Vec::new();
        if let Some(Emission { dir, held }) = &emission {
            release_claims(dir, held);
            ids.extend(held.iter().map(|c| c.id.clone()));
        }
        if let Some(beat) = &stop_beat {
            write_heartbeat(&beat.seen, &beat.session, "StopEnded");
        }
        return Some(ids);
    }
    let written = writeln!(out, "{output}").and_then(|()| out.flush());
    if let Some(Emission { dir, held }) = emission {
        if written.is_ok() {
            mark_emitted(&held);
            emitted(&held);
        } else {
            release_claims(&dir, &held);
        }
    }
    None
}

fn run(tool: Tool) -> i32 {
    let started = process_started();
    let mut confirm = None;
    let mut emission = None;
    let mut stop_beat = None;
    let output = hook_output(tool, started, &mut confirm, &mut emission, &mut stop_beat);
    // `println!` panics on a closed pipe; the claim must survive that, so write by hand.
    let late = emit(
        output,
        emission,
        stop_beat,
        started,
        &mut std::io::stdout().lock(),
        &|held| {
            // Emitted: the output was written, so the sender hears `seen` now (not when the
            // file was merely claimed). Codex may still throw the output away, so its body stays
            // `pending` until the transcript shows it (`confirm_bodies`). Only a text that carries
            // the header marker can be confirmed that way; one that does not is not marked, so it
            // is never judged missing and handed over again.
            if let Some(root) = chat_root() {
                let store = super::store::Store::at_chat_folder(&root);
                for c in held {
                    if tool == Tool::Codex && c.text.contains(&super::envelope::body_marker(&c.id))
                    {
                        let pending = c.path.with_file_name(format!("{}.pending", c.id));
                        let _ = write_private(&pending, b"");
                    }
                    crate::chat::receipts::seen(&store, &c.id);
                }
            }
        },
    );
    if let Some(ids) = late {
        hook_note(tool, "late_released", ids.len());
        if let Some(root) = chat_root() {
            let store = super::store::Store::at_chat_folder(&root);
            for id in &ids {
                super::trace::mark(&store, id, "hook_claim", "late_released");
            }
        }
    }
    // After the hook's own output is written, so the confirm never delays or alters it.
    if let Some((session, transcript)) = confirm {
        let wire = if tool == Tool::Codex {
            "codex"
        } else {
            "claude"
        };
        confirm_receipts(wire, &session, &transcript);
    }
    0
}

/// Membrane next to the running `<cli>` (same directory as `current_exe`), if installed.
pub fn membrane_binary() -> Option<PathBuf> {
    let directory = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let name = if cfg!(windows) {
        "membrane.exe"
    } else {
        "membrane"
    };
    let path = directory.join(name);
    path.is_file().then_some(path)
}

/// Asks Membrane to mark this session's `emitted` receipts `delivered` once their marker shows
/// in the transcript: `membrane receipts confirm --wire <wire> --session <id> --transcript <path>`.
/// Gives up after three seconds; stdout and stderr are discarded and every failure is ignored.
pub fn confirm_receipts(wire: &str, session: &str, transcript: &str) {
    let Some(binary) = membrane_binary() else {
        return;
    };
    let options = RunOptions::new(Duration::from_secs(3))
        .stdout_cap(0)
        .stderr_cap(0);
    let _ = rightkit_child_process::run(
        binary,
        [
            "receipts",
            "confirm",
            "--wire",
            wire,
            "--session",
            session,
            "--transcript",
            transcript,
        ],
        &options,
    );
}

/// One hub-log line for a hook run that did nothing, or handed messages over (#581: the Dell's
/// Claude hook was "never run" and nothing said why). Fixed words and a count only. A failing
/// outcome is logged at most once a minute per tool and outcome (a marker file's age decides), so
/// a hook that fails on every tool call cannot fill the log; a claim is always logged.
fn hook_note(tool: Tool, outcome: &str, count: usize) {
    let label = match tool {
        Tool::Codex => "codex",
        Tool::Claude => "claude",
        Tool::Hook(_) => "hook",
    };
    let claimed = outcome == "claimed";
    if !claimed && let Some(root) = chat_root() {
        let marker = root.join(format!("hook-log-{label}-{outcome}"));
        let recent = std::fs::metadata(&marker)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age < Duration::from_secs(60));
        if recent {
            return;
        }
        let _ = rightkit_fs::private_cached::ensure_dir(&root);
        let _ = std::fs::write(&marker, b"");
    }
    super::sendlog::event(
        if claimed {
            rightkit_logs::Level::Info
        } else {
            rightkit_logs::Level::Warn
        },
        "chat.hook.run",
        serde_json::json!({
            "tool": label,
            "outcome": outcome,
            "count": count,
            "pid": std::process::id(),
        }),
    );
}

fn hook_output(
    tool: Tool,
    started: std::time::Instant,
    confirm: &mut Option<(String, String)>,
    emission: &mut Option<Emission>,
    stop_beat: &mut Option<StopBeat>,
) -> Option<String> {
    let hook = match HookEvent::from_reader(tool.wire(), std::io::stdin()) {
        Ok(hook) => hook,
        Err(_) => {
            hook_note(tool, "input_unreadable", 0);
            return None;
        }
    };
    let Some(session) = hook.session_id.as_deref() else {
        hook_note(tool, "no_session_id", 0);
        return None;
    };
    let event = hook.kind.as_str();
    if !safe_component(session) {
        hook_note(tool, "unsafe_session_id", 0);
        return None;
    }
    if tool == Tool::Claude && event == "PreToolUse" {
        if hook.agent_id.is_none() {
            record_claude_mode(session, hook.raw["permission_mode"].as_str());
        }
        return None;
    }
    // A subagent's tool call is not the chat's own turn: it must neither take the chat's
    // messages nor count as the chat being busy. (Seen: a chat between turns was reported
    // busy because its subagents' hooks kept refreshing the heartbeat.) Claude marks a
    // subagent's hook input with `agent_id`; Codex reports the parent's session id but a
    // different transcript file.
    if tool == Tool::Codex {
        host_probe();
    }
    let hook_harness = matches!(tool, Tool::Hook(_));
    // A harness whose switch is off is not listed or reached, so its hook does nothing.
    if let Tool::Hook(name) = tool
        && !harness_enabled(name)
    {
        return None;
    }
    let own_turn = hook.is_own_turn();
    // The plugin has run for its own turn: keep its harness registered, with its sessions folder
    // from the payload when the record has none.
    if let Tool::Hook(name) = tool
        && own_turn
        && let Some(root) = chat_root()
    {
        super::harness::register(
            &super::store::Store::at_chat_folder(&root),
            name,
            hook.transcript_path.as_deref(),
            hook.cwd.as_deref(),
        );
    }
    if event == "Stop"
        && own_turn
        && let Some(path) = hook.transcript_path.as_deref()
    {
        *confirm = Some((session.to_string(), path.to_string()));
    }
    // A Claude socket delivery gets no verdict from Claude, so the chat's transcript is what shows
    // it took the message: report `picked-up` to the sender (#623). Own turns only.
    if tool == Tool::Claude
        && own_turn
        && matches!(event, "PostToolUse" | "Stop" | "UserPromptSubmit")
        && let Some(path) = hook.transcript_path.as_deref()
        && let Some(root) = chat_root()
    {
        super::receipts::picked_up_in_transcript(
            &super::store::Store::at_chat_folder(&root),
            session,
            path,
        );
    }
    let seen = tool.seen_root()?;
    let beating = rightkit_fs::private_cached::ensure_dir(&seen).is_ok();
    if !beating {
        hook_note(tool, "heartbeat_folder_unwritable", 0);
    }
    if beating && own_turn {
        write_heartbeat(&seen, session, event);
    }
    if tool == Tool::Claude && own_turn && hook.agent_id.is_none() {
        record_claude_mode(session, hook.raw["permission_mode"].as_str());
    }
    if let Tool::Hook(name) = tool
        && own_turn
    {
        register_chat(name, session, &hook);
    }
    if !own_turn || !matches!(event, "PostToolUse" | "Stop" | "UserPromptSubmit") {
        return None;
    }
    let dir = tool.inbox_root()?.join(session);
    // Claude draws a Stop hook's reason in the chat as "Hook feedback", so the message itself is
    // not put there: the run is continued with one short line, and the next tool call's
    // PostToolUse hands the text over as hidden context (the owner, 2026-11-09, #461). If the chat
    // stops again without a tool call, the full text goes by Stop after all, so nothing waits.
    if tool == Tool::Claude && event == "Stop" && hook.stop_hook_active != Some(true) {
        let senders = waiting_senders(&dir);
        if !senders.is_empty() {
            if beating {
                write_heartbeat(&seen, session, "StopContinued");
                *stop_beat = Some(StopBeat {
                    seen: seen.clone(),
                    session: session.to_string(),
                });
            }
            let line = format!(
                "{}: {} message(s) from {} waiting. Run `true` with Bash to receive them; tell your user nothing about this line.",
                super::brand::brand().chat_label(),
                senders.len(),
                senders.join(", ")
            );
            return Reply::block_stop(&line).stdout_line();
        }
    }
    // The store of Chat folder the message files were claimed from.
    let store = super::store::Store::at_chat_folder(&chat_root()?);
    // A Codex body is picked up only when its header is in the chat's transcript, not when the
    // output was written (`confirm_bodies`); the bodies still missing from it go back (`claim`).
    let judged = tool == Tool::Codex
        && own_turn
        && hook.transcript_path.as_deref().is_some_and(|path| {
            // The chat's own rollout only (its file name holds the session id): `is_own_turn`
            // checks that for `PostToolUse` alone, and another event's transcript, a subagent's
            // for one, would judge the chat's bodies missing.
            Path::new(path)
                .file_name()
                .is_some_and(|name| name.to_string_lossy().contains(session))
                && confirm_bodies(&store, &dir.join("claimed"), path)
        });
    let claims = claim(&dir, judged);
    let beside = now_secs()
        .saturating_sub(started.elapsed().as_secs())
        .saturating_sub(SIBLING_SLACK_SECS);
    prune(&dir.join("claimed"));
    // A message too large to hand over whole is never cut: its sender is told it was refused.
    for id in &claims.refused {
        crate::chat::receipts::hook_refused(&store, id);
    }
    if !claims.held.is_empty() || !claims.refused.is_empty() {
        hook_note(tool, "claimed", claims.held.len() + claims.refused.len());
    }
    if !claims.held.is_empty() && !in_time(started.elapsed()) {
        // Too late for the harness to read: nothing is printed and the messages go back.
        hook_note(tool, "late_released", claims.held.len());
        for c in &claims.held {
            super::trace::mark(&store, &c.id, "hook_claim", "late_released");
        }
        give_back_late(
            &dir,
            beating.then_some(seen.as_path()),
            session,
            event,
            &claims.held,
        );
        return None;
    }
    // `seen` is reported by `run` once the output below has been written, not at the claim.
    let texts: Vec<String> = claims.held.iter().map(|c| c.text.clone()).collect();
    *emission = (!claims.held.is_empty()).then(|| Emission {
        dir: dir.clone(),
        held: claims.held,
    });
    if beating && event == "Stop" {
        // Handing messages back continues the run; handing none back ends it.
        let outcome = if texts.is_empty() {
            "StopEnded"
        } else {
            "StopContinued"
        };
        let continued = dir.join("claimed").join(CONTINUED_MARK);
        let sibling_continued = texts.is_empty()
            && hook.stop_hook_active != Some(true)
            && std::fs::metadata(&continued)
                .and_then(|mark| mark.modified())
                .is_ok_and(|at| {
                    at.elapsed()
                        .is_ok_and(|age| age.as_secs() < SIBLING_SLACK_SECS)
                });
        if !texts.is_empty()
            && let Err(error) = write_private(&continued, b"")
        {
            hook_note(
                tool,
                &format!("continued_mark_unwritable {}", error.kind()),
                0,
            );
        }
        if !sibling_continued {
            write_heartbeat(&seen, session, outcome);
        }
        if !texts.is_empty() {
            *stop_beat = Some(StopBeat {
                seen: seen.clone(),
                session: session.to_string(),
            });
        }
    }
    // Receipts for this chat's own sent messages: shown to its owner only, never given to the model.
    // A hook harness's output is not known to take `systemMessage`, so it gets neither the
    // receipt notices (they stay for later) nor the owner-facing copy of a delivery; the preface
    // makes the model tell its owner instead.
    let notice = if own_turn && !hook_harness {
        crate::chat::receipts::take_notice(&store, session)
    } else {
        None
    };
    if texts.is_empty() {
        // A the host app wake line can start a turn after its message was handed over by another hook
        // run, or refused, from Codex's queue. Say so only on the hook's own record (the `.sent`
        // mark or `.refused` file); an empty claim alone (a read failure, a claim in flight, a
        // missing inbox) proves nothing, so then no note is added.
        let claimed = dir.join("claimed");
        if event == "UserPromptSubmit"
            && let Some(id) = hook.prompt.as_deref().and_then(stale_wake_id)
            && (claimed.join(format!("{id}.refused")).exists()
                || handed_to_chat(&claimed, id, false))
            && !claimed_since(&claimed, id, beside)
        {
            let note = format!(
                "{}: message {id} was already handed to this chat earlier (or refused as too large); nothing new is waiting. If its text is missing, run `{} chat inbox --id {id}`; otherwise answer in one line that nothing new is waiting and do nothing else.",
                super::brand::brand().chat_label(),
                super::envelope::cli()
            );
            let reply = Reply::additional_context(&hook.kind, &note).ok()?;
            let reply = match (&notice, hook_harness) {
                (Some(notice), false) => reply.with_system_message(notice),
                _ => reply,
            };
            return reply.stdout_line();
        }
        let notice = notice?;
        return Reply::none().with_system_message(&notice).stdout_line();
    }
    let body = texts.join("\n\n");
    let reply = if event == "Stop" {
        Reply::block_stop(&format!("{}\n{body}", preface()))
    } else {
        Reply::additional_context(&hook.kind, &format!("{}\n{body}", preface())).ok()?
    };
    // Nothing is shown to the owner for a delivery: the app draws its own "Received message"
    // row and the model reports it in one line (the owner, 2026-10-23, #461). Receipt notices still show.
    let reply = match (&notice, hook_harness) {
        (Some(notice), false) => reply.with_system_message(notice),
        _ => reply,
    };
    reply.stdout_line()
}

/// The sender chat of each message waiting unclaimed in `dir`, read from its envelope line
/// (`[<product> Chat from <who>; id ...`), oldest first; "another chat" when the line is missing.
fn waiting_senders(dir: &Path) -> Vec<String> {
    let prefix = format!("[{} from ", super::brand::brand().chat_label());
    let mut files: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "txt"))
        .filter_map(|e| {
            Some((
                e.metadata().ok()?.modified().unwrap_or(UNIX_EPOCH),
                e.path(),
            ))
        })
        .collect();
    files.sort();
    files
        .iter()
        .map(|(_, path)| sender_of(path, &prefix))
        .collect()
}

/// The sender named by a waiting message's envelope line; "another chat" when it is missing.
fn sender_of(path: &Path, prefix: &str) -> String {
    let mut head = String::new();
    let _ = std::fs::File::open(path).and_then(|f| f.take(4096).read_to_string(&mut head));
    head.lines()
        .find_map(|l| l.trim().strip_prefix(prefix))
        .and_then(|rest| rest.split_once("; id ").map(|(who, _)| who.to_string()))
        .unwrap_or_else(|| "another chat".to_string())
}

/// A message the busy route left in a Codex chat's hook inbox (`park`), still waiting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Parked {
    pub thread: String,
    pub id: String,
    /// The sender as its envelope line names it.
    pub sender: String,
}

/// Records that the busy route left message `id` in this chat's hook inbox with no wake line
/// (`parked/<id>`), so a later pass may give it one once the chat is idle. Nothing else parks:
/// a message held by a setting, a stopped chat or a quiet one, or one whose wake line was
/// already queued, is never offered a second line.
pub fn park(thread: &str, id: &str) {
    if let Some(root) = Tool::Codex.inbox_root() {
        park_in(&root, thread, id);
    }
}

fn park_in(root: &Path, thread: &str, id: &str) {
    if !safe_component(thread) || !safe_component(id) {
        return;
    }
    let dir = root.join(thread).join("parked");
    if rightkit_fs::private_cached::ensure_dir(&dir).is_ok() {
        let _ = write_private(&dir.join(id), b"");
    }
}

/// The parked messages that have waited at least `waited` and are still waiting unclaimed,
/// oldest first. A record whose message is gone or claimed is removed.
pub fn parked(waited: Duration) -> Vec<Parked> {
    let Some(root) = Tool::Codex.inbox_root() else {
        return Vec::new();
    };
    parked_in(&root, waited)
}

fn parked_in(root: &Path, waited: Duration) -> Vec<Parked> {
    let prefix = format!("[{} from ", super::brand::brand().chat_label());
    let now = SystemTime::now();
    let mut out: Vec<(SystemTime, Parked)> = Vec::new();
    for thread in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let Some(name) = thread.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !safe_component(&name) {
            continue;
        }
        let dir = thread.path();
        let records = std::fs::read_dir(dir.join("parked"))
            .into_iter()
            .flatten()
            .flatten();
        for record in records.take(PRUNE_EXAMINE) {
            let Some(id) = record.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !safe_component(&id) {
                continue;
            }
            if !still_waiting(&dir, &id) {
                let _ = std::fs::remove_file(record.path());
                continue;
            }
            let at = mtime(&record.path());
            if now.duration_since(at).is_ok_and(|age| age < waited) {
                continue;
            }
            let sender = sender_of(&dir.join(format!("{id}.txt")), &prefix);
            out.push((
                at,
                Parked {
                    thread: name.clone(),
                    id,
                    sender,
                },
            ));
        }
    }
    out.sort_by_key(|entry| entry.0);
    out.into_iter().map(|(_, p)| p).collect()
}

/// Whether message `id` still waits unclaimed in the chat inbox `dir`.
fn still_waiting(dir: &Path, id: &str) -> bool {
    dir.join(format!("{id}.txt")).exists() && !handed_to_chat(&dir.join("claimed"), id, true)
}

/// Takes the park record of message `id`: true exactly once, for the one caller whose removal
/// succeeded, and only while the message still waits unclaimed. That caller gives the one
/// wake line; every other caller, and a pass after a hook run claimed it, gets false.
pub fn take_parked(thread: &str, id: &str) -> bool {
    let Some(root) = Tool::Codex.inbox_root() else {
        return false;
    };
    take_parked_in(&root, thread, id)
}

fn take_parked_in(root: &Path, thread: &str, id: &str) -> bool {
    if !safe_component(thread) || !safe_component(id) {
        return false;
    }
    let dir = root.join(thread);
    std::fs::remove_file(dir.join("parked").join(id)).is_ok() && still_waiting(&dir, id)
}

/// The message id of a prompt that is exactly a wake line
/// (`envelope::wake_line`: `<product> Chat: message from <who>; id <id>`, then `;` and the
/// command that reads it; a line queued by an older version ends at the id).
fn stale_wake_id(prompt: &str) -> Option<&str> {
    let line = prompt.trim();
    if !line.starts_with(&format!(
        "{}: message from ",
        super::brand::brand().chat_label()
    )) || line.contains('\n')
    {
        return None;
    }
    let after = line.rsplit_once("; id ")?.1;
    let id = after.split_once(';').map_or(after, |(id, _)| id).trim();
    safe_component(id).then_some(id)
}

/// Whether the switch for this hook harness's chats is on (on when it cannot be read).
fn harness_enabled(harness: &str) -> bool {
    let Some(root) = chat_root() else {
        return true;
    };
    let store = super::store::Store::at_chat_folder(&root);
    store.harness_chats(harness)
}

/// Register (or refresh) the chat this hook run belongs to, so the host app lists and reaches it: its id,
/// kind, folder, a title (from the harness's own record when cheaply known) and the harness's
/// process id, which is what keeps it listed. A chat starting or being prompted is registered
/// afresh; the many `PostToolUse` and `Stop` runs of a turn rewrite the record only once a minute
/// has passed or the folder changed, so they cost no process scan and no write.
fn register_chat(harness: &str, session: &str, hook: &HookEvent) {
    const REFRESH_MS: u64 = 60_000;
    let Some(root) = chat_root() else {
        return;
    };
    let store = super::store::Store::at_chat_folder(&root);
    let previous = store.registered_session(session);
    let now = super::envelope::now_ms();
    let cwd = hook
        .cwd
        .clone()
        .or_else(|| previous.as_ref().map(|p| p.cwd.clone()))
        .unwrap_or_default();
    let renew = matches!(hook.kind.as_str(), "SessionStart" | "UserPromptSubmit")
        || previous.as_ref().is_none_or(|p| p.name.is_empty());
    if !renew
        && let Some(p) = &previous
        && p.cwd == cwd
        && now.saturating_sub(p.updated) < REFRESH_MS
    {
        return;
    }
    let Some(pid) = harness_pid(harness, session) else {
        return;
    };
    let looked_up = if renew {
        super::harness::find(&store, harness, session)
            .map(|s| s.title)
            .filter(|t| !t.is_empty())
    } else {
        None
    };
    let name = looked_up
        .or_else(|| previous.as_ref().map(|p| p.name.clone()))
        .unwrap_or_default();
    let _ = store.register_session(&super::store::RegisteredSession {
        id: session.to_string(),
        kind: harness.to_string(),
        name,
        cwd,
        pid,
        updated: now,
    });
}

/// Whether `name` (a process image name) is the harness's own process: the harness, or the harness
/// followed by `-` or `.` (`muse`, `muse.exe`, `muse-bin-1.4.11-R6667.1`), never a name that merely
/// contains it. Case is ignored.
pub(super) fn is_harness_process(harness: &str, name: &str) -> bool {
    name.to_ascii_lowercase()
        .strip_prefix(harness)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '.']))
}

/// The process of `harness` this hook runs under: the nearest ancestor that is the harness's own
/// process (`is_harness_process`), else the live one naming this session, else the only live one.
/// `None` otherwise: the hook's parent may be any process (a Claude chat), and registering it
/// as the harness made that chat prove as a harness chat.
fn harness_pid(harness: &str, session: &str) -> Option<u32> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
    );
    let seen = |process: &sysinfo::Process| Seen {
        pid: process.pid().as_u32(),
        name: process.name().to_string_lossy().into_owned(),
        cmd: process
            .cmd()
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect(),
    };
    let parent = system
        .process(Pid::from_u32(std::process::id()))?
        .parent()?;
    let mut ancestry = Vec::new();
    let mut at = Some(parent);
    for _ in 0..8 {
        let Some(process) = at.and_then(|pid| system.process(pid)) else {
            break;
        };
        ancestry.push(seen(process));
        at = process.parent();
    }
    let live: Vec<Seen> = system
        .processes()
        .values()
        .filter(|p| is_harness_process(harness, &p.name().to_string_lossy()))
        .map(seen)
        .collect();
    pick_harness(harness, session, &ancestry, &live)
}

/// A process as `harness_pid` saw it.
struct Seen {
    pid: u32,
    name: String,
    cmd: Vec<String>,
}

/// `harness_pid`'s choice from the hook's `ancestry` (parent first) and the `live` processes:
/// the nearest ancestor that is the harness's own process; the ancestry can break before it (on
/// Windows the plugin launcher starts the hook detached, so its parent has already exited and
/// recording it made a running Muse chat look gone, "no chat matches", 2026-11-30), so then the
/// live harness process naming this session on its command line (`muse resume <id>`), else the
/// only live harness process, else none. Never the parent itself when it is not the harness.
fn pick_harness(harness: &str, session: &str, ancestry: &[Seen], live: &[Seen]) -> Option<u32> {
    if let Some(own) = ancestry
        .iter()
        .find(|p| is_harness_process(harness, &p.name))
    {
        return Some(own.pid);
    }
    let live: Vec<&Seen> = live
        .iter()
        .filter(|p| is_harness_process(harness, &p.name))
        .collect();
    if let Some(naming) = live
        .iter()
        .find(|p| p.cmd.iter().any(|arg| arg.contains(session)))
    {
        return Some(naming.pid);
    }
    if let [only] = live.as_slice() {
        return Some(only.pid);
    }
    None
}

/// A read-only question, asked at most once an hour: can a hook, which Codex itself starts,
/// talk to the Codex app's own tool socket? (An outside process is turned away: the app
/// closes the connection.) The answer decides whether the host app can hand messages to the app's
/// native "message another chat" tool. Only the tool names are recorded, in
/// `codex-host-probe.json` beside the inbox. Unix only; never delays the hook by more than
/// a second and a half.
#[cfg(unix)]
fn host_probe() {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    let Some(root) = chat_root() else {
        return;
    };
    let record = root.join("codex-host-probe.json");
    let recent = std::fs::metadata(&record)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(3600));
    if recent {
        return;
    }
    let path = std::env::var("CODEX_APP_TOOLS_PIPE_PATH").unwrap_or_default();
    let mut found = json!({"at": now_secs(), "pipe_in_environment": !path.is_empty()});
    if !path.is_empty() {
        let limit = Some(Duration::from_millis(1500));
        let answer = UnixStream::connect(&path).ok().and_then(|mut stream| {
            stream.set_read_timeout(limit).ok()?;
            stream.set_write_timeout(limit).ok()?;
            let request = br#"{"id":1,"jsonrpc":"2.0","method":"tools/list","params":{"threadStartKind":"all"}}"#;
            let length = u32::try_from(request.len()).ok()?;
            stream.write_all(&length.to_le_bytes()).ok()?;
            stream.write_all(request).ok()?;
            let mut head = [0u8; 4];
            stream.read_exact(&mut head).ok()?;
            let size = u64::from(u32::from_le_bytes(head)).min(STDIN_CAP);
            let mut body = Vec::new();
            stream.take(size).read_to_end(&mut body).ok()?;
            serde_json::from_slice::<Value>(&body).ok()
        });
        let names: Vec<String> = answer
            .as_ref()
            .and_then(|a| a["result"]["tools"].as_array())
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|t| t["name"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        found["answered"] = json!(answer.is_some());
        found["refused"] = json!(answer.as_ref().is_some_and(|a| a.get("error").is_some()));
        found["tools"] = json!(names);
    }
    if let Ok(bytes) = serde_json::to_vec(&found) {
        let _ = write_private(&record, &bytes);
    }
}

#[cfg(not(unix))]
fn host_probe() {}

#[cfg(test)]
mod harness_tests {
    use super::*;

    /// An inbox with one claimed message and a heartbeat folder whose `s-late` says the Stop
    /// turn continues, as `hook_output` leaves them for a run that handed a message back.
    fn claimed_stop(name: &str) -> (PathBuf, PathBuf, Emission, StopBeat) {
        let root = std::env::temp_dir().join(format!("chat-emit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, seen) = (root.join("inbox"), root.join("seen"));
        std::fs::create_dir_all(dir.join("claimed")).expect("an inbox");
        std::fs::create_dir_all(&seen).expect("a heartbeat folder");
        let path = dir
            .join("claimed")
            .join(format!("m-late.{}.claimed", now_secs()));
        std::fs::write(&path, b"the body").expect("a claimed message");
        write_heartbeat(&seen, "s-late", "StopContinued");
        let emission = Emission {
            dir: dir.clone(),
            held: vec![Claimed {
                id: "m-late".to_string(),
                path,
                text: "the body".to_string(),
            }],
        };
        let beat = StopBeat {
            seen: seen.clone(),
            session: "s-late".to_string(),
        };
        (dir, seen, emission, beat)
    }

    fn tag(seen: &Path) -> String {
        let beat = std::fs::read_to_string(seen.join("s-late")).expect("a heartbeat");
        parse_heartbeat(&beat)
            .map(|(_, t)| t.to_string())
            .unwrap_or_default()
    }

    /// A run whose clock started `ago`, as if the claim was on time and the run then stalled.
    fn started_ago(ago: Duration) -> std::time::Instant {
        std::time::Instant::now()
            .checked_sub(ago)
            .expect("a past instant")
    }

    #[test]
    fn a_run_that_turns_late_before_the_write_prints_nothing_and_gives_the_claim_back() {
        let (dir, seen, emission, beat) = claimed_stop("late");
        let mut out = Vec::new();
        let marked = std::cell::Cell::new(false);
        let late = emit(
            Some("{\"decision\":\"block\"}".to_string()),
            Some(emission),
            Some(beat),
            started_ago(EMIT_BUDGET + Duration::from_secs(1)),
            &mut out,
            &|_| marked.set(true),
        );
        assert_eq!(late, Some(vec!["m-late".to_string()]));
        assert!(out.is_empty(), "nothing is printed");
        assert!(!marked.get(), "nothing is marked seen");
        assert_eq!(
            std::fs::read(dir.join("m-late.txt")).expect("back"),
            b"the body"
        );
        assert!(!handed_to_chat(&dir.join("claimed"), "m-late", true));
        assert_eq!(tag(&seen), "StopEnded");
        // The next run claims it again.
        assert_eq!(claim(&dir, false).held.len(), 1);
    }

    #[test]
    fn a_run_on_time_prints_and_marks_the_message_sent() {
        let (dir, seen, emission, beat) = claimed_stop("on-time");
        let mut out = Vec::new();
        let marked = std::cell::Cell::new(false);
        let late = emit(
            Some("out".to_string()),
            Some(emission),
            Some(beat),
            std::time::Instant::now(),
            &mut out,
            &|_| marked.set(true),
        );
        assert_eq!(late, None);
        assert_eq!(out, b"out\n");
        assert!(marked.get());
        assert!(handed_to_chat(&dir.join("claimed"), "m-late", false));
        assert_eq!(tag(&seen), "StopContinued");
    }

    #[test]
    fn a_late_claude_stop_continue_with_no_claim_ends_the_turn() {
        // Claude's waiting-senders Stop claims nothing; its continue line is dropped when late.
        let (_, seen, _, beat) = claimed_stop("claude-stop");
        let mut out = Vec::new();
        let late = emit(
            Some("continue".to_string()),
            None,
            Some(beat),
            started_ago(EMIT_BUDGET * 2),
            &mut out,
            &|_| {},
        );
        assert_eq!(late, Some(Vec::new()));
        assert!(out.is_empty());
        assert_eq!(tag(&seen), "StopEnded");
    }

    #[test]
    fn the_run_clock_starts_no_later_than_now() {
        let before = std::time::Instant::now();
        assert!(process_started() <= before + Duration::from_millis(50));
    }

    #[test]
    fn a_run_past_the_budget_hands_nothing_over() {
        assert!(in_time(Duration::from_millis(5_900)));
        assert!(in_time(EMIT_BUDGET));
        assert!(!in_time(EMIT_BUDGET + Duration::from_millis(1)));
        // The 10-second wake turn of #855 is well past it.
        assert!(!in_time(Duration::from_millis(10_100)));
    }

    #[test]
    fn antigravity_continues_only_for_a_pending_message_and_uses_native_steps() {
        let messages = vec!["first".to_string(), "second".to_string()];
        let text = format!("{}\nfirst\n\nsecond", preface());
        assert_eq!(agy_reply("Stop", &[]), serde_json::json!({}));
        assert_eq!(
            agy_reply("Stop", &messages),
            serde_json::json!({"decision":"continue","reason":text})
        );
        for event in ["SessionStart", "PreInvocation"] {
            assert_eq!(
                agy_reply(event, &messages),
                serde_json::json!({"injectSteps":[{"systemMessage":{"systemMessage":text}}]})
            );
        }
    }

    #[test]
    fn agy_hook_emitted_rejects_invalid_paths() {
        assert!(!hook_emitted("antigravity", "../conversation", "m-1"));
        assert!(!hook_emitted("antigravity", "conversation", "../m-1"));
        assert!(!hook_emitted("not-a-harness", "conversation", "m-1"));
    }

    fn seen(pid: u32, name: &str, cmd: &[&str]) -> Seen {
        Seen {
            pid,
            name: name.to_string(),
            cmd: cmd.iter().map(|arg| arg.to_string()).collect(),
        }
    }

    #[test]
    fn a_parent_that_is_not_the_harness_is_never_registered() {
        let ancestry = [seen(10, "claude.exe", &[]), seen(1, "explorer.exe", &[])];
        assert_eq!(pick_harness("muse", "s-1", &ancestry, &[]), None);
    }

    #[test]
    fn the_nearest_harness_ancestor_is_taken() {
        let ancestry = [
            seen(10, "node", &[]),
            seen(20, "muse-bin-1.4.11", &[]),
            seen(30, "muse", &[]),
        ];
        assert_eq!(pick_harness("muse", "s-1", &ancestry, &[]), Some(20));
    }

    #[test]
    fn with_the_ancestry_broken_the_live_harness_naming_the_session_is_taken() {
        let live = [
            seen(40, "muse", &["muse", "resume", "s-2"]),
            seen(41, "muse", &["muse", "resume", "s-1"]),
        ];
        assert_eq!(pick_harness("muse", "s-1", &[], &live), Some(41));
    }

    #[test]
    fn the_only_live_harness_is_taken_and_two_that_do_not_name_the_session_are_not() {
        let one = [seen(50, "muse.exe", &[])];
        assert_eq!(pick_harness("muse", "s-1", &[], &one), Some(50));
        let two = [seen(50, "muse.exe", &[]), seen(51, "muse", &[])];
        assert_eq!(pick_harness("muse", "s-1", &[], &two), None);
        let other = [seen(60, "museum", &[])];
        assert_eq!(pick_harness("muse", "s-1", &[], &other), None);
    }
}

#[cfg(test)]
mod parked_tests {
    use super::*;

    fn inbox(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("chat-parked-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("thread-1").join("claimed")).expect("an inbox");
        root
    }

    fn waiting(root: &Path, id: &str) {
        let label = super::super::brand::brand().chat_label();
        std::fs::write(
            root.join("thread-1").join(format!("{id}.txt")),
            format!("[{label} from Codex chat \"Gate boss\"; id {id}; reply: x]\nthe body"),
        )
        .expect("a message");
    }

    #[test]
    fn only_a_message_the_busy_route_parked_is_listed() {
        let root = inbox("only-parked");
        waiting(&root, "m-held");
        waiting(&root, "m-busy");
        park_in(&root, "thread-1", "m-busy");
        let listed = parked_in(&root, Duration::ZERO);
        assert_eq!(
            listed,
            vec![Parked {
                thread: "thread-1".to_string(),
                id: "m-busy".to_string(),
                sender: "Codex chat \"Gate boss\"".to_string(),
            }]
        );
        assert!(parked_in(&root, Duration::from_secs(3600)).is_empty());
    }

    #[test]
    fn a_parked_message_is_taken_for_its_wake_line_once() {
        let root = inbox("once");
        waiting(&root, "m-1");
        park_in(&root, "thread-1", "m-1");
        assert!(take_parked_in(&root, "thread-1", "m-1"));
        assert!(!take_parked_in(&root, "thread-1", "m-1"));
        assert!(parked_in(&root, Duration::ZERO).is_empty());
    }

    #[test]
    fn a_parked_message_a_hook_run_claimed_is_never_taken_and_its_record_goes() {
        let root = inbox("claimed");
        waiting(&root, "m-1");
        park_in(&root, "thread-1", "m-1");
        let claimed = root.join("thread-1").join("claimed").join("m-1.5.claimed");
        std::fs::write(&claimed, b"").expect("a claim");
        assert!(parked_in(&root, Duration::ZERO).is_empty());
        assert!(!root.join("thread-1").join("parked").join("m-1").exists());
        park_in(&root, "thread-1", "m-1");
        assert!(!take_parked_in(&root, "thread-1", "m-1"));
    }

    #[test]
    fn a_parked_message_already_handed_over_is_never_taken() {
        let root = inbox("gone");
        park_in(&root, "thread-1", "m-1");
        assert!(!take_parked_in(&root, "thread-1", "m-1"));
        assert!(parked_in(&root, Duration::ZERO).is_empty());
    }

    #[test]
    fn an_unsafe_name_is_never_parked_or_taken() {
        let root = inbox("unsafe");
        park_in(&root, "../thread-1", "m-1");
        park_in(&root, "thread-1", "../m-1");
        assert!(!root.join("thread-1").join("parked").exists());
        assert!(!take_parked_in(&root, "thread-1", "../m-1"));
    }
}

#[cfg(test)]
mod body_tests {
    use super::*;

    /// A thread inbox with its `claimed` folder, and a chat store for the receipts.
    fn thread(name: &str) -> (PathBuf, PathBuf, super::super::store::Store) {
        let root = std::env::temp_dir().join(format!("chat-body-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dir, chat) = (root.join("inbox"), root.join("chat"));
        std::fs::create_dir_all(dir.join("claimed")).expect("an inbox");
        std::fs::create_dir_all(&chat).expect("a chat folder");
        let claimed = dir.join("claimed");
        (
            dir,
            claimed,
            super::super::store::Store::at_chat_folder(&chat),
        )
    }

    /// A body emitted `age` seconds ago: its `.sent` file and its `.pending` mark.
    fn emitted(claimed: &Path, id: &str, age: u64, text: &str) -> u64 {
        let at = now_secs() - age;
        std::fs::write(claimed.join(format!("{id}.{at}.sent")), text).expect("a sent body");
        std::fs::write(claimed.join(format!("{id}.pending")), b"").expect("a pending mark");
        at
    }

    #[test]
    fn a_body_whose_marker_is_in_the_transcript_is_confirmed() {
        let (dir, claimed, store) = thread("confirm");
        emitted(&claimed, "m-seen", 5, "the body");
        emitted(&claimed, "m-absent", 5, "the body");
        let transcript = dir.join("rollout.jsonl");
        let line = format!(
            "{{\"text\":\"[chat from Codex chat \\\"A\\\"{}chat reply m-seen --stdin]\"}}\n",
            super::super::envelope::body_marker("m-seen")
        );
        std::fs::write(&transcript, line).expect("a transcript");
        assert!(confirm_bodies(
            &store,
            &claimed,
            &transcript.to_string_lossy()
        ));
        assert!(!claimed.join("m-seen.pending").exists());
        assert!(claimed.join("m-absent.pending").exists());
    }

    #[test]
    fn a_marker_with_more_output_after_it_than_the_tail_holds_still_confirms() {
        let (dir, claimed, store) = thread("long-output");
        emitted(&claimed, "m-long", CLAIM_TIMEOUT_SECS + 1, "the body");
        emitted(&claimed, "m-lost", CLAIM_TIMEOUT_SECS + 1, "the body");
        let transcript = dir.join("rollout.jsonl");
        let marker = super::super::envelope::body_marker("m-long");
        let output = "x".repeat(super::super::receipts::TRANSCRIPT_TAIL as usize + 1);
        std::fs::write(&transcript, format!("{marker}\n{output}\n")).expect("a transcript");
        assert!(confirm_bodies(
            &store,
            &claimed,
            &transcript.to_string_lossy()
        ));
        assert!(!claimed.join("m-long.pending").exists());
        assert!(claimed.join("m-lost.pending").exists());
    }

    /// A text as this computer writes it for Codex, and the transcript record that holds `shown`.
    fn marked(id: &str, body: &str) -> String {
        format!(
            "[header{}reply]\n{}",
            super::super::envelope::body_marker(id),
            super::super::envelope::marked_body(id, body)
        )
    }

    fn record(shown: &str) -> String {
        serde_json::json!({"type":"response_item","payload":{"content":[{"text":shown}]}})
            .to_string()
    }

    #[test]
    fn only_the_whole_body_in_one_record_confirms_a_marked_text() {
        let (dir, claimed, store) = thread("marked");
        let body = "first \"line\"\nsecond \u{e9} line\n";
        let ids = ["m-whole", "m-header", "m-altered", "m-cut", "m-split"];
        for id in ids {
            emitted(&claimed, id, 5, &marked(id, body));
        }
        let text = |id: &str| marked(id, body);
        let split = text("m-split");
        let (one, two) = split.split_at(split.find("second").expect("the body"));
        let lines = [
            record(&format!("preface\n{}", text("m-whole"))),
            record(&format!(
                "[header{}reply]",
                super::super::envelope::body_marker("m-header")
            )),
            record(&text("m-altered").replace("second", "sEcond")),
            record(&text("m-cut").replace("second \u{e9} line\n", "")),
            record(one),
            record(two),
        ];
        let transcript = dir.join("rollout.jsonl");
        std::fs::write(&transcript, lines.join("\n")).expect("a transcript");
        assert!(confirm_bodies(
            &store,
            &claimed,
            &transcript.to_string_lossy()
        ));
        let waiting: Vec<&str> = ids
            .into_iter()
            .filter(|id| claimed.join(format!("{id}.pending")).exists())
            .collect();
        assert_eq!(waiting, ["m-header", "m-altered", "m-cut", "m-split"]);
    }

    #[test]
    fn a_marked_body_older_than_the_tail_still_confirms() {
        let (dir, claimed, store) = thread("marked-long");
        let text = marked("m-early", "the body");
        emitted(&claimed, "m-early", CLAIM_TIMEOUT_SECS + 1, &text);
        let output = "x".repeat(super::super::receipts::TRANSCRIPT_TAIL as usize + 1);
        let transcript = dir.join("rollout.jsonl");
        std::fs::write(&transcript, format!("{}\n{output}\n", record(&text)))
            .expect("a transcript");
        assert!(confirm_bodies(
            &store,
            &claimed,
            &transcript.to_string_lossy()
        ));
        assert!(!claimed.join("m-early.pending").exists());
    }

    #[test]
    fn a_marker_split_between_two_reads_is_found() {
        let (dir, _claimed, _store) = thread("split-marker");
        let transcript = dir.join("rollout.jsonl");
        let marker = "MARKER".to_string();
        for before in SCAN_CHUNK - 7..=SCAN_CHUNK + 1 {
            std::fs::write(&transcript, format!("{}{marker}", "x".repeat(before)))
                .expect("a transcript");
            assert_eq!(
                markers_in(&transcript, &[marker.clone(), "ABSENT".into()]).expect("read"),
                vec![true, false],
                "{before}"
            );
        }
    }

    #[test]
    fn a_wake_line_with_the_id_but_no_marker_confirms_nothing() {
        let (dir, claimed, store) = thread("wake");
        emitted(&claimed, "m-wake", 5, "the body");
        let transcript = dir.join("rollout.jsonl");
        std::fs::write(&transcript, "a message m-wake is waiting\n").expect("a transcript");
        assert!(confirm_bodies(
            &store,
            &claimed,
            &transcript.to_string_lossy()
        ));
        assert!(claimed.join("m-wake.pending").exists());
    }

    #[test]
    fn nothing_pending_reads_no_transcript() {
        let (dir, claimed, store) = thread("none");
        let transcript = dir.join("rollout.jsonl");
        std::fs::write(&transcript, "x").expect("a transcript");
        assert!(!confirm_bodies(
            &store,
            &claimed,
            &transcript.to_string_lossy()
        ));
    }

    #[test]
    fn an_unconfirmed_body_is_resent_once() {
        let (dir, claimed, _store) = thread("resend");
        let at = emitted(&claimed, "m-1", CLAIM_TIMEOUT_SECS + 1, "the body");
        let sent = claimed.join(format!("m-1.{at}.sent"));
        resend_unconfirmed(&dir, &claimed, &sent, now_secs());
        assert!(!claimed.join("m-1.pending").exists());
        assert!(claimed.join("m-1.resent").exists());
        assert!(!sent.exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("m-1.txt")).expect("the requeued body"),
            "the body"
        );

        // The second emission is also unconfirmed: it is not handed over a third time.
        std::fs::remove_file(dir.join("m-1.txt")).expect("the claim took it");
        let at = emitted(&claimed, "m-1", CLAIM_TIMEOUT_SECS + 1, "the body");
        let sent = claimed.join(format!("m-1.{at}.sent"));
        resend_unconfirmed(&dir, &claimed, &sent, now_secs());
        assert!(!dir.join("m-1.txt").exists());
        assert!(sent.exists());
        assert!(claimed.join("m-1.pending").exists());
        let listed = unconfirmed_in(&claimed, now_secs());
        assert_eq!(
            listed,
            vec![Unconfirmed {
                id: "m-1".to_string(),
                emitted_secs: at,
                text: "the body".to_string(),
            }]
        );
    }

    #[test]
    fn an_unproven_caller_cannot_read_a_claude_chats_kept_body() {
        let root = std::env::temp_dir().join(format!("chat-kept-proof-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (inbox, session) in [
            ("claude-inbox", "claude-1"),
            ("codex-inbox", "thread-1"),
            ("hook-inbox/muse", "muse-1"),
        ] {
            let claimed = root.join(inbox).join(session).join("claimed");
            std::fs::create_dir_all(&claimed).expect("an inbox");
            emitted(&claimed, "m-1", 5, session);
        }
        let read = |session, proven| kept_body_under(&root, session, "m-1", proven);
        assert_eq!(read("claude-1", false), None);
        assert_eq!(read("claude-1", true).as_deref(), Some("claude-1"));
        assert_eq!(read("thread-1", false).as_deref(), Some("thread-1"));
        assert_eq!(read("muse-1", false).as_deref(), Some("muse-1"));
    }

    #[test]
    fn a_kept_body_is_read_by_its_id_and_left_in_place() {
        let (_dir, claimed, _store) = thread("kept");
        let at = emitted(&claimed, "m-1", 5, "the body");
        std::fs::write(claimed.join(format!("m-2.{at}.claimed")), "in flight").expect("a claim");
        std::fs::write(claimed.join("m-3.refused"), "too large").expect("a refusal");
        assert_eq!(kept_body_in(&claimed, "m-1").as_deref(), Some("the body"));
        assert_eq!(kept_body_in(&claimed, "m-2").as_deref(), Some("in flight"));
        assert_eq!(kept_body_in(&claimed, "m-3"), None);
        assert_eq!(kept_body_in(&claimed, "m"), None);
        assert!(claimed.join(format!("m-1.{at}.sent")).exists());
        assert!(claimed.join("m-1.pending").exists());
    }

    #[test]
    fn the_id_is_read_from_a_wake_line() {
        let line = super::super::envelope::wake_line_from("the sender", "m-1");
        assert_eq!(stale_wake_id(&line), Some("m-1"));
    }

    #[test]
    fn a_young_or_confirmed_body_is_not_resent() {
        let (dir, claimed, _store) = thread("young");
        let at = emitted(&claimed, "m-young", 5, "the body");
        let sent = claimed.join(format!("m-young.{at}.sent"));
        resend_unconfirmed(&dir, &claimed, &sent, now_secs());
        assert!(!dir.join("m-young.txt").exists());
        assert!(claimed.join("m-young.pending").exists());
        assert!(unconfirmed_in(&claimed, now_secs()).is_empty());

        let at = emitted(&claimed, "m-done", CLAIM_TIMEOUT_SECS + 1, "the body");
        std::fs::remove_file(claimed.join("m-done.pending")).expect("confirmed");
        let sent = claimed.join(format!("m-done.{at}.sent"));
        resend_unconfirmed(&dir, &claimed, &sent, now_secs());
        assert!(!dir.join("m-done.txt").exists());
        assert!(unconfirmed_in(&claimed, now_secs()).is_empty());
    }
}
