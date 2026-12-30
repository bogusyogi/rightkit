use super::*;

/// Every Claude `sessions` folder the host app reads, each with its profile label: this
/// process's own (`sessions_dir`), the account's `~/.claude` when this process runs in a
/// profile, and, while `claudeProfiles` is on (the default), each
/// `<account home>/ClaudeProfiles/*/.claude` and `.../*/claude-config` plus the folders listed in `claudeHomes`.
/// Duplicates (the same folder reached twice) are listed once.
/// `sessions_dirs_now`, remembered for 30 s per (account, own config): the chat list is rebuilt every
/// few seconds and re-reading every profile folder each time was a large share of the Dell
/// engine's idle CPU. A new profile shows up within 30 s.
pub fn sessions_dirs() -> Vec<(PathBuf, Option<String>)> {
    type Key = (PathBuf, PathBuf);
    type Dirs = Vec<(PathBuf, Option<String>)>;
    static CACHE: std::sync::Mutex<Option<(Key, Instant, Dirs)>> = std::sync::Mutex::new(None);
    let key = (crate::chat::account_home(), sessions_dir());
    if let Ok(cache) = CACHE.lock()
        && let Some((cached, at, dirs)) = cache.as_ref()
        && *cached == key
        && at.elapsed() < Duration::from_secs(30)
    {
        return dirs.clone();
    }
    let dirs = sessions_dirs_now();
    if let Ok(mut cache) = CACHE.lock() {
        *cache = Some((key, Instant::now(), dirs.clone()));
    }
    dirs
}

pub fn sessions_dirs_now() -> Vec<(PathBuf, Option<String>)> {
    let own = sessions_dir();
    let account = crate::chat::account_home();
    // An explicit `$CLAUDE_CONFIG_DIR` outside the account's profiles (a test fixture) names the one
    // Claude config this process works with. One inside `ClaudeProfiles` is a real second profile (the
    // Dell's Claude B), which must still see the account's other chats.
    if crate::chat::env_folder("CLAUDE_CONFIG_DIR").is_some()
        && !own.starts_with(account.join("ClaudeProfiles"))
    {
        return vec![(own, None)];
    }
    let mut listed: Vec<PathBuf> = Vec::new();
    let mut configs: Vec<PathBuf> = Vec::new();
    if let Some(parent) = own.parent() {
        configs.push(parent.to_path_buf());
    }
    let store = Store::open_default().ok();
    if store.as_ref().is_none_or(Store::claude_profiles) {
        configs.push(account.join(".claude"));
        if let Ok(listing) = std::fs::read_dir(account.join("ClaudeProfiles")) {
            let mut found: Vec<PathBuf> = listing
                .flatten()
                // Found by scanning, not by name: any folder in a profile that is a Claude config
                // (`is_claude_config`) (`.claude` when HOME points at the profile, the Mac's Claude B;
                // `claude-config` when CLAUDE_CONFIG_DIR does, the Dell's).
                .filter_map(|e| std::fs::read_dir(e.path()).ok())
                .flat_map(|inner| inner.flatten().map(|c| c.path()))
                .filter(|p| is_claude_config(p))
                .collect();
            found.sort();
            configs.extend(found);
        }
        if let Some(store) = &store {
            listed = store.claude_homes();
            configs.extend(listed.iter().cloned());
        }
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut out = Vec::new();
    for config in configs {
        let key = std::fs::canonicalize(&config).unwrap_or_else(|_| config.clone());
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let label = profile_of(&config, &account, &listed);
        out.push((config.join("sessions"), label));
    }
    // The Claude Desktop account-switcher slots (A/C, `docs/claude-account-switch.md`) run Claude
    // Code from Claude's default data folder or a slot's own folder, so a chat in a slot can have
    // its session record there and not in `~/.claude`. Each such folder is looked in for a
    // Claude config; the slot's name labels a chat found in its own folder.
    if store.as_ref().is_none_or(Store::claude_profiles) {
        for (root, label) in desktop_slot_roots(&account) {
            for config in claude_configs_in(&root) {
                let key = std::fs::canonicalize(&config).unwrap_or_else(|_| config.clone());
                if seen.contains(&key) {
                    continue;
                }
                seen.push(key);
                out.push((config.join("sessions"), label.clone()));
            }
        }
        // Chats found from their running process: the folder a live Claude's own
        // HOME / CLAUDE_CONFIG_DIR names, wherever that profile lives, with no list of
        // folders to keep. Folders above stay for chats that are not running.
        for config in running_claude_scan().configs {
            let key = std::fs::canonicalize(&config).unwrap_or_else(|_| config.clone());
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            let label = profile_of(&config, &account, &listed).or_else(|| scanned_label(&config));
            out.push((config.join("sessions"), label));
        }
    }
    out
}

/// Claude Desktop's data folders that can hold Claude Code session records: its default folder
/// (`~/Library/Application Support/Claude` on a Mac, `%APPDATA%\Claude` on Windows, no label) and
/// each account-switcher slot's own folder under the host app's state (`.../the host app/claude-desktop/<slot>`,
/// labelled with the slot's name). The same places `claude_desktop.rs` starts Desktop with.
pub fn desktop_slot_roots(account: &Path) -> Vec<(PathBuf, Option<String>)> {
    #[cfg(target_os = "macos")]
    let (main, slots) = {
        let support = account.join("Library").join("Application Support");
        (
            Some(support.join("Claude")),
            rightkit_app_host::state_root().map(|root| root.join("claude-desktop")),
        )
    };
    #[cfg(windows)]
    let (main, slots) = {
        let _ = account;
        // `home::env_var`, not the raw variables: from a Claude B shell they point into
        // ClaudeProfiles, which would list B's folder as Desktop's own.
        (
            crate::chat::app_data_folder().map(|a| a.join("Claude")),
            rightkit_app_host::state_root().map(|root| root.join("claude-desktop")),
        )
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let (main, slots): (Option<PathBuf>, Option<PathBuf>) = {
        let _ = account;
        (None, None)
    };
    let mut roots: Vec<(PathBuf, Option<String>)> = Vec::new();
    roots.extend(main.map(|m| (m, None)));
    if let Some(listing) = slots.and_then(|s| std::fs::read_dir(s).ok()) {
        let mut found: Vec<PathBuf> = listing
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.path())
            .collect();
        found.sort();
        for dir in found {
            let label = dir
                .file_name()
                .and_then(|n| n.to_str())
                .map(profile_label)
                .filter(|l| !l.is_empty());
            roots.push((dir, label));
        }
    }
    roots
}

/// Every Claude Desktop data folder that can hold Code chat records, as
/// `(folder, profile label, is Desktop's default folder)`: the default folder, each
/// account-switcher slot's, and the data folder of each second profile under `ClaudeProfiles`
/// (found by scanning: `<profile>/Library/Application Support/Claude` on a Mac,
/// `<profile>/AppData/Roaming/Claude` on Windows, with the profile's own `home` folder tried
/// too). Only the default folder's Desktop takes the `claude://` link a wake uses.
pub fn desktop_chat_roots() -> Vec<(PathBuf, Option<String>, bool)> {
    let account = crate::chat::account_home();
    let mut out: Vec<(PathBuf, Option<String>, bool)> = desktop_slot_roots(&account)
        .into_iter()
        .map(|(root, label)| {
            let main = label.is_none();
            (root, label, main)
        })
        .collect();
    if let Ok(listing) = std::fs::read_dir(account.join("ClaudeProfiles")) {
        let mut profiles: Vec<PathBuf> = listing.flatten().map(|e| e.path()).collect();
        profiles.sort();
        for profile in profiles.into_iter().filter(|p| p.is_dir()) {
            let label = profile
                .file_name()
                .and_then(|n| n.to_str())
                .map(profile_label)
                .filter(|l| !l.is_empty());
            for base in [profile.clone(), profile.join("home")] {
                for data in [
                    base.join("Library")
                        .join("Application Support")
                        .join("Claude"),
                    base.join("AppData").join("Roaming").join("Claude"),
                ] {
                    if data.join("claude-code-sessions").is_dir()
                        && !out.iter().any(|(r, _, _)| *r == data)
                    {
                        out.push((data, label.clone(), false));
                    }
                }
            }
        }
    }
    out
}

/// The live messaging socket of a Claude chat whose key file could not be used, for a
/// delivery straight to it. Only for `OpenError::KeyFileUnusable`: never when the registry names
/// a different session for the pid, is missing, has no socket or a different start. Only off
/// Windows, where the socket takes the message without the key token that Windows checks. Only
/// while the `chatSocketFallback` switch is on (default on). The registry is read again here and
/// must still name this session for the pid, and the live process's start must be provably the
/// one the roster listed (`start_identity` must say `true`, so an unrecorded or unreadable start
/// is never taken; in practice that is the Mac). The log names the pid and why the key was
/// refused, with no message text and no token. `None` otherwise, and the refusal stands.
pub fn live_socket_fallback(
    session: &LocalSession,
    pid: u32,
    socket: &str,
    refusal: &str,
) -> Option<String> {
    if cfg!(windows) || session.kind != "claude" || socket.is_empty() {
        return None;
    }
    if !Store::open_default().ok()?.socket_fallback() {
        return None;
    }
    let start = text_of(&session.raw["procStart"]);
    let domain = text_of(&session.raw["pidDomain"]);
    // Re-confirm the registry now: a file for this pid that names this session, the same socket
    // and a start that does not differ. A different session id for the pid (after /clear or
    // /resume) or an unreadable registry never passes.
    let confirmed = sessions_dirs().into_iter().any(|(dir, _)| {
        read_json(&dir.join(format!("{pid}.json"))).is_some_and(|info| {
            info["sessionId"].as_str() == Some(session.id.as_str())
                && info["messagingSocketPath"].as_str() == Some(socket)
                && match (&start, text_of(&info["procStart"])) {
                    (Some(want), Some(have)) => *want == have,
                    _ => true,
                }
        })
    });
    if !confirmed {
        return None;
    }
    if start_identity(pid, start.as_deref(), domain.as_deref()) != Some(true) {
        return None;
    }
    super::super::sendlog::event(
        rightkit_logs::Level::Info,
        "chat.claude.socket_fallback",
        json!({
            "pid": pid,
            "refusal": refusal,
        }),
    );
    Some(socket.to_string())
}

/// Validate a session's files against what the roster listed and read what is
/// needed to talk to it. A registry or key file that now describes another session id,
/// start time or pid domain is refused, so a reused pid never receives the message.
pub fn open_session(
    pid: u32,
    expected: &Expected,
) -> Result<Result<SessionFiles, String>, OpenError> {
    let refused = OpenError::Refused;
    // The chat may live in another Claude profile: the folder whose registry file for
    // this pid names the expected session is the one; otherwise the first file found decides.
    let found: Vec<(PathBuf, Value)> = sessions_dirs()
        .into_iter()
        .filter_map(|(dir, _)| read_json(&dir.join(format!("{pid}.json"))).map(|info| (dir, info)))
        .collect();
    let (dir, info) = found
        .iter()
        .position(|(_, info)| info["sessionId"].as_str() == Some(expected.session_id.as_str()))
        .or(if found.is_empty() { None } else { Some(0) })
        .map(|i| found[i].clone())
        .ok_or_else(|| refused(shim::gone("This chat is no longer running.")))?;
    let changed = || {
        refused(shim::gone(
            "That chat's process now belongs to a different session.",
        ))
    };
    if info["sessionId"].as_str() != Some(expected.session_id.as_str()) {
        return Err(changed());
    }
    let info_start = text_of(&info["procStart"]);
    if let (Some(want), Some(have)) = (&expected.start, &info_start)
        && want != have
    {
        return Err(changed());
    }
    let protocol = info["peerProtocol"].as_u64().unwrap_or(0);
    if protocol != PEER_PROTOCOL {
        return Ok(Err(super::super::brand::branded(&format!(
            "This chat speaks messaging protocol {protocol}; @product@ speaks {PEER_PROTOCOL}."
        ))));
    }
    let socket = info["messagingSocketPath"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| refused(shim::gone("This chat has no messaging socket.")))?
        .to_string();
    // The key file name carries a hash the host app can't predict. Several generations can coexist
    // for one pid: take the one whose recorded start matches this session's, never just the
    // first filename.
    let start = expected.start.clone().or(info_start);
    let prefix = format!("{pid}.");
    let mut keys: Vec<(PathBuf, Value)> = std::fs::read_dir(&dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".key"))
        })
        .filter_map(|p| read_json(&p).map(|k| (p, k)))
        .collect();
    if keys.is_empty() {
        return Err(OpenError::KeyFileUnusable {
            error: shim::gone("This chat's key file is missing or unreadable."),
            socket,
        });
    }
    let key = match &start {
        Some(start) => {
            keys.retain(|(_, k)| key_start(k).as_deref() == Some(start.as_str()));
            keys.into_iter().next()
        }
        None if keys.len() == 1 => keys.into_iter().next(),
        None => None,
    }
    .map(|(_, k)| k)
    .ok_or_else(|| OpenError::KeyFileUnusable {
        error: shim::gone("This chat's key file is for another generation of the process."),
        socket: socket.clone(),
    })?;
    let key_domain = text_of(&key["pidDomain"]);
    if let (Some(want), Some(have)) = (&expected.domain, &key_domain)
        && want != have
    {
        return Err(changed());
    }
    // With no start recorded in the registry, the key's own recorded start is the only
    // generation evidence: it must still match the live process (a reused pid does not).
    if start.is_none()
        && let Some(recorded) = key_start(&key)
        && start_identity(pid, Some(&recorded), key_domain.as_deref()) == Some(false)
    {
        return Err(changed());
    }
    let token = key["peerToken"]
        .as_str()
        .filter(|t| !t.is_empty())
        .ok_or_else(|| refused(shim::gone("This chat's key file has no token.")))?
        .to_string();
    let domain = expected.domain.clone().or(key_domain);
    if !process_matches(pid, start.as_deref(), domain.as_deref()) {
        return Err(refused(shim::gone(
            "This chat has closed (its process is gone or was replaced).",
        )));
    }
    Ok(Ok(SessionFiles { socket, token }))
}

/// A message for an idle Claude Desktop chat: the chat has no
/// process, so Desktop's own entry is used to start it. `claude://code/continue?session=local_<id>`
/// (the link `claude_chats::reopen` uses) shows the chat, and Desktop starts its CLI with
/// `--resume` without sending it anything. Once its registry file appears the message goes the
/// normal way, and the receipt says the chat was woken. A chat in another Desktop profile cannot
/// be reached by that link: the message is `held` in the chat's inbox until the chat is opened there
/// or `@cli@ chat inbox --ack` releases it.
pub fn wake_idle_desktop(
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
) -> Result<Receipt, ChatError> {
    let store = Store::open_default().ok();
    let began = Instant::now();
    let woken = if store.as_ref().is_some_and(|s| s.claude_wake_idle()) {
        let wait = if store
            .as_ref()
            .is_some_and(super::super::control::hub_running)
        {
            WAKE_WAIT
        } else {
            WAKE_WAIT_DIRECT
        };
        super::super::sendlog::event(
            rightkit_logs::Level::Info,
            "chat.wake.start",
            json!({ "harness": "claude", "waitMs": wait.as_millis() as u64 }),
        );
        wake_idle_desktop_for(session, env, reply_socket, wait)
    } else {
        Ok(shim::held(
            "Waking idle Claude chats is off; the message waits for this chat's next turn.",
        ))
    };
    let state = match &woken {
        Ok(receipt) => receipt.state.as_str(),
        Err(_) => "error",
    };
    super::super::sendlog::event(
        rightkit_logs::Level::Info,
        "chat.wake.outcome",
        json!({
            "harness": "claude",
            "state": state,
            "durationMs": began.elapsed().as_millis() as u64,
        }),
    );
    // A wake that did not deliver leaves the message where the target's next turn reads it: the
    // Claude plugin's hook inbox, not only the generic Chat inbox the caller falls back to (F10).
    // `unknown` is not kept here: the message may have reached the chat.
    let not_delivered = match &woken {
        Ok(receipt) => matches!(
            receipt.state,
            ReceiptState::Unsupported | ReceiptState::Refused | ReceiptState::Held
        ),
        Err(_) => true,
    };
    if not_delivered && codex_hook::claude_hook_seen_recently(&session.id, HOOK_SEEN_WITHIN) {
        let _ = codex_hook::enqueue_claude(&session.id, shim::env_id(env), &agent_text(env));
    }
    woken
}

/// The wake itself: open the chat, wait up to `wait` for its CLI, then deliver the normal way.
pub fn wake_idle_desktop_for(
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
    wait: Duration,
) -> Result<Receipt, ChatError> {
    let store = Store::open_default().ok();
    let span = store
        .as_ref()
        .map(|store| super::super::trace::start(store, &env.id, "claude_wake"));
    let result = wake_idle_desktop_for_inner(session, env, reply_socket, wait);
    if let Some(span) = span {
        span.finish(
            result
                .as_ref()
                .map_or("failed", |receipt| receipt.state.as_str()),
        );
    }
    result
}

pub fn wake_idle_desktop_for_inner(
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
    wait: Duration,
) -> Result<Receipt, ChatError> {
    if session.raw["desktopWakeable"].as_bool() != Some(true) {
        super::super::sendlog::event(
            rightkit_logs::Level::Info,
            "chat.wake.unsupported",
            json!({ "harness": "claude", "reason": "other_profile" }),
        );
        // Kept in the chat inbox, so the state is `held` (what the send ends with), not `unsupported`.
        return Ok(shim::held(&super::super::brand::branded(&format!(
            "This idle chat is in another Claude Desktop profile, which @product@ cannot wake, so the message is held in its Chat inbox. To release it, open the chat in that profile (its hook hands the message over), or have the chat run `@cli@ chat inbox --session {} --ack`. Check later with `@cli@ chat receipt <message id>`.",
            session.id
        ))));
    }
    let Some(host) = session.raw["hostSessionId"].as_str() else {
        super::super::sendlog::event(
            rightkit_logs::Level::Info,
            "chat.wake.unsupported",
            json!({ "harness": "claude", "reason": "no_record" }),
        );
        return Ok(shim::unsupported(
            "This idle chat has no Claude Desktop record.",
        ));
    };
    // Desktop shows one chat at a time and each link replaces the chat shown, so a chat switched
    // away from before its CLI started is not woken: wakes run one at a time, each until its
    // registry file appears or its wait ends (a group send reaches several idle chats at once).
    let mut turn = Some(WAKE_TURN.lock().unwrap_or_else(|p| p.into_inner()));
    if !crate::claude_chats::open_link(host) {
        super::super::sendlog::event(
            rightkit_logs::Level::Info,
            "chat.wake.unsupported",
            json!({ "harness": "claude", "reason": "link_not_taken" }),
        );
        return Ok(shim::unsupported(
            "Claude Desktop did not take the link that wakes this idle chat; the message waits in its Chat inbox.",
        ));
    }
    let until = Instant::now() + wait;
    let mut last: Option<ChatError> = None;
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(500));
        let alive = super::super::roster::live_pids();
        let woken = sessions_dirs().into_iter().find_map(|(dir, _)| {
            super::super::roster::claude_sessions_in(&dir, &alive, true)
                .into_iter()
                .find(|s| s.raw["hostSessionId"].as_str() == Some(host))
        });
        let Some(woken) = woken else { continue };
        turn.take();
        match deliver_via(&woken, env, reply_socket) {
            Ok(receipt) => {
                return Ok(Receipt {
                    detail: format!(
                        "Woke the idle Claude Desktop chat first. {}",
                        receipt.detail
                    )
                    .trim()
                    .to_string(),
                    ..receipt
                });
            }
            // Its registry file can be up a moment before its key file and socket.
            Err(e @ ChatError::SessionGone(_)) => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    if last.is_none() {
        super::super::sendlog::event(
            rightkit_logs::Level::Info,
            "chat.wake.unsupported",
            json!({ "harness": "claude", "reason": "not_started" }),
        );
    }
    match last {
        Some(e) => Err(e),
        None => Ok(shim::unsupported(
            "Woke the idle Claude Desktop chat, but it did not start in time; the message waits in its Chat inbox.",
        )),
    }
}

/// Deliver one envelope to a chat on this computer and report what the chat
/// did with it. `Ok(Receipt::unsupported)` when the chat speaks another
/// protocol version; `Err` when it is gone or turned the host app away.
pub fn deliver(session: &LocalSession, env: &Envelope) -> Result<Receipt, ChatError> {
    deliver_via(session, env, None)
}

/// `deliver`, with `reply_socket` (the sending chat's own messaging socket)
/// as the address the chat replies to instead of a reply-hub socket.
pub fn deliver_via(
    session: &LocalSession,
    env: &Envelope,
    reply_socket: Option<&str>,
) -> Result<Receipt, ChatError> {
    let store = Store::open_default().ok();
    let span = store
        .as_ref()
        .map(|store| super::super::trace::start(store, &env.id, "claude_delivery"));
    let result = deliver_via_inner(session, env, reply_socket);
    if let Some(span) = span {
        span.finish(
            result
                .as_ref()
                .map_or("failed", |receipt| receipt.state.as_str()),
        );
    }
    result
}
