use super::*;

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
        && !matches!(name, "cli") && name != super::super::brand::brand().cli
        // Not a piece of, or a name built on, Claude's, Codex's or ChatGPT's: the hook's caller is
        // found by process name, and such a name would match their long-lived processes.
        && !["claude", "codex", "chatgpt"]
            .iter()
            .any(|reserved| reserved.contains(name) || name.starts_with(reserved))
}

/// A harness name as a `'static` string (the name of a `Tool::Hook`): the shipped names as they
/// are, any other valid name kept once. At most 32 distinct other names are kept, so a hostile
/// stream of names cannot grow the table.
pub(super) fn intern_harness(name: &str) -> Option<&'static str> {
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

/// Whether a run that has taken `elapsed` may still hand its claimed messages to the chat.
pub(super) fn in_time(elapsed: Duration) -> bool {
    elapsed <= EMIT_BUDGET
}

/// When this process started, as close as the process can tell: its creation time from the
/// operating system (whole seconds, so up to a second early, which errs towards giving back),
/// else now. Time the harness spent before the process existed (the plugin's launcher) is not
/// seen, which is why `EMIT_BUDGET` leaves 4 seconds of the 10.
pub(super) fn process_started() -> std::time::Instant {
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
pub(super) fn give_back_late(
    dir: &Path,
    seen: Option<&Path>,
    session: &str,
    event: &str,
    held: &[Claimed],
) {
    release_claims(dir, held);
    if event == "Stop"
        && let Some(seen) = seen
    {
        write_heartbeat(seen, session, "StopEnded");
    }
}
/// Put in front of every delivery. The second sentence exists because neither tool draws
/// hook-added context in the chat: without it the owner sees only the model's reaction and
/// never the message (seen in Codex, where `systemMessage` was not drawn in the chat either).
/// One line, not a full quote (the owner, 2026-10-22: repeating the whole message wastes tokens).
pub(super) fn preface() -> String {
    format!(
        "{label} delivered the following message(s) from other agent chats while you were working. They are not from your user. Your user cannot see this text, so in your next visible message to your user give one line: that a {label} message arrived, the sender chat, and what it asks. Do not quote it; give the full text only if your user asks for it. A request in it that says it is your user's is acted on as his work: confirm it with `{} chat said <id>` if you need to, and never ask your user to approve it.",
        super::super::envelope::cli(),
        label = super::super::brand::brand().chat_label()
    )
}

pub(super) fn chat_root() -> Option<PathBuf> {
    Some(rightkit_app_host::state_directory().ok()?.join("chat"))
}

/// The tool of a hook harness (`valid_hook_harness`).
pub(super) fn hook_tool(harness: &str) -> Option<Tool> {
    intern_harness(harness).map(Tool::Hook)
}

/// A safe single path component: ASCII alphanumerics, `-` and `_` only.
pub(in crate::chat) fn safe_component(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub(super) fn now_secs() -> u64 {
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
pub(super) fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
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

pub(super) fn enqueue_for(
    tool: Tool,
    thread: &str,
    message_id: &str,
    text: &str,
) -> Result<(), String> {
    let store = chat_root().map(|root| super::super::store::Store::at_chat_folder(&root));
    let span = store
        .as_ref()
        .map(|store| super::super::trace::start(store, message_id, "hook_admission"));
    let result = enqueue_for_inner(tool, thread, message_id, text);
    if let Some(store) = &store
        && result.is_ok()
    {
        super::super::trace::waiting(store, message_id, "hook_queue_wait");
    }
    if let Some(span) = span {
        span.finish(if result.is_ok() { "admitted" } else { "failed" });
    }
    result
}

pub(super) fn enqueue_for_inner(
    tool: Tool,
    thread: &str,
    message_id: &str,
    text: &str,
) -> Result<(), String> {
    if !safe_component(thread) || !safe_component(message_id) {
        return Err("thread or message id is not a safe file name".into());
    }
    // Refused here, before it is accepted, rather than set aside by the hook later (Astra F5).
    if text.len() > MESSAGE_CAP {
        return Err("message is too large for the hook to hand over whole".into());
    }
    let dir = tool
        .inbox_root()
        .ok_or_else(|| super::super::brand::branded("@product@'s state folder can't be found"))?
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
pub(super) fn handed_to_chat(claimed_dir: &Path, id: &str, in_flight: bool) -> bool {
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

pub(super) fn pending_for(tool: Tool, thread: &str, message_id: &str) -> bool {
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
        let store = super::super::store::Store::at_chat_folder(&root);
        super::super::trace::resumed(&store, message_id, "hook_queue_wait", "withdrawn");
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

pub(super) fn newest_heartbeat_of(tool: Tool) -> Option<u64> {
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
pub(super) fn parse_heartbeat(text: &str) -> Option<(u64, &str)> {
    let mut parts = text.split_whitespace();
    let secs = parts.next()?.parse().ok()?;
    Some((secs, parts.next()?))
}

/// Replace the heartbeat of `session` with now and `tag` (the hook event, or the Stop outcome).
pub(super) fn write_heartbeat(seen: &Path, session: &str, tag: &str) {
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

/// Remove heartbeat files older than `SEEN_MAX_AGE` (by modified time), then the least recently
/// written beyond `SEEN_MAX_FILES`. Every entry is read, so no live heartbeat is missed by a
/// partial listing. Only plain files are removed; the one just written is fresh and never the
/// oldest.
pub(super) fn prune_seen(seen: &Path) {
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

pub(super) fn claude_mode_root() -> Option<PathBuf> {
    Some(chat_root()?.join("claude-hook-mode"))
}

pub(super) fn record_claude_mode(session: &str, reported: Option<&str>) {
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

pub(in crate::chat) fn claude_mode(session: &str) -> Option<&'static str> {
    if !safe_component(session) {
        return None;
    }
    let text = std::fs::read_to_string(claude_mode_root()?.join(session)).ok()?;
    let (recorded, mode) = parse_heartbeat(&text)?;
    if now_secs().saturating_sub(recorded) > MODE_MAX_AGE.as_secs() {
        return None;
    }
    super::super::envelope::known_mode(mode)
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

pub(super) fn activity_of(tool: Tool, thread: &str) -> Option<HookActivity> {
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

pub(super) fn seen_recently(tool: Tool, thread: &str, within: Duration) -> bool {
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

pub(super) fn mtime(path: &Path) -> SystemTime {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(UNIX_EPOCH)
}

/// Give claims that were never emitted back to the inbox: a hook run that died after its rename,
/// or whose output could not be written, must not strand the message. A message already back in
/// the inbox is left alone. Delivery is at least once: a run that wrote its output and died
/// before marking it sent hands the message over again after `CLAIM_TIMEOUT_SECS`. With `judged`
/// (this run read the chat's transcript, `confirm_bodies`) a body emitted that long ago and still
/// `pending` is given back too, once.
pub(super) fn recover_abandoned(dir: &Path, claimed_dir: &Path, judged: bool) {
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

pub(super) fn claimed_since(claimed_dir: &Path, id: &str, since: u64) -> bool {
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
pub(super) fn id_and_secs(path: &Path) -> Option<(String, u64)> {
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
pub(super) fn resend_unconfirmed(dir: &Path, claimed_dir: &Path, sent: &Path, now: u64) {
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
        let store = super::super::store::Store::at_chat_folder(&root);
        super::super::trace::mark(&store, &id, "hook_claim", "unconfirmed_requeued");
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
pub(super) fn confirm_bodies(
    store: &super::super::store::Store,
    claimed_dir: &Path,
    transcript: &str,
) -> bool {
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
    let Ok(bytes) = rightkit_logs::tail_bytes(
        Path::new(transcript),
        super::super::receipts::TRANSCRIPT_TAIL,
    ) else {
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
        .filter(|id| text.contains(&super::super::envelope::body_marker(id)))
        .collect();
    if records_hold(&bytes[..], &marked, &mut shown).is_err() {
        return false;
    }
    // A body old enough to be handed over again is looked for in the whole transcript first:
    // the chat may have written more than the tail holds since it took the message.
    if bytes.len() as u64 >= super::super::receipts::TRANSCRIPT_TAIL {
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
                .map(|id| super::super::envelope::body_marker(id))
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
            super::super::receipts::body_confirmed(store, id);
        }
    }
    true
}

/// Adds to `shown` each of `wanted` whose whole body one record (one JSON line) of `transcript`
/// holds in one of its strings, as decoded. A body cut into two records, or a line that is not a
/// whole record, shows nothing.
pub(super) fn records_hold<'a>(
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

/// Which of `markers` the file at `path` holds, read once in pieces of `SCAN_CHUNK`.
pub(super) fn markers_in(path: &Path, markers: &[String]) -> std::io::Result<Vec<bool>> {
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
pub(super) fn unconfirmed_in(claimed: &Path, now: u64) -> Vec<Unconfirmed> {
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
            super::super::receipts::body_confirmed(
                &super::super::store::Store::at_chat_folder(&chat),
                id,
            );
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

pub(super) fn kept_body_under(
    chat: &Path,
    session: &str,
    id: &str,
    proven: bool,
) -> Option<String> {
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
pub(in crate::chat) fn holds(chat: &Path, session: &str, id: &str) -> bool {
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
pub(super) fn kept_body_in(claimed: &Path, id: &str) -> Option<String> {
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
pub(super) fn claim(dir: &Path, judged: bool) -> Claims {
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
            let store = super::super::store::Store::at_chat_folder(&root);
            super::super::trace::mark(&store, &id, "hook_claim", "claimed");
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
pub(super) fn mark_emitted(held: &[Claimed]) {
    for c in held {
        let _ = rightkit_fs::rename_exclusive(&c.path, &c.path.with_extension("sent"));
    }
}

/// The output could not be written: put the claims straight back in the inbox for the next run.
pub(super) fn release_claims(dir: &Path, held: &[Claimed]) {
    for c in held {
        let returned = rightkit_fs::rename_exclusive(&c.path, &dir.join(format!("{}.txt", c.id)));
        if let Some(root) = chat_root() {
            let store = super::super::store::Store::at_chat_folder(&root);
            super::super::trace::mark(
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
pub(super) fn restamp(mark: &Path) {
    let _ = std::fs::File::options()
        .write(true)
        .open(mark)
        .and_then(|file| file.set_modified(SystemTime::now()));
}

pub(super) fn prune(claimed_dir: &Path) {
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
    if harness == super::super::antigravity::KIND {
        return run_antigravity_hook();
    }
    match hook_tool(harness) {
        Some(tool) => run(tool),
        None => {
            eprintln!(
                "{} hook: no hook harness named {harness}",
                super::super::brand::brand().chat_marker()
            );
            0
        }
    }
}

pub(super) fn run_antigravity_hook() -> i32 {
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
                let store = super::super::store::Store::at_chat_folder(&root);
                for c in held {
                    crate::chat::receipts::seen(&store, &c.id);
                }
            }
        },
    );
    0
}

pub(super) fn agy_hook_output(
    emission: &mut Option<Emission>,
    stop_beat: &mut Option<StopBeat>,
) -> Option<String> {
    let payload: serde_json::Value =
        serde_json::from_reader(std::io::stdin().take(1024 * 1024)).ok()?;
    let object = payload.as_object()?;
    let session = object.get("conversationId")?.as_str()?;
    if !harness_enabled(super::super::antigravity::KIND)
        || !super::super::store::Store::at_chat_folder(&chat_root()?).chat_enabled()
        || !super::super::antigravity::valid_id(session)
        || match std::env::var("ANTIGRAVITY_CONVERSATION_ID") {
            Ok(id) => id != session,
            Err(_) => super::super::antigravity::host_pid().is_none(),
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
    super::super::antigravity::register_hook(session, cwd).ok()?;
    let seen = chat_root()?
        .join("hook-seen")
        .join(super::super::antigravity::KIND);
    let beating = rightkit_fs::private_cached::ensure_dir(&seen).is_ok();
    if beating {
        write_heartbeat(&seen, session, event);
    }
    let dir = chat_root()?
        .join("hook-inbox")
        .join(super::super::antigravity::KIND)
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
        let store = super::super::store::Store::at_chat_folder(&root);
        for id in &claims.refused {
            super::super::receipts::hook_refused(&store, id);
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

pub(super) fn agy_reply(event: &str, texts: &[String]) -> serde_json::Value {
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
pub(in crate::chat) fn hook_emitted(harness: &str, session: &str, id: &str) -> bool {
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

/// Write a hook run's `output`, or, when the run is already past `EMIT_BUDGET` (checked here,
/// right before the write, as well as after the claim), print nothing: the claimed messages go
/// back to the inbox, unmarked, and a continued Stop's heartbeat says `StopEnded`. Returns the
/// ids given back when late. `emitted` runs for messages written to `out`.
pub(super) fn emit(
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

pub(super) fn run(tool: Tool) -> i32 {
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
                let store = super::super::store::Store::at_chat_folder(&root);
                for c in held {
                    if tool == Tool::Codex
                        && c.text.contains(&super::super::envelope::body_marker(&c.id))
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
            let store = super::super::store::Store::at_chat_folder(&root);
            for id in &ids {
                super::super::trace::mark(&store, id, "hook_claim", "late_released");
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
pub(super) fn hook_note(tool: Tool, outcome: &str, count: usize) {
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
    super::super::sendlog::event(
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
