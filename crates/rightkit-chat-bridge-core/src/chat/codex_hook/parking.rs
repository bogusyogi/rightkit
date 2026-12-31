use super::*;

pub fn hook_output(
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
        super::super::harness::register(
            &super::super::store::Store::at_chat_folder(&root),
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
        super::super::receipts::picked_up_in_transcript(
            &super::super::store::Store::at_chat_folder(&root),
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
                super::super::brand::brand().chat_label(),
                senders.len(),
                senders.join(", ")
            );
            return Reply::block_stop(&line).stdout_line();
        }
    }
    // The store of Chat folder the message files were claimed from.
    let store = super::super::store::Store::at_chat_folder(&chat_root()?);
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
            super::super::trace::mark(&store, &c.id, "hook_claim", "late_released");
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
                super::super::brand::brand().chat_label(),
                super::super::envelope::cli()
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
pub fn waiting_senders(dir: &Path) -> Vec<String> {
    let prefix = format!("[{} from ", super::super::brand::brand().chat_label());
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
pub fn sender_of(path: &Path, prefix: &str) -> String {
    let mut head = String::new();
    let _ = std::fs::File::open(path).and_then(|f| f.take(4096).read_to_string(&mut head));
    head.lines()
        .find_map(|l| l.trim().strip_prefix(prefix))
        .and_then(|rest| rest.split_once("; id ").map(|(who, _)| who.to_string()))
        .unwrap_or_else(|| "another chat".to_string())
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

pub fn park_in(root: &Path, thread: &str, id: &str) {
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

pub fn parked_in(root: &Path, waited: Duration) -> Vec<Parked> {
    let prefix = format!("[{} from ", super::super::brand::brand().chat_label());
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

/// Whether this chat has a parked message, still unclaimed, that has waited at least `waited`.
/// Only reads: stale records are left for `parked` to remove.
pub fn has_parked(thread: &str, waited: Duration) -> bool {
    let Some(root) = Tool::Codex.inbox_root() else {
        return false;
    };
    if !safe_component(thread) {
        return false;
    }
    let dir = root.join(thread);
    let now = SystemTime::now();
    std::fs::read_dir(dir.join("parked"))
        .into_iter()
        .flatten()
        .flatten()
        .take(PRUNE_EXAMINE)
        .any(|record| {
            record.file_name().to_str().is_some_and(|id| {
                safe_component(id)
                    && still_waiting(&dir, id)
                    && !now
                        .duration_since(mtime(&record.path()))
                        .is_ok_and(|age| age < waited)
            })
        })
}

/// Whether message `id` still waits unclaimed in the chat inbox `dir`.
pub fn still_waiting(dir: &Path, id: &str) -> bool {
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

pub fn take_parked_in(root: &Path, thread: &str, id: &str) -> bool {
    if !safe_component(thread) || !safe_component(id) {
        return false;
    }
    let dir = root.join(thread);
    std::fs::remove_file(dir.join("parked").join(id)).is_ok() && still_waiting(&dir, id)
}

/// The message id of a prompt that is exactly a wake line
/// (`envelope::wake_line`: `<product> Chat: message from <who>; id <id>`, then `;` and the
/// command that reads it; a line queued by an older version ends at the id).
pub fn stale_wake_id(prompt: &str) -> Option<&str> {
    let line = prompt.trim();
    if !line.starts_with(&format!(
        "{}: message from ",
        super::super::brand::brand().chat_label()
    )) || line.contains('\n')
    {
        return None;
    }
    let after = line.rsplit_once("; id ")?.1;
    let id = after.split_once(';').map_or(after, |(id, _)| id).trim();
    safe_component(id).then_some(id)
}

/// Whether the switch for this hook harness's chats is on (on when it cannot be read).
pub fn harness_enabled(harness: &str) -> bool {
    let Some(root) = chat_root() else {
        return true;
    };
    let store = super::super::store::Store::at_chat_folder(&root);
    store.harness_chats(harness)
}

/// Register (or refresh) the chat this hook run belongs to, so the host app lists and reaches it: its id,
/// kind, folder, a title (from the harness's own record when cheaply known) and the harness's
/// process id, which is what keeps it listed. A chat starting or being prompted is registered
/// afresh; the many `PostToolUse` and `Stop` runs of a turn rewrite the record only once a minute
/// has passed or the folder changed, so they cost no process scan and no write.
pub fn register_chat(harness: &str, session: &str, hook: &HookEvent) {
    const REFRESH_MS: u64 = 60_000;
    let Some(root) = chat_root() else {
        return;
    };
    let store = super::super::store::Store::at_chat_folder(&root);
    let previous = store.registered_session(session);
    let now = super::super::envelope::now_ms();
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
        super::super::harness::find(&store, harness, session)
            .map(|s| s.title)
            .filter(|t| !t.is_empty())
    } else {
        None
    };
    let name = looked_up
        .or_else(|| previous.as_ref().map(|p| p.name.clone()))
        .unwrap_or_default();
    let _ = store.register_session(&super::super::store::RegisteredSession {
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
pub fn is_harness_process(harness: &str, name: &str) -> bool {
    name.to_ascii_lowercase()
        .strip_prefix(harness)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '.']))
}

/// The process of `harness` this hook runs under: the nearest ancestor that is the harness's own
/// process (`is_harness_process`), else the live one naming this session, else the only live one.
/// `None` otherwise: the hook's parent may be any process (a Claude chat), and registering it
/// as the harness made that chat prove as a harness chat.
pub fn harness_pid(harness: &str, session: &str) -> Option<u32> {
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

/// `harness_pid`'s choice from the hook's `ancestry` (parent first) and the `live` processes:
/// the nearest ancestor that is the harness's own process; the ancestry can break before it (on
/// Windows the plugin launcher starts the hook detached, so its parent has already exited and
/// recording it made a running Muse chat look gone, "no chat matches", 2026-11-30), so then the
/// live harness process naming this session on its command line (`muse resume <id>`), else the
/// only live harness process, else none. Never the parent itself when it is not the harness.
pub fn pick_harness(harness: &str, session: &str, ancestry: &[Seen], live: &[Seen]) -> Option<u32> {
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
pub fn host_probe() {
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
pub fn host_probe() {}
