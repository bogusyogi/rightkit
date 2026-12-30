use super::*;

/// The most recently updated threads (newest first, at most `limit`), or why they
/// can't be listed. After a read failure the last good list for the same database is
/// returned (see `codex_discovery_status` for its age and the error).
pub fn try_list_threads(limit: usize) -> Result<Vec<CodexThread>, DiscoveryError> {
    // `DISCOVERY` is locked to read the kept list and to publish a new one, never across the
    // Codex home read, the stat of the database or the database read (the Dell's
    // `state_5.sqlite` is 62 MB): `codex_discovery_status` and other callers never wait on them.
    let discovery = || super::super::roster::lock_timed(&DISCOVERY);
    let Some(db) = state_db() else {
        let listed = list_threads_from_index(limit);
        let mut state = discovery();
        return match listed {
            Ok(threads) => {
                state.source = "index";
                state.error = None;
                state.good = threads.clone();
                state.good_at = Some(Instant::now());
                state.db = None;
                state.stamp = None;
                Ok(threads)
            }
            Err(e) => {
                state.source = "none";
                state.error = Some(e.to_string());
                Err(e)
            }
        };
    };
    let stamp = db_stamp(&db);
    {
        let state = discovery();
        // Database and WAL both unchanged (and present with a known time): the listing is too.
        // The roster applies the activity window to the list again.
        if state.db.as_ref() == Some(&db)
            && state.source == "state_db"
            && state.error.is_none()
            && stamp.iter().all(|s| s.is_none_or(|s| s.1.is_some()))
            && stamp[0].is_some()
            && state
                .stamp
                .is_some_and(|(known, wide)| known == stamp && wide >= limit)
        {
            return Ok(state.good.iter().take(limit).cloned().collect());
        }
    }
    let read = read_state(&db, limit);
    let mut state = discovery();
    match read {
        Ok(threads) => {
            state.source = "state_db";
            state.error = None;
            state.good = threads.clone();
            state.good_at = Some(Instant::now());
            state.db = Some(db);
            state.stamp = Some((stamp, limit));
            let ids: Vec<String> = threads.iter().map(|t| t.id.clone()).collect();
            drop(state);
            evict_rollouts_except(&ids);
            Ok(threads)
        }
        Err(e) => {
            let error = DiscoveryError::Unreadable(e.to_string());
            state.error = Some(error.to_string());
            if state.db.as_ref() == Some(&db) && state.good_at.is_some() {
                state.source = "cache";
                return Ok(state.good.iter().take(limit).cloned().collect());
            }
            state.source = "none";
            Err(error)
        }
    }
}

/// `try_list_threads`, empty on failure; the failure is in `codex_discovery_status`.
pub fn list_threads(limit: usize) -> Vec<CodexThread> {
    try_list_threads(limit).unwrap_or_default()
}

/// The run state of a thread, found through its rollout path in the state database.
pub fn thread_run_state(id: &str) -> RunState {
    thread_run(id).0
}

/// Whether Codex's queue still holds the row for `message_id` (None when the queue cannot be read).
pub fn queue_row_pending(message_id: &str) -> Option<bool> {
    let db = highest_db("queue")?;
    let conn = open_state(&db).ok()?;
    let rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM queued_items WHERE id = ?1",
            [message_id],
            |row| row.get(0),
        )
        .ok()?;
    Some(rows > 0)
}

/// The message's queue row disappeared within a second: the thread took it.
pub fn consumed_soon(message_id: &str) -> bool {
    for _ in 0..CONSUME_POLLS {
        std::thread::sleep(CONSUME_POLL_GAP);
        match queue_row_pending(message_id) {
            Some(false) => return true,
            Some(true) => {}
            None => return false,
        }
    }
    false
}

/// The receipt for a message `codex queue` accepted, judged by the thread's run state.
pub fn queued_receipt(thread: &str, message_id: &str) -> Receipt {
    let state = thread_run_state(thread);
    // Without `[features] hooks = true` Codex runs none of the host app's hooks, so hidden delivery is off.
    let place = if !super::super::install::hooks_feature_on() {
        "Queued in the Codex app; hidden delivery is off".to_string()
    } else if super::super::codex_health::hook_trouble().is_some() {
        super::super::brand::branded(&format!(
            "Queued in the Codex app as a visible message, because Codex does not run @product@'s hook (its owner can {})",
            super::super::codex_health::advice()
        ))
    } else {
        "Queued in the Codex thread".to_string()
    };
    if state == RunState::Stopped {
        return Receipt::held(format!(
            "{place} (message {message_id}); this Codex chat is stopped \
             and will not read it until its owner continues it."
        ));
    }
    if state == RunState::Running {
        return shim::queued(&format!(
            "{place} (message {message_id}); it reads the message when \
             its current run finishes normally, not if that run is stopped. Its owner can \
             press Steer on the queued message in Codex to have it read now."
        ));
    }
    if consumed_soon(message_id) {
        let taken = format!("The Codex thread took message {message_id} from its queue.");
        return Receipt::delivered(taken);
    }
    if state == RunState::Unknown {
        return shim::queued(&format!(
            "{place} (message {message_id}); could not tell whether the \
             chat is running, so not confirmed read by the thread."
        ));
    }
    // Idle and not stopped: Codex's queue watcher starts the row once the thread is loaded
    // and idle (about every 10 s), and a row also drains when the thread is next opened or
    // resumed. Not `delivered` until the row is gone (it is deleted only when a turn started).
    shim::queued(&format!(
        "{place} (message {message_id}); Codex starts it when this chat \
         is idle and loaded in Codex, or when the chat is next opened."
    ))
}

/// The hook route (busy chats), the hold routes and the wake route (idle chats); `None`
/// when the hook has not run for the thread within six hours or the inbox could not be
/// written, which sends the message to `codex queue`.
pub fn deliver_by_hook(session: &LocalSession, env: &Envelope) -> Option<Receipt> {
    let thread = session.id.as_str();
    if thread.is_empty() || thread.starts_with('-') {
        return None;
    }
    let hook =
        codex_hook::hook_activity(thread).filter(|h| h.age_secs <= HOOK_SEEN_WITHIN.as_secs())?;
    let (run, run_at) = thread_run(thread);
    let state = chat_state(run, run_at, Some(hook));
    let id = shim::env_id(env);
    let text = thread_text(env);
    match state {
        ChatState::Busy => {
            codex_hook::enqueue(thread, id, &text).ok()?;
            codex_hook::park(thread, id);
            for _ in 0..HOOK_POLLS {
                std::thread::sleep(CONSUME_POLL_GAP);
                match codex_hook::outcome(thread, id) {
                    Some(codex_hook::HookOutcome::Sent) => {
                        return Some(Receipt::delivered(
                            "The Codex hook handed the message to the chat (seen receipt).",
                        ));
                    }
                    Some(codex_hook::HookOutcome::Refused) => {
                        return Some(shim::refused(
                            "The Codex hook refused the message: too large to hand over whole (it was not cut).",
                        ));
                    }
                    None => {}
                }
            }
            if super::super::codex_health::hook_trouble().is_some() {
                return Some(shim::queued(&super::super::brand::branded(&format!(
                    "Queued behind this Codex chat's running work until its run ends, because Codex does not run @product@'s hook (its owner can {}).",
                    super::super::codex_health::advice()
                ))));
            }
            Some(shim::queued(&super::super::brand::branded(
                "Queued behind this Codex chat's running work: it is in @product@'s inbox and the chat reads it after its next tool call or when its run ends.",
            )))
        }
        ChatState::Stopped => {
            codex_hook::enqueue(thread, id, &text).ok()?;
            Some(Receipt::held(
                "This Codex chat was stopped by its owner; it reads the message with the owner's next prompt.",
            ))
        }
        ChatState::Idle => wake_idle_logged(session, id, &text, true),
        ChatState::Quiet | ChatState::Unknown => {
            codex_hook::enqueue(thread, id, &text).ok()?;
            // A terminal session, a Codex app window, or an owner the app cannot name is woken
            // through Codex's queue, which starts the line only once the holder is idle (the same
            // rule as `deliver_hidden`); never a headless turn here, whose second writer could
            // hurt the holder.
            #[cfg(unix)]
            if (terminal_holds(thread) || app_ipc::holder(thread) != app_ipc::Holder::Nobody)
                && let Some(binary) = codex_binary().filter(|b| !is_batch_file(b))
            {
                let line = super::super::envelope::wake_line(&super::super::origin_of(env), id);
                return Some(queue_wake_line(&binary, thread, id, &line, |why: &str| {
                    Receipt::held(format!(
                        "{why} The message waits for this chat's next prompt or tool call."
                    ))
                }));
            }
            Some(Receipt::held(format!(
                "This Codex chat has not run a tool for {} minutes; it reads the message at its next tool call or prompt.",
                hook.age_secs / 60
            )))
        }
    }
}

/// `wake_idle`, with its outcome logged (`chat.wake.outcome`): the state the route answered, or
/// `not_woken` when it left the message to the queue or the hook inbox. A state and a duration
/// only, never the message.
pub fn wake_idle_logged(
    session: &LocalSession,
    id: &str,
    text: &str,
    to_queue: bool,
) -> Option<Receipt> {
    let began = Instant::now();
    let store = Store::open_default().ok();
    let span = store
        .as_ref()
        .map(|store| super::super::trace::start(store, id, "codex_wake"));
    let out = wake_idle(session, id, text, to_queue);
    let state = out.as_ref().map_or("not_woken", |r| r.state.as_str());
    if let Some(span) = span {
        span.finish(state);
    }
    super::super::sendlog::event(
        rightkit_logs::Level::Info,
        "chat.wake.outcome",
        serde_json::json!({
            "harness": "codex",
            "state": state,
            "durationMs": began.elapsed().as_millis() as u64,
        }),
    );
    out
}

/// The wake route for an idle chat: start a turn with the message (see the module doc);
/// when waking is off, unavailable or already under way, the message waits in the hook inbox.
///
/// With `to_queue`, an idle chat that is not woken (setting off, no usable Codex, or the
/// writer-lock Conflict of a thread the Codex app has loaded) returns `None` without writing
/// the hook inbox, so the caller sends it to `codex queue` and the message is never in both.
/// A chat that is no longer positively idle always keeps the inbox, and a stopped one is
/// never queued.
pub fn wake_idle(session: &LocalSession, id: &str, text: &str, to_queue: bool) -> Option<Receipt> {
    let thread = session.id.as_str();
    if !codex_hook::safe_component(thread) || !codex_hook::safe_component(id) {
        return None;
    }
    let hold = || -> Option<Receipt> {
        codex_hook::enqueue(thread, id, text).ok()?;
        Some(Receipt::held(
            "This Codex chat is idle; it reads the message with its owner's next prompt.",
        ))
    };
    // Never queue or wake on stale evidence: look again first. Anything but idle (busy,
    // quiet, stopped) keeps the inbox; a stopped chat is never queued.
    if chat_state_of(thread, true) != ChatState::Idle {
        return hold();
    }
    if !Store::open_default().is_ok_and(|store| store.codex_wake_idle()) {
        return if to_queue { None } else { hold() };
    }
    // A headless turn is a second writer if the Codex app holds the chat. Only a proven absence
    // of the owner starts one; an owner that is unknown (socket or discovery error) or present
    // takes the hook inbox or `codex queue`, which never write into the rollout (Astra F4).
    #[cfg(unix)]
    if app_ipc::holder(thread) != app_ipc::Holder::Nobody {
        return if to_queue { None } else { hold() };
    }
    // Windows has no ownership check yet (the Codex app's pipe is unverified), so an owner is
    // always unknown, and unknown is not idle: no headless turn, the message waits in the inbox.
    if cfg!(windows) {
        return if to_queue { None } else { hold() };
    }
    let capability = codex_capability();
    let binary = match capability.path.as_deref().map(PathBuf::from) {
        Some(binary) if capability.exec_resume_supported && !is_batch_file(&binary) => binary,
        _ => return if to_queue { None } else { hold() },
    };
    let Some(dir) = wake_dir().filter(|d| rightkit_fs::private_cached::ensure_dir(d).is_ok())
    else {
        return if to_queue { None } else { hold() };
    };
    prune_wake(&dir);
    let marker = dir.join(format!("{thread}.started"));
    let spawned = now_secs();
    match claim_wake_marker(&marker, spawned) {
        Some(true) => {}
        Some(false) => {
            codex_hook::enqueue(thread, id, text).ok()?;
            return Some(shim::queued(&super::super::brand::branded(
                "A turn was started in this Codex chat moments ago; the message waits in @product@ and is read when that turn next runs a tool or ends.",
            )));
        }
        None => return if to_queue { None } else { hold() },
    }
    let log_path = dir.join(format!("{id}.log"));
    super::super::sendlog::event(
        rightkit_logs::Level::Info,
        "chat.wake.start",
        serde_json::json!({ "harness": "codex" }),
    );
    let launched = start_turn(
        &binary,
        thread,
        &session.cwd,
        &dir.join(format!("{id}.in")),
        &log_path,
        text,
    );
    let mut child = match launched {
        Ok(child) => child,
        Err(why) => {
            let _ = std::fs::remove_file(&marker);
            return Some(wake_failed(thread, id, text, &why));
        }
    };
    // The app has the thread loaded: its writer lock refuses a second writer. Nothing was
    // written to the thread, so the message goes to the queue row instead of failing.
    let conflict = |log: &str| to_queue && log_is_writer_conflict(log);
    let begun = Instant::now();
    let started = Receipt::delivered("Started a turn in the idle Codex chat with this message.");
    loop {
        match child.try_wait() {
            Ok(Some(status)) if !status.success() => {
                let _ = std::fs::remove_file(&marker);
                let detail = short(&read_wake_log(&log_path));
                if conflict(&detail) {
                    return None;
                }
                let why = if detail.is_empty() {
                    format!("Codex exited ({status}) without output.")
                } else {
                    detail
                };
                return Some(wake_failed(thread, id, text, &why));
            }
            // A turn that began and ended inside the watch is as good as one seen running.
            Ok(Some(_)) => return Some(started),
            _ => {}
        }
        let heartbeat = codex_hook::hook_activity(thread);
        if let Some(h) = heartbeat
            && h.seen_secs >= spawned
            && (!h.ended || h.seen_secs > spawned)
        {
            return Some(started);
        }
        if heartbeat.is_none() && begun.elapsed() >= WAKE_QUIET_AFTER {
            let log = read_wake_log(&log_path);
            if !log_shows_error(&log) {
                return Some(started);
            }
            let _ = std::fs::remove_file(&marker);
            if conflict(&log) {
                return None;
            }
            return Some(wake_failed(thread, id, text, &short(&log)));
        }
        if begun.elapsed() >= WAKE_CONFIRM_WITHIN {
            return Some(shim::unknown(
                "A turn was started for this message but could not be confirmed.",
            ));
        }
        std::thread::sleep(CONSUME_POLL_GAP);
    }
}

/// The app route: `Some(receipt)` when the Codex desktop app owns the thread (delivered, or
/// refused/unknown by the owner), `None` to continue with the hook, wake and queue routes
/// (setting off, stopped chat, not Unix, no socket, handshake failure, or no owner).
pub fn deliver_by_app(session: &LocalSession, env: &Envelope) -> Option<Receipt> {
    #[cfg(unix)]
    {
        let thread = session.id.as_str();
        if thread.is_empty() || thread.starts_with('-') {
            return None;
        }
        if !Store::open_default().is_ok_and(|store| store.codex_app_delivery()) {
            return None;
        }
        // `thread-follower-start-turn` steers a turn that is running, which aborts the owner's
        // turn and leaves the window without a turn id. Start a turn through the app
        // only when the rollout proves the last turn ended (`task_complete`, or no turn ever
        // started) and the hook shows no run in progress. Running, stopped, or any state that
        // cannot be proven idle takes the hook / queue routes, which never interrupt a turn.
        let (run, run_at) = thread_run(thread);
        if !matches!(run, RunState::Finished | RunState::Idle)
            || chat_state(run, run_at, codex_hook::hook_activity(thread)) != ChatState::Idle
        {
            return None;
        }
        // Hidden delivery: when the host app's hook runs in this chat, the full message waits in
        // its inbox and the turn starts on one short line; the hook hands the text over as added
        // context on that prompt, so the chat shows only the line and the hook's note.
        // Any chat on this computer running the hook is enough: an idle chat has not run it
        // lately by definition, and it runs it on the woken turn's prompt.
        if hooks_running() && Store::open_default().is_ok_and(|store| store.codex_hidden_delivery())
        {
            return deliver_hidden(session, env);
        }
        match app_ipc::deliver(thread, &visible_thread_text(env), || {
            chat_state_of(thread, true) == ChatState::Idle
        }) {
            // No owner, unknown ownership, or no longer idle: nothing was sent, so the hook,
            // wake (switch-gated) and queue routes apply.
            app_ipc::Outcome::NoOwner | app_ipc::Outcome::Unknown | app_ipc::Outcome::Busy => None,
            app_ipc::Outcome::Started => Some(Receipt::delivered(
                "The Codex app took the message into this chat.",
            )),
            // The owner declined: nothing was started, so the other routes still apply.
            app_ipc::Outcome::Refused => None,
            app_ipc::Outcome::Unconfirmed => Some(shim::unknown(
                "The Codex app was sent the message but did not confirm it; it may have started.",
            )),
        }
    }
    #[cfg(not(unix))]
    {
        // Windows: whether the Codex desktop app listens on a named pipe is unverified, so
        // nothing is sent and the queue route stays.
        let _ = (session, env);
        None
    }
}
