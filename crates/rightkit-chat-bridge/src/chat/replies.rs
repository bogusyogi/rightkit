use super::*;

/// Whether every registry file in `configs` naming the session `id` belongs to a process that is
/// gone. Anything that cannot be read or compared is `false`.
pub(super) fn registered_processes_gone(
    id: &str,
    configs: &[std::path::PathBuf],
    budget: &mut ScanBudget,
    running: &dyn Fn(u32) -> bool,
) -> bool {
    use std::io::Read;
    for dir in configs.iter().map(|config| config.join("sessions")) {
        match plain_dir(&dir) {
            PlainDir::Plain => {}
            PlainDir::Absent => continue,
            PlainDir::Unusable => return false,
        }
        let Ok(listing) = std::fs::read_dir(&dir) else {
            return false;
        };
        for entry in listing {
            let Ok(entry) = entry else {
                return false;
            };
            if !budget.spend() {
                return false;
            }
            let path = entry.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                return false;
            };
            if !meta.is_file() || !not_a_link(&meta) || meta.len() > OFFLINE_REGISTRY_MAX_BYTES {
                return false;
            }
            let mut bytes = Vec::new();
            let read = std::fs::File::open(&path).and_then(|file| {
                file.take(OFFLINE_REGISTRY_MAX_BYTES + 1)
                    .read_to_end(&mut bytes)
            });
            // One byte past the limit was allowed: reading it means the file is oversized.
            if !read.is_ok_and(|n| u64::try_from(n).is_ok_and(|n| n <= OFFLINE_REGISTRY_MAX_BYTES))
            {
                return false;
            }
            let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes);
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
                return false;
            };
            let names = ["sessionId", "hostSessionId"]
                .iter()
                .any(|key| value.get(*key).and_then(serde_json::Value::as_str) == Some(id));
            if !names {
                continue;
            }
            let Some(pid) = value
                .get("pid")
                .and_then(serde_json::Value::as_u64)
                .and_then(|pid| u32::try_from(pid).ok())
            else {
                return false;
            };
            let recorded = registry_start(&value);
            let domain = deliver_claude::text_of(&value["pidDomain"]);
            if !claude_process_gone(pid, recorded.as_deref(), domain.as_deref(), running) {
                return false;
            }
        }
    }
    true
}

/// Whether exactly one Claude transcript (`<config dir>/projects/<folder>/<id>.jsonl`, a regular
/// non-empty file) exists for the session `id` across `configs` (`offline_claude_configs`): the
/// proof that the session exists on this computer though no process runs it. `id` is a checked
/// uuid (`offline_claude_reply_target`), so it carries no path component. A config folder, its
/// `projects` folder, a project folder or the transcript that is a link (a symbolic link, or a
/// junction on Windows), two copies (an ambiguous identity), an unreadable folder and a scan past
/// `budget` all prove nothing.
pub(super) fn lone_claude_transcript(
    id: &str,
    configs: &[std::path::PathBuf],
    budget: &mut ScanBudget,
) -> Option<std::path::PathBuf> {
    let name = format!("{id}.jsonl");
    let mut found: Vec<std::path::PathBuf> = Vec::new();
    for config in configs {
        match plain_dir(config) {
            PlainDir::Plain => {}
            PlainDir::Absent => continue,
            PlainDir::Unusable => return None,
        }
        let projects = config.join("projects");
        match plain_dir(&projects) {
            PlainDir::Plain => {}
            PlainDir::Absent => continue,
            PlainDir::Unusable => return None,
        }
        let Ok(listing) = std::fs::read_dir(&projects) else {
            return None;
        };
        for entry in listing {
            let Ok(entry) = entry else {
                return None;
            };
            if !budget.spend() {
                return None;
            }
            let folder = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&folder) else {
                return None;
            };
            if !not_a_link(&meta) {
                return None;
            }
            if !meta.is_dir() {
                continue;
            }
            let path = folder.join(&name);
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if !not_a_link(&meta) => return None,
                Ok(meta) if meta.is_file() && meta.len() > 0 => found.push(path),
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return None,
            }
        }
    }
    found.sort();
    found.dedup();
    (found.len() == 1).then(|| found.remove(0))
}

/// When the stopped Claude chat `id` was last active (its one transcript's write time, ms), or
/// `None` when no such chat is proven on this computer or a process still runs it.
pub(super) fn stopped_claude_chat(store: &Store, id: &str) -> Option<u64> {
    let uuid = id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    if !uuid {
        return None;
    }
    let mut budget = ScanBudget::new();
    let configs = offline_claude_configs(store, &mut budget)?;
    let transcript = lone_claude_transcript(id, &configs, &mut budget)?;
    if !registered_processes_gone(id, &configs, &mut budget, &roster::live_pids()) {
        return None;
    }
    let written = std::fs::metadata(transcript).ok()?.modified().ok()?;
    let since = written.duration_since(std::time::UNIX_EPOCH).ok()?;
    u64::try_from(since.as_millis()).ok()
}

/// Hand messages kept for stopped chats to those that run again (`sessions`), and drop the
/// expired ones. The hub's delivery pass calls this.
pub(super) fn release_stopped(store: &Store, sessions: &[LocalSession]) {
    if !store.chat_enabled() {
        return;
    }
    stopped::release(
        store,
        envelope::now_ms(),
        |id| {
            sessions
                .iter()
                .find(|s| s.id == id && s.kind == "claude" && s.liveness != "stale")
                .cloned()
        },
        |session, env| deliver_local_push(store, session, env, None),
    );
}

/// The id of the Claude chat a reply may be kept for while that chat is not running, or `None`
/// (the send stays refused). `answering` is the id of the delivered message the `reply` command
/// answers (`send_local_reply_traced`). All of these must hold: `to` is exactly that chat's id (a
/// bare uuid or `claude:<uuid>`, never a name, device or other harness, and no path component);
/// the caller is a chat proven from its own process (`detected`) and is not that chat; the route
/// saved for exactly the message `answering`, not older than 24 hours, shows that message went to
/// this caller from exactly that chat on this computer (this computer's name and the local sender
/// mark, never a linked or guest computer) and keeps the process that chat ran in when it sent it
/// (`SenderProcess`, proven from its own registry file by the command that sent it); that process
/// has exited and no other process runs the chat (`no_live_claude_process`); and its one
/// transcript is on this computer's disk (`lone_claude_transcript`). Both disk proofs read only
/// the trusted config folders of `offline_claude_configs` and share one bounded budget, and any
/// proof that is unavailable refuses. It widens no authorization: it answers only a chat that
/// wrote to the caller, and a chat found nowhere, or only by its folder or name, gets nothing.
pub(super) fn offline_claude_reply_target(
    store: &Store,
    me: &Identity,
    from: &Caller,
    to: &str,
    answering: &str,
) -> Option<String> {
    let wanted = to.trim();
    let wanted = wanted.strip_prefix("claude:").unwrap_or(wanted);
    // A bare uuid only: it is also what the transcript file name and the registry compare.
    let uuid_only = wanted.len() == 36 && wanted.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    if !from.detected
        || from.id == CLI_CALLER_ID
        || from.id == wanted
        || !uuid_only
        || exact_local_id(wanted) != Some(wanted)
    {
        return None;
    }
    let route = store.reply_route(answering)?;
    let since = envelope::now_ms().saturating_sub(ENVELOPE_MAX_AGE_MS);
    let local_route = route.msg_id == answering
        && route.created_ms >= since
        && route.to_session == from.id
        && route.from_session == wanted
        && route.from_device == me.alias
        && route.mesh_device_id.as_deref() == Some(confirm::LOCAL_SENDER);
    if !local_route {
        return None;
    }
    // No record of the sender's process is no proof that it exited.
    let sender = store.reply_route_sender(answering)?;
    let mut budget = ScanBudget::new();
    let configs = offline_claude_configs(store, &mut budget)?;
    (no_live_claude_process(wanted, &sender, &configs, &mut budget)
        && lone_claude_transcript(wanted, &configs, &mut budget).is_some())
    .then(|| wanted.to_string())
}

/// Keep a reply for the Claude chat `target` (`offline_claude_reply_target`) in that chat's own
/// inbox, once: the envelope is built as every send builds it (`outgoing_envelope`), the message
/// goes through the chat's delivery record (`deliver_once`) and the inbox write under its lock
/// (`Store::append_inbox`), and the receipt is `held` only after that write. The chat reads it
/// with `<cli> chat inbox` once it runs again; nothing is pushed to a process.
pub(super) fn send_offline_reply(
    store: &Store,
    me: &Identity,
    from: &Caller,
    target: &str,
    text: &str,
    id: &str,
) -> Result<SendOutcome, ChatError> {
    let peer = Peer {
        id: target.to_string(),
        session: target.to_string(),
        kind: "claude".to_string(),
        liveness: "stale".to_string(),
        ..placeholder(target, &me.alias)
    };
    let env = outgoing_envelope(store, me, from, &peer, text, None, id, None)?;
    // Only what the reply route stores is read from it: no name, folder or process is claimed.
    let session = LocalSession {
        id: target.to_string(),
        kind: "claude".to_string(),
        name: String::new(),
        cwd: String::new(),
        status: "unknown".to_string(),
        updated_ms: None,
        liveness: "stale".to_string(),
        pid: None,
        messaging_socket: None,
        peer_protocol: None,
        entrypoint: None,
        raw: serde_json::Value::Null,
    };
    let delivery = trace::start(store, id, "delivery.local");
    let receipt = deliver_once(store, target, &env, || {
        // The route for `<cli> chat reply <id>` once the chat reads this; best effort, as for any
        // message kept in an inbox, so a route that cannot be saved never loses the message.
        let _ = save_reply_route_for(store, &session, &env);
        match store.append_inbox(target, &env) {
            Ok(_) => (
                Receipt {
                    msg_id: env.id.clone(),
                    session: target.to_string(),
                    ..Receipt::held(brand::branded(
                        "No process runs that chat now, so the reply is kept in its own chat inbox: it reads it with `@cli@ chat inbox` once it is resumed with the same id.",
                    ))
                },
                true,
            ),
            Err(e) => (
                Receipt {
                    msg_id: env.id.clone(),
                    session: target.to_string(),
                    ..Receipt::unknown(format!(
                        "could not store the message in the chat inbox: {e}"
                    ))
                },
                false,
            ),
        }
    });
    delivery.finish(receipt.state.as_str());
    if receipt.state != ReceiptState::Refused {
        store.note_sent(receipt.state.as_str());
    }
    Ok(SendOutcome {
        msg_id: env.id,
        to: peer,
        status: receipt.state.as_str().to_string(),
        detail: receipt.detail,
    })
}

/// Answer the chat `session` on the computer `device`, named exactly by the id a message came
/// from: no title search, no listing. A chat on this computer is addressed as `send_text` does.
/// On a linked computer (found by the link's name or the name it reports, `links::find`) the
/// envelope is delivered by session id even when that computer's chat listing lacks the chat
/// (an idle Desktop chat, #428); the far side resolves it and refuses what it does not have.
pub fn send_reply(
    store: &Store,
    me: &Identity,
    from: &Caller,
    device: &str,
    session: &str,
    text: &str,
) -> Result<SendOutcome, ChatError> {
    send_reply_traced(store, me, from, device, session, text, &new_trace_id())
}

pub fn send_reply_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    device: &str,
    session: &str,
    text: &str,
    id: &str,
) -> Result<SendOutcome, ChatError> {
    trace::begin(store, id);
    let sending = trace::start(store, id, "sender.send");
    let result = (|| -> Result<SendOutcome, ChatError> {
        let remote = if device.eq_ignore_ascii_case(&me.alias) {
            None
        } else {
            links::find(store, device)
        };
        let Some(link) = remote else {
            let to = if device.eq_ignore_ascii_case(&me.alias) {
                session.to_string()
            } else {
                format!("{device}:{session}")
            };
            return send_text_traced(store, me, from, &to, text, id);
        };
        if let Some(off) = chat_off(store, "", "") {
            return Ok(SendOutcome {
                msg_id: id.to_string(),
                to: placeholder(session, &me.alias),
                status: off.state.as_str().to_string(),
                detail: off.detail,
            });
        }
        send_to_peer(
            store,
            me,
            from,
            reply_peer(&link, session),
            None,
            Outgoing {
                text,
                notify: false,
                attachment: None,
                id,
            },
            Within::standard(),
        )
    })();
    sending.finish(match &result {
        Ok(outcome) => ReceiptState::parse(&outcome.status)
            .unwrap_or(ReceiptState::Unknown)
            .as_str(),
        Err(error) => trace_error_code(error),
    });
    result
}

/// `<link>:<uuid>` for a chat the linked computer does not list: with `--even-if-stale` the send
/// is posted by id, and that computer keeps it if the chat is only stopped.
pub(super) fn unlisted_linked_chat(store: &Store, to: &str) -> Option<Peer> {
    let (device, session) = to.trim().split_once(':')?;
    let session = session.strip_prefix("claude:").unwrap_or(session);
    let link = links::find(store, device)?;
    (session.len() == 36 && exact_local_id(session) == Some(session))
        .then(|| reply_peer(&link, session))
}

/// The chat `session` on the linked computer `link`, addressed by its id alone (a reply).
pub(super) fn reply_peer(link: &links::Link, session: &str) -> Peer {
    Peer {
        id: format!("{}:{session}", link.device),
        session: session.to_string(),
        display: format!("{session} on {}", link.device),
        name: session.to_string(),
        device: link.device.clone(),
        device_alias: link.device.clone(),
        local: false,
        kind: String::new(),
        cwd: String::new(),
        status: String::new(),
        updated_ms: None,
        liveness: "unknown".to_string(),
        last_seen_ms: None,
        wake: String::new(),
        account: String::new(),
        capability: None,
    }
}

/// Send files and then `text` to a chat on another of the owner's computers. The files go
/// first, through the host app Send over the device link (`transfer` hands them to this computer's
/// engine and waits for them to arrive), tagged with the receiving chat's id from the chat route
/// and a fresh reference; the message then carries that reference, and the receiving host app puts
/// where it saved them in the message's header. A chat on this computer, a computer linked only
/// over ssh, or files that did not arrive are refused and no message is sent.
pub fn send_with_files(
    store: &Store,
    me: &Identity,
    from: &Caller,
    target: FileTarget<'_>,
    text: &str,
    files: &[std::path::PathBuf],
    transfer: &dyn Fn(&FileSendAsk<'_>) -> Result<(), FileSendFailure>,
) -> Result<SendOutcome, ChatError> {
    send_with_files_traced(
        store,
        me,
        from,
        target,
        text,
        files,
        transfer,
        &new_trace_id(),
    )
}

/// The sender's receipt for a `--file` send: the files were transferred before the message, so a
/// receipt that says only the message's state says nothing about them (#592). The saved path is
/// known only on the receiving computer, so it is not repeated here: the message there names it.
pub(super) fn with_file_receipt(mut outcome: SendOutcome, files: u32, bytes: u64) -> SendOutcome {
    let state = ReceiptState::parse(&outcome.status).unwrap_or(ReceiptState::Unknown);
    if let Some(line) = file_receipt_line(state, files, bytes) {
        outcome.detail = if outcome.detail.is_empty() {
            line
        } else {
            format!("{} {line}", outcome.detail)
        };
    }
    outcome
}

/// What a `--file` send's receipt adds for a message in `state`: the files are on that computer
/// once the message is delivered, queued or sent there; a held message has not reached its chat
/// yet, so it names where they were saved only once it is delivered. Nothing for a refused,
/// failed or unknown outcome.
pub(super) fn file_receipt_line(state: ReceiptState, files: u32, bytes: u64) -> Option<String> {
    let line = match state {
        ReceiptState::Delivered | ReceiptState::Queued | ReceiptState::Sent => format!(
            "The {files} file(s) ({bytes} bytes) went to that computer ahead of the message; the \
             message there names where they were saved."
        ),
        ReceiptState::Held => format!(
            "The {files} file(s) ({bytes} bytes) are on that computer; the message is held there \
             and names where they were saved once it is delivered."
        ),
        _ => return None,
    };
    Some(brand::branded(&line))
}

/// The files of a `--file` send, checked before anything is sent: each an existing regular file
/// (not a folder), given as an absolute path, no two with the same name (the receiver saves
/// them side by side), at most `ATTACH_FILES_MAX` files and `ATTACH_BYTES_MAX` bytes in all.
pub(super) fn attachment_paths(
    files: &[std::path::PathBuf],
) -> Result<(Vec<String>, u64), ChatError> {
    if files.is_empty() {
        return Err(ChatError::Invalid("--file needs a file".to_string()));
    }
    if files.len() > ATTACH_FILES_MAX {
        return Err(ChatError::Invalid(format!(
            "at most {ATTACH_FILES_MAX} files per message"
        )));
    }
    let mut paths = Vec::new();
    let mut names = std::collections::HashSet::new();
    let mut bytes: u64 = 0;
    for file in files {
        let path = std::fs::canonicalize(file)
            .map_err(|e| ChatError::Invalid(format!("can't read {}: {e}", file.display())))?;
        let meta = std::fs::metadata(&path)
            .map_err(|e| ChatError::Invalid(format!("can't read {}: {e}", file.display())))?;
        if !meta.is_file() {
            return Err(ChatError::Invalid(format!(
                "{} is not a file (folders are not sent; zip it first)",
                file.display()
            )));
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !names.insert(name) {
            return Err(ChatError::Invalid(format!(
                "two files are named {}; rename one",
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            )));
        }
        bytes = bytes.saturating_add(meta.len());
        paths.push(path.to_string_lossy().into_owned());
    }
    if bytes > ATTACH_BYTES_MAX {
        return Err(ChatError::Invalid(brand::branded(
            "the files are over 2 GiB in all; send them with `@cli@ send` instead",
        )));
    }
    Ok((paths, bytes))
}

/// Header lines that say where this computer saved the files sent ahead of `env`, from
/// this computer's own record of that send (`<state>/agent-files/<reference>.json`, written by
/// the engine when the batch completed), never from the envelope. The record must name the
/// device the device link proved sent the message (`env.mesh`) and the chat it is for; a message
/// that did not come over the device link is not matched. Paths are JSON strings, so a file name
/// cannot end the header. Empty when the message names no files.
pub fn attachment_note(env: &Envelope) -> String {
    let Some(attachment) = env.attachment.as_ref().filter(|a| a.valid()) else {
        return String::new();
    };
    let failed = |why: &str| {
        format!(
            "\n[{}: the sender sent {} file(s), {} bytes, ahead of this message, but {why}]",
            brand::product(),
            attachment.count,
            attachment.bytes
        )
    };
    if env.mesh.is_empty() || env.mesh != env.from.device_id {
        return failed(&brand::branded(
            "the message did not come over the device link, so @product@ could not match it to a \
            received send; ask the sender",
        ));
    }
    let Some(root) = rightkit_app_host::state_root() else {
        return failed(&brand::branded("@product@ could not read its state folder"));
    };
    let record: Option<serde_json::Value> = std::fs::read(
        root.join("agent-files")
            .join(format!("{}.json", attachment.reference)),
    )
    .ok()
    .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let Some(record) = record else {
        return failed(
            "no completed send with that reference is on this computer (it was refused or did not finish)",
        );
    };
    if record["deviceId"].as_str() != Some(env.mesh.as_str())
        || record["chat"].as_str() != Some(env.to.session.as_str())
    {
        return failed(
            "the send with that reference came from another computer or for another chat",
        );
    }
    let files: Vec<(String, u64)> = record["files"]
        .as_array()
        .map(|all| {
            all.iter()
                .filter_map(|f| {
                    Some((
                        f["path"].as_str()?.to_string(),
                        f["size"].as_u64().unwrap_or(0),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let mut out = brand::branded(
        "\n[@product@: files the sender sent ahead of this message, saved on this computer by @product@:",
    );
    for (path, size) in &files {
        let there = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file());
        out.push_str(&format!(
            "\n{} ({size} bytes){}",
            serde_json::to_string(path).unwrap_or_default(),
            if there { "" } else { " (no longer there)" }
        ));
    }
    if files.len() != attachment.count as usize {
        out.push_str(&format!(
            "\n({} of the {} files the sender named arrived)",
            files.len(),
            attachment.count
        ));
    }
    out.push(']');
    out
}

/// Send `text` from `from` to chats the picks name: one envelope, one message id and one
/// receipt per chat, in order. A named chat that does not resolve gets a `refused` receipt
/// and the rest still go. Group picks reach every chat not known to be stale, never the
/// sending chat itself, and each chat is reached once. More than `FANOUT_LIMIT` chats is
/// refused before anything is sent. Refused while Chat is off here.
pub fn broadcast(
    store: &Store,
    me: &Identity,
    from: &Caller,
    picks: &[Pick],
    text: &str,
) -> Result<Vec<SendOutcome>, ChatError> {
    broadcast_traced(store, me, from, picks, text, &new_trace_id())
}

pub fn broadcast_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    picks: &[Pick],
    text: &str,
    id: &str,
) -> Result<Vec<SendOutcome>, ChatError> {
    broadcast_from_roster_traced(store, me, from, picks, text, None, id)
}

/// `broadcast_traced` against `sessions`, this computer's chats as the caller already read them
/// (the CLI reads them once to prove the sender); `None` reads them here.
pub fn broadcast_from_roster_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    picks: &[Pick],
    text: &str,
    sessions: Option<&[LocalSession]>,
    id: &str,
) -> Result<Vec<SendOutcome>, ChatError> {
    let message = Outgoing {
        text,
        notify: false,
        attachment: None,
        id,
    };
    broadcast_routed(store, me, from, picks, sessions, message)
}

/// `broadcast_from_roster_traced`, notify-only (`send --notify`).
pub fn broadcast_notify_from_roster_traced(
    store: &Store,
    me: &Identity,
    from: &Caller,
    picks: &[Pick],
    text: &str,
    sessions: Option<&[LocalSession]>,
    id: &str,
) -> Result<Vec<SendOutcome>, ChatError> {
    let message = Outgoing {
        text,
        notify: true,
        attachment: None,
        id,
    };
    broadcast_routed(store, me, from, picks, sessions, message)
}

pub(super) fn broadcast_routed(
    store: &Store,
    me: &Identity,
    from: &Caller,
    picks: &[Pick],
    sessions: Option<&[LocalSession]>,
    message: Outgoing<'_>,
) -> Result<Vec<SendOutcome>, ChatError> {
    let Outgoing {
        text, notify, id, ..
    } = message;
    trace::begin(store, id);
    if let Some(off) = chat_off(store, "", "") {
        return Ok(picks
            .iter()
            .map(|pick| SendOutcome {
                msg_id: id.to_string(),
                to: placeholder(&pick.label(), &me.alias),
                status: off.state.as_str().to_string(),
                detail: off.detail.clone(),
            })
            .collect());
    }
    let mut outcomes: Vec<SendOutcome> = Vec::new();
    let selection = trace::start(store, id, "group.selection");
    let mut targets: Vec<(Peer, Option<LocalSession>, String)> = Vec::new();
    let scanned;
    let sessions: &[LocalSession] = match sessions {
        Some(sessions) => sessions,
        None => {
            scanned = roster::local_sessions(store);
            &scanned
        }
    };
    // Several picks, and any group pick, resolve against one read of this computer's chats and
    // one bounded listing of the linked ones (`Listings`). One `--to` resolves as `send` does.
    let listings = Listings::default();
    let kept = (picks.len() > 1).then_some(&listings);
    let mut members: Option<Vec<Peer>> = None;
    for pick in picks {
        match pick {
            Pick::Chat(to) => {
                let child = new_trace_id();
                trace::mark(store, &child, "group.member", "selected");
                match trace_result(store, &child, "recipient.lookup", || match kept {
                    Some(kept) => kept.resolve(store, me, to, sessions),
                    None => resolve_target_routed(store, me, to, Some(sessions), None)
                        .map(|(peer, known, _)| (peer, known)),
                }) {
                    Ok((peer, known)) => targets.push((peer, known, child)),
                    Err(e) => outcomes.push(failed_traced(to, &me.alias, &e, &child)),
                }
            }
            group => {
                let all = members.get_or_insert_with(|| listings.peers(store, me, sessions));
                for peer in all.iter() {
                    if peer.local && peer.session == from.id {
                        continue;
                    }
                    if in_group(group, peer) {
                        let known = if peer.local {
                            sessions.iter().find(|s| s.id == peer.session).cloned()
                        } else {
                            None
                        };
                        let child = new_trace_id();
                        trace::mark(store, &child, "group.member", "selected");
                        targets.push((peer.clone(), known, child));
                    }
                }
            }
        }
    }
    let mut seen: Vec<(String, String)> = Vec::new();
    let mut plan: Vec<(Peer, Option<LocalSession>, String)> = Vec::new();
    for (peer, known, child) in targets {
        let key = (peer.device.to_lowercase(), peer.session.clone());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        plan.push((peer, known, child));
    }
    let total = plan.len() + outcomes.len();
    if total == 0 {
        return Err(ChatError::NotFound("those targets".into()));
    }
    if total > FANOUT_LIMIT {
        return Err(ChatError::Invalid(format!(
            "those targets are {total} chats; one send reaches at most {FANOUT_LIMIT}, so narrow them"
        )));
    }
    selection.finish("ok");
    // One chat's slow verdict must not hold the others: with more than one, each waits
    // `GROUP_VERDICT_WAIT` and they run side by side, so the send takes about as long as its
    // slowest chat, not the sum.
    let verdict = if plan.len() > 1 {
        GROUP_VERDICT_WAIT
    } else {
        HUB_VERDICT_WAIT
    };
    for (_, _, child) in &plan {
        trace::begin(store, child);
        trace::mark(store, child, "group.parent", id);
        trace::mark(store, id, "group.child", child);
    }
    let from_chat = FromChat::read(store, me, from, Some(sessions));
    let from_chat = &from_chat;
    let sent = run_bounded(plan, GROUP_SENDS_AT_ONCE, |(peer, known, child)| {
        let label = peer.display.clone();
        let sending = trace::start(store, &child, "sender.send");
        let result = send_to_peer(
            store,
            me,
            from,
            peer,
            known,
            Outgoing {
                text,
                notify,
                attachment: None,
                id: &child,
            },
            Within {
                verdict,
                from_chat: Some(from_chat),
                even_if_stale: false,
            },
        );
        sending.finish(match &result {
            Ok(outcome) => ReceiptState::parse(&outcome.status)
                .unwrap_or(ReceiptState::Unknown)
                .as_str(),
            Err(error) => trace_error_code(error),
        });
        match result {
            Ok(outcome) => outcome,
            Err(e) => failed_traced(&label, &me.alias, &e, &child),
        }
    });
    outcomes.extend(sent);
    Ok(outcomes)
}

/// `run` over every item, on at most `limit` threads at once; the results in `items`' order.
pub(super) fn run_bounded<T, R, F>(items: Vec<T>, limit: usize, run: F) -> Vec<R>
where
    T: Send,
    R: Send,
    F: Fn(T) -> R + Sync,
{
    let total = items.len();
    let queue = std::sync::Mutex::new(items.into_iter().enumerate());
    let done: std::sync::Mutex<Vec<Option<R>>> =
        std::sync::Mutex::new((0..total).map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..limit.clamp(1, total.max(1)) {
            scope.spawn(|| {
                loop {
                    let next = queue.lock().unwrap_or_else(|p| p.into_inner()).next();
                    let Some((index, item)) = next else {
                        break;
                    };
                    let result = run(item);
                    done.lock().unwrap_or_else(|p| p.into_inner())[index] = Some(result);
                }
            });
        }
    });
    done.into_inner()
        .unwrap_or_else(|p| p.into_inner())
        .into_iter()
        .flatten()
        .collect()
}

/// Send `outgoing` to a chat already resolved to `peer` (with its local session when it is on this
/// computer): one envelope, one receipt.
pub(super) fn send_to_peer(
    store: &Store,
    me: &Identity,
    from: &Caller,
    peer: Peer,
    known: Option<LocalSession>,
    outgoing: Outgoing<'_>,
    within: Within<'_>,
) -> Result<SendOutcome, ChatError> {
    let Outgoing {
        text,
        notify,
        attachment,
        id,
    } = outgoing;
    let Within {
        verdict,
        from_chat,
        even_if_stale,
    } = within;
    let mut env = outgoing_envelope(store, me, from, &peer, text, attachment, id, from_chat)?;
    env.even_if_stale = even_if_stale;
    env.notify = notify;
    if notify && let Some(detail) = notify_refusal(store, &peer) {
        return Ok(SendOutcome {
            msg_id: env.id,
            to: peer,
            status: ReceiptState::Unsupported.as_str().to_string(),
            detail,
        });
    }
    if is_self_peer(&peer) {
        let delivery = trace::start(store, id, "delivery.local");
        let receipt = deliver_self(store, &env);
        delivery.finish(receipt.state.as_str());
        return Ok(SendOutcome {
            msg_id: env.id,
            to: peer,
            status: receipt.state.as_str().to_string(),
            detail: receipt.detail,
        });
    }
    if peer.local {
        let session = match known {
            Some(session) => session,
            None => roster::local_sessions(store)
                .into_iter()
                .find(|s| s.id == peer.session)
                .ok_or_else(|| ChatError::NotFound(peer.display.clone()))?,
        };
        let delivery = trace::start(store, id, "delivery.local");
        // This command's own proof of its sending chat goes with the delivery; whichever process
        // completes it (the hub, for a Claude chat) binds it once the message is kept.
        // A group send read the proof where the caller was proved (`FromChat`).
        let proof = from_chat
            .and_then(|chat| chat.sender.clone())
            .filter(|_| env.verified && env.from.session == from.id)
            .or_else(|| local_sender_proof(&env));
        let receipt = deliver_here_within(
            store,
            &session,
            &env,
            from.reply_socket.as_deref(),
            verdict,
            proof.as_ref(),
        );
        delivery.finish(receipt.state.as_str());
        if receipt.state != ReceiptState::Refused {
            store.note_sent(receipt.state.as_str());
        }
        return Ok(SendOutcome {
            msg_id: env.id,
            to: peer,
            status: receipt.state.as_str().to_string(),
            detail: receipt.detail,
        });
    }
    let link = links::find(store, &peer.device)
        .ok_or_else(|| ChatError::NotFound(format!("no link named {}", peer.device)))?;
    trace::remote(store, id, &link.device);
    let delivery = trace::start(store, id, "delivery.remote");
    let env = seal(store, &link, env);
    let started = std::time::Instant::now();
    // One chat of a group send asks the other computer for the same short verdict wait.
    let (posted, trace) = if group_verdict(verdict) {
        links::post_traced_within(store, &link, &env, verdict)
    } else {
        links::post_traced_in(store, &link, &env)
    };
    // One `chat.send` line in the hub log for every send to another computer, whatever came back
    // (#500). No message text, title or address.
    let state = match &posted {
        Ok(receipt) => ReceiptState::parse(receipt["status"].as_str().unwrap_or(""))
            .unwrap_or(ReceiptState::Unknown)
            .as_str()
            .to_string(),
        Err(_) => "error".to_string(),
    };
    sendlog::record(&sendlog::SendRecord {
        device: link.device.clone(),
        transport: trace.transport.to_string(),
        fallback: trace.fallback,
        state,
        error_code: trace.mesh_error.clone().unwrap_or_default(),
        duration_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
    });
    delivery.finish(match &posted {
        Ok(_) => "ok",
        Err(_) => "error",
    });
    let receipt = posted.map_err(ChatError::Delivery)?;
    let status = ReceiptState::parse(receipt["status"].as_str().unwrap_or(""));
    if status != Some(ReceiptState::Refused) {
        store.note_sent(status.unwrap_or(ReceiptState::Unknown).as_str());
    }
    Ok(SendOutcome {
        msg_id: env.id,
        to: peer,
        status: status.unwrap_or(ReceiptState::Unknown).as_str().to_string(),
        detail: receipt["detail"].as_str().unwrap_or("").to_string(),
    })
}

/// A linked computer posted an envelope here (`<cli> chat post`): put it
/// into the chat it names. Refused while Chat is off, when the envelope
/// is older than 24 hours, when it names this computer as its sender (a post only comes from
/// another computer, so that is a local process posting in this computer's name), and when
/// its id was already received (the same content again is a duplicate, other content under
/// the same id a conflict). Anything else is delivered; its sender is shown as verified only
/// when its link's key signed it (`origin_of`). A duplicate the chat's delivery record has (a
/// post retried after its receipt came too late) is answered with the receipt it got the first
/// time, so the sender gets a definite answer and the chat gets it once.
pub fn receive(store: &Store, env: &Envelope) -> Receipt {
    receive_within(store, env, None)
}

/// `receive` for a post a CLI process took (`<cli> chat post`, which a sender's ssh retry runs).
/// With the hub running here the whole receive is handed to it (control op `hub::RECEIVE`), where
/// the chat comes from the scan lane's snapshot or a bounded lookup of that one chat. Here, with
/// no scan lane, `hub::local_chat` sweeps every chat with no bound, and on a large chat folder that
/// outlasted the sender's `links::REMOTE_TIMEOUT` (pulse#852). Every check runs once, in the hub;
/// nothing is checked or journaled here. A hub that claimed the post and does not answer within
/// `HUB_RECEIVE_WAIT` is `unknown` (send it again): the receive still runs to the end there, and
/// a repeat of the id is answered from its journal and the chat's delivery record, so the chat
/// gets it once. The receive runs here as before, sweeping, whenever the hub ran none of it: no
/// hub, Chat off, a hub that cannot find the chat (`hub::RECEIVE_LOCALLY`: an idle Desktop chat
/// its last sweep did not list, or none yet), a hub that does not know the op, a request that was
/// never written, or one withdrawn unclaimed (`control::is_withdrawn`: a dead hub or a stalled
/// reader). A request the hub took at the last moment is `unknown`, as it may run there.
pub fn receive_posted(store: &Store, env: &Envelope) -> Receipt {
    if hub::is_hub_process() || !store.chat_enabled() || !control::hub_running(store) {
        return receive(store, env);
    }
    let started = std::time::Instant::now();
    let handoff = trace::start(store, &env.id, "receiver.hub_handoff");
    let args = json!({"envelope": links::encode_envelope(env)});
    let answer = control::call(store, hub::RECEIVE, args, HUB_RECEIVE_WAIT);
    let unknown = |detail: String| Receipt {
        msg_id: env.id.clone(),
        session: env.to.session.clone(),
        ..Receipt::unknown(detail)
    };
    // `None`: the hub ran none of the receive, so it runs here.
    let (receipt, outcome) = match answer {
        Ok(reply) if reply["ok"].as_bool() == Some(true) && reply[hub::RECEIVE_LOCALLY] == true => {
            (None, "not_found_in_hub")
        }
        Ok(reply) if reply["ok"].as_bool() == Some(true) => (
            Some(Receipt {
                msg_id: reply["msg_id"].as_str().unwrap_or(&env.id).to_string(),
                session: env.to.session.clone(),
                state: reply["status"]
                    .as_str()
                    .and_then(ReceiptState::parse)
                    .unwrap_or(ReceiptState::Unknown),
                detail: reply["detail"].as_str().unwrap_or("").to_string(),
            }),
            // A hub from before `receive` answers Chat off and busy before it reads the op.
            if reply["receipt"].as_bool() == Some(true) {
                "received"
            } else {
                "answered_before_op"
            },
        ),
        Ok(reply)
            if reply["error"]
                .as_str()
                .is_some_and(|e| e.starts_with(hub::UNKNOWN_REQUEST)) =>
        {
            (None, "old_hub")
        }
        Ok(reply) => (
            Some(unknown(reply["error"].as_str().map_or_else(
                || brand::branded("@product@ refused"),
                str::to_string,
            ))),
            "hub_error",
        ),
        // The hub claimed the post and is still receiving it: its outcome is not known here. It
        // runs to the end in the hub, whose late `delivered` update is a device-link receive's
        // (`receive_found`: a repeat sends none unless it waited out `REPEAT_WAIT`).
        Err(e) if control::is_accepted(&e) => (
            Some(unknown(brand::branded(&format!(
                "@product@ here has the message and did not finish receiving it within {} s; it \
                 reaches the chat at most once, so sending it again is safe.",
                HUB_RECEIVE_WAIT.as_secs()
            )))),
            "no_answer",
        ),
        // Never claimed and withdrawn: the hub did nothing with it.
        Err(e) if control::is_withdrawn(&e) => (None, "unclaimed"),
        // Taken at the last moment: it may still run in the hub.
        Err(e) if control::is_unknown_outcome(&e) => (
            Some(unknown(format!("{e} Send the message again."))),
            "claimed_late",
        ),
        // The request was never written (the hub stopped meanwhile, or its folder failed).
        Err(_) => (None, "not_handed"),
    };
    handoff.finish(receipt.as_ref().map_or(outcome, |r| r.state.as_str()));
    // The receive itself is logged where it ran (`chat.receive`, `process` `hub` or `cli`); this
    // line ties the CLI process's answer to it. Fixed words and numbers only.
    sendlog::event(
        if receipt
            .as_ref()
            .is_some_and(|r| matches!(r.state, ReceiptState::Unknown))
        {
            rightkit_logs::Level::Warn
        } else {
            rightkit_logs::Level::Info
        },
        "chat.receive.handoff",
        json!({
            "state": receipt.as_ref().map_or("local", |r| r.state.as_str()),
            "outcome": outcome,
            "durationMs": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            "pid": std::process::id(),
        }),
    );
    receipt.unwrap_or_else(|| receive(store, env))
}

/// `receive`, with the verdict wait a group send's device-link post asked for (`verdict_ms`,
/// `receiver_verdict`): the chat here is then reported `queued` past that wait, so one slow
/// chat on this computer does not hold the sender.
pub fn receive_within(store: &Store, env: &Envelope, verdict_ms: Option<u64>) -> Receipt {
    receive_found(store, env, verdict_ms, None)
}

/// `receive_within` for a chat the caller already found (`hub::receive_request`, which looks it
/// up before it takes the post); `None` looks it up here.
pub(crate) fn receive_found(
    store: &Store,
    env: &Envelope,
    verdict_ms: Option<u64>,
    found: Option<LocalSession>,
) -> Receipt {
    let verdict = receiver_verdict(verdict_ms);
    let started = std::time::Instant::now();
    let mut repeat = false;
    if let Some(link) = sender_link(store, env) {
        let trusted_mesh = !env.mesh.is_empty() && env.mesh == env.from.device_id && env.mesh_owner;
        if trusted_mesh || signing_link(store, &link, env).is_some() {
            trace::remote(store, &env.id, &link.device);
        }
    }
    let acceptance = trace::start(store, &env.id, "receiver.accept");
    let mut reason = "";
    let receipt = receive_inner(store, env, found, &mut repeat, &mut reason, verdict);
    acceptance.finish(receipt.state.as_str());
    let took_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    // The sender stops waiting 15 s after its first attempt and, after a redial, 45 s in all, and
    // is then told `unknown`. A delivery that ran that long also sends the sender a
    // `delivered` update, so it sees the message arrived and does not send it again. A repeat
    // took the first attempt's receipt unless it ran as long as the redial wait itself.
    let late = !repeat || took_ms >= u64::try_from(REPEAT_WAIT.as_millis()).unwrap_or(u64::MAX);
    if late {
        receipts::late_delivered(store, &env.to.session, env, receipt.state, took_ms);
    }
    // One line per inbound chat post on the receiving computer: the outcome and
    // how long it took, so a message that arrived late can be matched to the sender's `unknown`.
    // Fixed words and numbers only: no text, title, session id or sender name.
    sendlog::event(
        if matches!(receipt.state, ReceiptState::Unknown) {
            rightkit_logs::Level::Warn
        } else {
            rightkit_logs::Level::Info
        },
        "chat.receive",
        json!({
            "state": receipt.state.as_str(),
            // A refusal's reason, and `lookup_timeout` for an `unknown` whose chat could not be
            // looked up in time.
            "reason": (receipt.state == ReceiptState::Refused || reason == "lookup_timeout")
                .then_some(reason),
            "repeat": repeat,
            "durationMs": took_ms,
            "lateReceipt": late
                && took_ms >= receipts::LATE_AFTER_MS
                && matches!(
                    receipt.state,
                    ReceiptState::Delivered | ReceiptState::Queued | ReceiptState::Held
                ),
            "pid": std::process::id(),
            // `hub` when the hub received it (the device link, or a post a CLI process handed
            // over, `receive_posted`), `cli` when a CLI process did, with no hub to hand it to.
            "process": if hub::is_hub_process() { "hub" } else { "cli" },
        }),
    );
    receipt
}

/// The delivery record's word on `env` for chat `session`, after waiting (until `until`, which
/// `receive_inner` derives once from `REPEAT_WAIT` for both waits) for a delivery of the same id
/// that is still running. The sender's redial of a slow first attempt (C-D3) lands here: it gets
/// the first attempt's real receipt, not "being delivered".
pub(super) fn settled_delivery(
    store: &Store,
    session: &str,
    env: &Envelope,
    until: std::time::Instant,
) -> store::Delivery {
    let waiting = trace::start(store, &env.id, "receiver.repeat_wait");
    loop {
        let seen = store.peek_delivery(session, env);
        if !matches!(seen, store::Delivery::InProgress { .. }) || std::time::Instant::now() >= until
        {
            waiting.finish(if matches!(seen, store::Delivery::InProgress { .. }) {
                "pending"
            } else {
                "settled"
            });
            return seen;
        }
        std::thread::sleep(REPEAT_POLL);
    }
}

/// The verdict wait a post asked for, held between 1 s and `HUB_VERDICT_WAIT`;
/// `HUB_VERDICT_WAIT` when it asked for none.
pub(super) fn receiver_verdict(verdict_ms: Option<u64>) -> Duration {
    verdict_ms.map_or(HUB_VERDICT_WAIT, |ms| {
        Duration::from_millis(ms).clamp(Duration::from_secs(1), HUB_VERDICT_WAIT)
    })
}

pub(super) fn receive_inner(
    store: &Store,
    env: &Envelope,
    found: Option<LocalSession>,
    repeat: &mut bool,
    reason: &mut &'static str,
    verdict: Duration,
) -> Receipt {
    let refuse = |detail: &str| Receipt {
        msg_id: env.id.clone(),
        session: env.to.session.clone(),
        ..Receipt::refused(detail)
    };
    *reason = "delivery";
    if let Some(off) = chat_off(store, &env.id, &env.to.session) {
        *reason = "chat_off";
        return off;
    }
    if envelope::now_ms().saturating_sub(env.ts) > ENVELOPE_MAX_AGE_MS {
        *reason = "expired";
        return refuse("expired");
    }
    if claims_this_computer(store, env) {
        *reason = "own_sender";
        return refuse(&brand::branded(
            "a post names this computer as its sender; posts come only from linked computers \
             (use `@cli@ chat send` here)",
        ));
    }
    if let Some(detail) = forged_sender_detail(store, env) {
        *reason = "forged_sender";
        return refuse(&detail);
    }
    // In the hub the target comes from the scan lane's snapshot, and a lookup of that one chat
    // (at most `LOOKUP_WAIT`) only when the snapshot does not list it; never a sweep. Every
    // delivery used to sweep every chat folder itself (on the Dell ~7 GB), so under a disk stall a
    // burst of deliveries queued behind sweeps that took minutes. A post a CLI process took is
    // received in the hub when one runs (`receive_posted`), which found the chat before it took
    // the post (`found`); with none, it sweeps for itself.
    let found = match found.or_else(|| return_address::stand_in(store, &env.to.session)) {
        Some(session) => Ok(Some(session)),
        None => {
            let lookup = trace::start(store, &env.id, "receiver.lookup");
            let found = hub::local_chat(
                store,
                &env.to.session,
                roster::LOOKUP_WAIT,
                hub::ChatId::Session,
            );
            lookup.finish(match &found {
                Ok(Some(_)) => "ok",
                Ok(None) => "not_found",
                Err(roster::LookupTimedOut) => "timed_out",
            });
            found
        }
    };
    let session = match found {
        Ok(Some(session)) => session,
        Ok(None) => {
            *reason = "chat_gone";
            return match stopped_claude_chat(store, &env.to.session) {
                Some(last_active) => {
                    *reason = "chat_stopped";
                    stopped::keep_post(store, env, last_active, envelope::now_ms())
                }
                None => refuse("That chat isn't open on this computer any more."),
            };
        }
        // Whether the chat is open is not known: `unknown` (send again), never `refused`.
        Err(roster::LookupTimedOut) => {
            *reason = "lookup_timeout";
            return Receipt {
                msg_id: env.id.clone(),
                session: env.to.session.clone(),
                ..Receipt::unknown(
                    "This computer could not look the chat up in time; send the message again.",
                )
            };
        }
    };
    let session = &session;
    let repeat_until = std::time::Instant::now() + REPEAT_WAIT;
    let turn_wait = trace::start(store, &env.id, "receiver.turn_wait");
    let turn = receiving_turn(&session.id, env, repeat_until);
    turn_wait.finish(if turn.is_some() { "taken" } else { "timed_out" });
    let journal = store.journal_seen(store::origin_key(env), &env.id, &store::payload_hash(env));
    qa_pause("after_journal");
    let seen_before = match journal {
        // The journal keys by origin, and a sender's ssh retry carries another origin than its
        // device-link attempt with the same id (pulse#852): the chat's own delivery record,
        // keyed by id and payload, says whether this is a repeat of a delivery in flight or done.
        store::Seen::New => !matches!(store.peek_delivery(&session.id, env), store::Delivery::New),
        store::Seen::Duplicate => true,
        store::Seen::Conflict => {
            *reason = "id_conflict";
            return refuse("message id reused with different content");
        }
        // The message could not be recorded, so it was not accepted: sending the same id again is safe.
        // It is `unknown` (exit 3, one resend allowed), not `refused` (exit 2, "do not retry").
        store::Seen::Unavailable => {
            return Receipt::unknown(brand::branded(
                "@product@ could not record the message on this computer, so it was not delivered; send it again.",
            ));
        }
    };
    if seen_before {
        *repeat = true;
        match settled_delivery(store, &session.id, env, repeat_until) {
            // The id was seen but the chat has no record of it: the first attempt was never kept
            // (it was refused or failed before the chat or its inbox had it), or is queued in the
            // hub and has not begun. Refusing it as a "duplicate" told the sender nothing was
            // wrong while nothing was delivered. `deliver_once` is the at-most-once gate (it marks
            // the id in progress under one lock), so delivering here cannot reach the chat twice.
            store::Delivery::New => {}
            seen => return repeat_receipt(env, &session.id, seen),
        }
    }
    let delivery = trace::start(store, &env.id, "receiver.delivery");
    // A post received from another computer (or a repeat of one): never a local sender's proof.
    let mut receipt = deliver_here_within(store, session, env, None, verdict, None);
    delivery.finish(receipt.state.as_str());
    // Two attempts at the same id that did not take turns (they ran in two processes, or the turn
    // wait ran out) can both look before either claimed the chat's delivery record (pulse#852):
    // the one that lost the claim in `deliver_once` pushed nothing and got the first's record.
    // That holds for an attempt already counted a repeat too (the journal had the id, the
    // delivery record did not yet): what decides is this attempt's own claim. It waits for the
    // first delivery's receipt below and is not counted.
    let lost = lost_the_claim(&receipt);
    if lost {
        *repeat = true;
    }
    // A repeat that raced the first delivery (it had not marked the id in progress when this one
    // looked) is told "being delivered right now"; wait for the first to finish and give its receipt.
    // It waits only when the first delivery is still running (an `Unknown` for any other reason
    // is final: waiting would only spend the sender's redial wait), and only for what is left of
    // the one `REPEAT_WAIT` budget the first wait started.
    let mut taken_from_first = lost;
    if *repeat && receipt.state == ReceiptState::Unknown {
        let mut seen = store.peek_delivery(&session.id, env);
        if matches!(seen, store::Delivery::InProgress { .. }) {
            seen = settled_delivery(store, &session.id, env, repeat_until);
        }
        if matches!(seen, store::Delivery::Done { .. }) {
            receipt = repeat_receipt(env, &session.id, seen);
            taken_from_first = true;
        }
    }
    // The first delivery counts itself; a repeat counts only a delivery it made itself (the first
    // attempt was never kept), never an answer it took from the first.
    let counted = !taken_from_first && !(*repeat && receipt.state == ReceiptState::Unknown);
    if receipt.state != ReceiptState::Refused && counted {
        store.note_received(receipt.state.as_str());
    }
    receipt
}
