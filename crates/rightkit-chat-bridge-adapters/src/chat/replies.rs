use super::continuity;
use super::*;

/// Whether every registry file in `configs` naming the session `id` belongs to a process that is
/// gone. Anything that cannot be read or compared is `false`.
pub fn registered_processes_gone(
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
pub fn lone_claude_transcript(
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
pub fn stopped_claude_chat(store: &Store, id: &str) -> Option<u64> {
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

/// Whether the process of a chat between sessions has exited, or its pid is another's now.
fn process_gone((pid, start): &(u32, String)) -> bool {
    !roster::pid_running(*pid)
        || super::deliver_claude::start_identity(*pid, Some(start), None) == Some(false)
}

/// Hand messages kept for stopped chats to those that run again (`sessions`), and drop the
/// expired ones. The hub's delivery pass calls this.
pub fn release_stopped(store: &Store, sessions: &[LocalSession]) {
    if !store.chat_enabled() {
        return;
    }
    let dirs: Vec<std::path::PathBuf> = super::deliver_claude::sessions_dirs()
        .into_iter()
        .map(|(dir, _)| dir)
        .collect();
    stopped::release(
        store,
        envelope::now_ms(),
        |held| {
            // `sessions` may be older than a `/clear`: such a row is no chat to push to.
            let claude = || {
                sessions.iter().filter(|s| {
                    s.kind == "claude"
                        && s.liveness != "stale"
                        && !continuity::between(s)
                        && !continuity::moved(s, &dirs)
                })
            };
            // For a chat that was between sessions, the chat its process lists now; its old id
            // counts only once that process is gone (the same conversation resumed).
            let by_process = held.process.as_ref().and_then(|process| {
                claude().find(|s| continuity::process_of(s).as_ref() == Some(process))
            });
            by_process
                .or_else(|| {
                    let other_may_run = held.process.as_ref().is_some_and(|p| !process_gone(p));
                    claude().find(|s| !other_may_run && s.id == held.session)
                })
                .cloned()
        },
        |held| held.process.as_ref().is_some_and(process_gone),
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
pub fn offline_claude_reply_target(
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

/// Keep a reply for the Claude chat `target` (`offline_claude_reply_target`), once: the envelope
/// is built as every send builds it (`outgoing_envelope`), and the receipt is `held` only after
/// the write. While a hub runs, the reply is held as a post for a stopped chat is
/// (`stopped::keep_post`): the hub hands it over once when the chat with that id is back. With no
/// hub nothing would hand it over, so it goes to that chat's own inbox (`deliver_once`,
/// `Store::append_inbox`) for `<cli> chat inbox`.
pub fn send_offline_reply(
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
    let env = outgoing_envelope(crate::chat::EnvelopeAsk {
        store,
        me,
        from,
        peer: &peer,
        text,
        attachment: None,
        id,
        from_chat: None,
    })?;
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
    let keep_in_inbox = || {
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
    };
    let receipt = if control::hub_running(store) {
        // The chat was proven stopped just above, so its idle age does not refuse the reply.
        let now = envelope::now_ms();
        stopped::keep_post(store, &env, now, now)
    } else {
        deliver_once(store, target, &env, keep_in_inbox)
    };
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

/// `<link>:<uuid>` for a chat the linked computer does not list: with `--even-if-stale` the send
/// is posted by id, and that computer keeps it if the chat is only stopped.
pub fn unlisted_linked_chat(store: &Store, to: &str) -> Option<Peer> {
    let (device, session) = to.trim().split_once(':')?;
    let session = session.strip_prefix("claude:").unwrap_or(session);
    let link = links::find(store, device)?;
    (session.len() == 36 && exact_local_id(session) == Some(session))
        .then(|| reply_peer(&link, session))
}

/// The chat `session` on the linked computer `link`, addressed by its id alone (a reply).
pub fn reply_peer(link: &links::Link, session: &str) -> Peer {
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
        former: Vec::new(),
    }
}

/// The sender's receipt for a `--file` send: the files were transferred before the message, so a
/// receipt that says only the message's state says nothing about them (#592). The saved path is
/// known only on the receiving computer, so it is not repeated here: the message there names it.
pub fn with_file_receipt(mut outcome: SendOutcome, files: u32, bytes: u64) -> SendOutcome {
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
pub fn file_receipt_line(state: ReceiptState, files: u32, bytes: u64) -> Option<String> {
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
pub fn attachment_paths(files: &[std::path::PathBuf]) -> Result<(Vec<String>, u64), ChatError> {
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

/// `run` over every item, on at most `limit` threads at once; the results in `items`' order.
pub fn run_bounded<T, R, F>(items: Vec<T>, limit: usize, run: F) -> Vec<R>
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
pub fn send_to_peer(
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
    let mut env = outgoing_envelope(crate::chat::EnvelopeAsk {
        store,
        me,
        from,
        peer: &peer,
        text,
        attachment,
        id,
        from_chat,
    })?;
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

/// The delivery record's word on `env` for chat `session`, after waiting (until `until`, which
/// `receive_inner` derives once from `REPEAT_WAIT` for both waits) for a delivery of the same id
/// that is still running. The sender's redial of a slow first attempt (C-D3) lands here: it gets
/// the first attempt's real receipt, not "being delivered".
pub fn settled_delivery(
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
pub fn receiver_verdict(verdict_ms: Option<u64>) -> Duration {
    verdict_ms.map_or(HUB_VERDICT_WAIT, |ms| {
        Duration::from_millis(ms).clamp(Duration::from_secs(1), HUB_VERDICT_WAIT)
    })
}
