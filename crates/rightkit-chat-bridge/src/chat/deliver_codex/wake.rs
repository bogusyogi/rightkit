use super::*;

/// The hidden route once a hook has run on this computer: the full message goes into the
/// hook inbox and only the one-line wake is sent, through Codex's own queue when a window holds
/// the chat (its queue watcher starts the line when idle) or headless when nobody holds it. The
/// app's start-turn (`app_ipc::deliver`) is no longer the wake here; it stays the fallback for
/// machines where no hook has run (`deliver_by_app`). The hook claims the message on the line's
/// prompt. If the wake does not start, the message stays in the inbox (`held`), never sent twice.
#[cfg(unix)]
pub(super) fn deliver_hidden(session: &LocalSession, env: &Envelope) -> Option<Receipt> {
    let thread = session.id.as_str();
    let id = shim::env_id(env);
    codex_hook::enqueue(thread, id, &thread_text(env)).ok()?;
    // A turn may have started since `deliver_by_app` proved the chat idle: a wake would then
    // queue behind it. Look again; anything but idle leaves the message in the inbox for the hook.
    let state = chat_state_of(thread, true);
    // A terminal session in a state the host app cannot read (stale hook, cut or unreadable rollout)
    // still gets the queue line: Codex starts it only once the session is idle.
    if matches!(state, ChatState::Quiet | ChatState::Unknown)
        && terminal_holds(thread)
        && let Some(binary) = codex_binary().filter(|b| !is_batch_file(b))
    {
        let line = super::super::envelope::wake_line(&super::super::origin_of(env), id);
        return Some(queue_wake_line(&binary, thread, id, &line, |why: &str| {
            Receipt::held(format!(
                "{why} The message waits for this chat's next prompt or tool call."
            ))
        }));
    }
    if state == ChatState::Busy {
        codex_hook::park(thread, id);
    }
    if state != ChatState::Idle {
        return Some(shim::queued(&super::super::brand::branded(
            "Queued behind this Codex chat's running work: a turn started meanwhile, so the message is in @product@'s inbox and the chat reads it through @product@'s hook after its next tool call or when its run ends.",
        )));
    }
    let line = super::super::envelope::wake_line(&super::super::origin_of(env), id);
    let held = |why: &str| {
        Receipt::held(format!(
            "{why} The message waits for this chat's next prompt or tool call."
        ))
    };
    // A terminal session (a running `codex resume <thread>` TUI) holds the thread's writer lock
    // and is not a Codex app client, so the app's owner discovery says nothing about it. Codex's
    // queue reaches it: an idle TUI starts a queued line within seconds (probed 2026-10-27 on
    // codex 0.164.0), and the hook hands the waiting message over on that prompt.
    if terminal_holds(thread) {
        return Some(match codex_binary() {
            Some(binary) if !is_batch_file(&binary) => {
                queue_wake_line(&binary, thread, id, &line, held)
            }
            _ => held(&super::super::brand::branded(
                "A terminal Codex session holds this chat, and @product@ cannot queue there.",
            )),
        });
    }
    match app_ipc::holder(thread) {
        // A window holds the chat: queue the line there, never a second writer.
        app_ipc::Holder::Held => match codex_binary() {
            Some(binary) if !is_batch_file(&binary) => {
                Some(queue_wake_line(&binary, thread, id, &line, held))
            }
            _ => Some(held(&super::super::brand::branded(
                "The Codex app holds this chat, and @product@ cannot queue there.",
            ))),
        },
        // Nobody holds the chat: a headless turn, on `codexWakeIdle` (on by default).
        app_ipc::Holder::Nobody => {
            if Store::open_default().is_ok_and(|store| store.codex_wake_idle()) {
                Some(wake_hidden_headless(session, id, &line))
            } else {
                Some(Receipt::held(
                    "This Codex chat is idle and no Codex window holds it; waking idle chats is off, so it reads the message with its next prompt.",
                ))
            }
        }
        // Ownership could not be established. No headless turn (the app or a terminal session
        // may hold the writer lock), but Codex's queue is safe for any holder: whoever has the
        // chat loaded starts the line when idle, and the message itself stays in the hook inbox,
        // delivered at most once. Never hold here without trying.
        app_ipc::Holder::Unknown => match codex_binary() {
            Some(binary) if !is_batch_file(&binary) => {
                Some(queue_wake_line(&binary, thread, id, &line, held))
            }
            _ => Some(held(&super::super::brand::branded(
                "@product@ could not tell who holds this Codex chat and cannot queue there.",
            ))),
        },
    }
}

/// The headless half of hidden delivery: start `codex exec resume` on the wake line for an idle
/// chat the Codex app has not loaded. The message is already in the hook inbox; a start that
/// fails leaves it there (`held`), so it is never lost or sent twice.
#[cfg(unix)]
pub(super) fn wake_hidden_headless(session: &LocalSession, id: &str, line: &str) -> Receipt {
    let store = Store::open_default().ok();
    let span = store
        .as_ref()
        .map(|store| super::super::trace::start(store, id, "codex_headless_wake"));
    let receipt = wake_hidden_headless_inner(session, id, line);
    if let Some(span) = span {
        span.finish(receipt.state.as_str());
    }
    receipt
}

#[cfg(unix)]
pub(super) fn wake_hidden_headless_inner(session: &LocalSession, id: &str, line: &str) -> Receipt {
    let thread = session.id.as_str();
    let held = |why: &str| {
        Receipt::held(format!(
            "{why} The message waits for this chat's next prompt or tool call."
        ))
    };
    let Some(binary) = codex_binary() else {
        return held("Codex isn't installed here, so the chat was not woken.");
    };
    if is_batch_file(&binary) {
        return held("This Codex is a batch file, so the chat was not woken.");
    }
    let Some(dir) = wake_dir().filter(|dir| rightkit_fs::private_cached::ensure_dir(dir).is_ok())
    else {
        return held(&super::super::brand::branded(
            "@product@'s wake folder could not be made, so the chat was not woken.",
        ));
    };
    let log_path = dir.join(format!("{id}.log"));
    if let Err(why) = start_turn(
        &binary,
        thread,
        &session.cwd,
        &dir.join(format!("{id}.in")),
        &log_path,
        line,
    ) {
        return held(&why);
    }
    for _ in 0..WAKE_CLAIM_POLLS {
        std::thread::sleep(CONSUME_POLL_GAP);
        match codex_hook::outcome(thread, id) {
            Some(codex_hook::HookOutcome::Sent) => {
                return Receipt::delivered(super::super::brand::branded(
                    "@product@ woke this Codex chat and its hook handed it the message (seen receipt); the Codex app shows the turn when the chat is opened.",
                ));
            }
            Some(codex_hook::HookOutcome::Refused) => {
                return shim::refused(
                    "The Codex hook refused the message: too large to hand over whole (it was not cut).",
                );
            }
            None => {}
        }
        let log = read_wake_log(&log_path);
        // The Codex app has the chat loaded (its writer lock) though no window follows it: its
        // queue watcher starts a queued line once the chat is idle, so queue the line there.
        if log_is_writer_conflict(&log) {
            return queue_wake_line(&binary, thread, id, line, held);
        }
        if log_shows_error(&log) {
            return held("Codex could not resume this chat headless.");
        }
    }
    held(&super::super::brand::branded(
        "@product@ started this Codex chat but its hook did not pick the message up yet.",
    ))
}

/// Queue the wake line for a chat the Codex app has loaded but no window follows: the app's
/// queue watcher starts it when the chat is idle (about every 10 s), and the hook hands the
/// waiting message over on that prompt.
#[cfg(unix)]
pub(super) fn queue_wake_line(
    binary: &Path,
    thread: &str,
    id: &str,
    line: &str,
    held: impl Fn(&str) -> Receipt,
) -> Receipt {
    let store = Store::open_default().ok();
    let span = store
        .as_ref()
        .map(|store| super::super::trace::start(store, id, "codex_queue_wake"));
    let receipt = queue_wake_line_inner(binary, thread, id, line, held);
    if let Some(span) = span {
        span.finish(receipt.state.as_str());
    }
    receipt
}

#[cfg(unix)]
pub(super) fn queue_wake_line_inner(
    binary: &Path,
    thread: &str,
    id: &str,
    line: &str,
    held: impl Fn(&str) -> Receipt,
) -> Receipt {
    let args = [
        "queue".to_string(),
        "--thread".to_string(),
        thread.to_string(),
        "--message".to_string(),
        line.to_string(),
    ];
    match run_capture(binary, &args, QUEUE_TIMEOUT) {
        // Queued: the app starts it when the chat is idle. Not watched again, so the whole hidden
        // path stays inside the ssh sender's limit.
        // The chat is idle, so the app starts a `turn_trigger: queue` turn within seconds and
        // the hook claims the inbox file on its prompt. Say a turn started only once the
        // hook's own record says so (`codex_hook::outcome`: the `.sent` mark written after its
        // output, which is when the sender's `seen` receipt is reported); never from the inbox file
        // merely being gone, which a failed claim or a refusal also causes.
        Ok(out) if out.success && queued_id(&out.stdout).is_some() => {
            for _ in 0..QUEUE_TURN_POLLS {
                std::thread::sleep(CONSUME_POLL_GAP);
                match codex_hook::outcome(thread, id) {
                    Some(codex_hook::HookOutcome::Sent) => {
                        return Receipt::delivered(super::super::brand::branded(
                            "The Codex hook handed the message to the chat (seen receipt); the turn was started by @product@'s queue line or was already running.",
                        ));
                    }
                    Some(codex_hook::HookOutcome::Refused) => {
                        return shim::refused(
                            "The Codex hook refused the message: too large to hand over whole (it was not cut).",
                        );
                    }
                    None => {}
                }
            }
            shim::queued(&super::super::brand::branded(
                "Handed to Codex's queue for this chat; no turn seen within 8 s: it starts when the session holding the chat is next idle, or with your next message; check `@cli@ chat receipts`.",
            ))
        }
        _ => held(&super::super::brand::branded(
            "Codex did not take @product@'s queue line for this chat.",
        )),
    }
}

pub(super) fn parked_step(state: ChatState, hidden: bool) -> ParkedStep {
    match state {
        ChatState::Idle if hidden => ParkedStep::Queue,
        ChatState::Idle | ChatState::Stopped => ParkedStep::Leave,
        ChatState::Busy | ChatState::Quiet | ChatState::Unknown => ParkedStep::Wait,
    }
}

/// Messages the busy route left in the hook inbox, in chats now positively idle: each gets one
/// wake line through `codex queue`, so the chat reads it without waiting for its owner's next
/// prompt (bogusyogi/pulse#861). Only a parked message is offered (`codex_hook::park`, set by
/// the busy routes alone, which queue no line), only once (`take_parked` succeeds for one caller
/// and only while the message still waits unclaimed), and only when hidden delivery is how this
/// computer reaches an idle chat. A stopped chat, or hidden delivery off, leaves the message for
/// the owner's next prompt; a busy, quiet or unknown chat is asked again on a later pass. No
/// headless wake is started: the message is already in the hook inbox, and a wake's stdin would
/// hand it over a second time.
pub(in crate::chat) fn wake_parked() {
    let parked = codex_hook::parked(PARKED_FOR);
    if parked.is_empty() {
        return;
    }
    let hidden =
        hooks_running() && Store::open_default().is_ok_and(|store| store.codex_hidden_delivery());
    let binary = codex_binary().filter(|b| !is_batch_file(b));
    for item in parked {
        let step = parked_step(
            chat_state_of(&item.thread, true),
            hidden && binary.is_some(),
        );
        let outcome = match step {
            ParkedStep::Wait => continue,
            ParkedStep::Leave => {
                if !codex_hook::take_parked(&item.thread, &item.id) {
                    continue;
                }
                "left"
            }
            ParkedStep::Queue => {
                let Some(binary) = binary.as_deref() else {
                    continue;
                };
                if !codex_hook::take_parked(&item.thread, &item.id) {
                    continue;
                }
                queue_parked_line(binary, &item)
            }
        };
        if let Ok(store) = Store::open_default() {
            super::super::trace::mark(&store, &item.id, "parked_wake", outcome);
        }
        super::super::sendlog::event(
            rightkit_logs::Level::Info,
            "chat.wake.parked",
            serde_json::json!({ "harness": "codex", "outcome": outcome }),
        );
    }
}

/// The one wake line for a parked message: `queued`, `refused` or `unknown`. Never retried: a
/// refused or unclear line leaves the message for the hook.
pub(super) fn queue_parked_line(binary: &Path, item: &codex_hook::Parked) -> &'static str {
    let args = [
        "queue".to_string(),
        "--thread".to_string(),
        item.thread.clone(),
        "--message".to_string(),
        super::super::envelope::wake_line_from(&item.sender, &item.id),
    ];
    match run_capture(binary, &args, QUEUE_TIMEOUT) {
        Ok(out) if out.success && queued_id(&out.stdout).is_some() => "queued",
        Ok(out) if !out.success => "refused",
        _ => "unknown",
    }
}

/// Queue the message into the Codex thread. Never an `Err` for "can't push": the
/// receipt says why (`unsupported`, `refused`, `unknown`), and the caller keeps the message.
pub fn deliver(
    store: &Store,
    session: &LocalSession,
    env: &Envelope,
) -> Result<Receipt, ChatError> {
    if let Some(receipt) = deliver_by_app(session, env) {
        return Ok(receipt);
    }
    if let Some(receipt) = deliver_by_hook(session, env) {
        return Ok(receipt);
    }
    let capability = codex_capability();
    let Some(binary) = capability.path.as_deref().map(PathBuf::from) else {
        return Ok(shim::unsupported(
            "Codex isn't installed here. Install Codex.",
        ));
    };
    if !capability.queue_supported {
        let version = capability.version.as_deref().unwrap_or("unknown version");
        let why = capability.error.as_deref().unwrap_or("");
        return Ok(shim::unsupported(&format!(
            "This Codex ({version}) can't queue messages into a thread. Install or update \
             Codex to 0.16x or newer. {why}"
        )));
    }
    let thread = session.id.as_str();
    if thread.is_empty() {
        return Ok(shim::unsupported("This Codex chat has no thread id."));
    }
    if thread.starts_with('-') {
        return Ok(shim::refused("This Codex chat's thread id is not valid."));
    }
    // Hidden delivery on this path too (Windows, and any chat the app route did not take):
    // when Codex hooks run on this computer, the full message waits in the host app's hook inbox and
    // only the one-line wake is queued, so the chat shows that line and the hook hands the
    // message over as added context. Before, the whole message was queued as a visible turn.
    let hidden = hooks_running()
        && Store::open_default().is_ok_and(|s| s.codex_hidden_delivery())
        && codex_hook::enqueue(thread, shim::env_id(env), &thread_text(env)).is_ok();
    let text = if hidden {
        super::super::envelope::wake_line(&super::super::origin_of(env), shim::env_id(env))
    } else {
        visible_thread_text(env)
    };
    if is_batch_file(&binary) {
        // Neither `codex queue` nor a headless wake can safely take a message through a batch
        // file (Windows `codex.cmd`). A chat whose hook ran keeps it in the hook inbox, so it
        // reads the message with its next prompt or tool call; otherwise nothing can take it.
        let hook_live = codex_hook::hook_activity(thread)
            .is_some_and(|h| h.age_secs <= HOOK_SEEN_WITHIN.as_secs());
        if hook_live && codex_hook::enqueue(thread, shim::env_id(env), &text).is_ok() {
            return Ok(Receipt::held(super::super::brand::branded(
                "This Codex is a batch file, so @product@ cannot start a turn in the chat; the message waits in @product@'s inbox and the chat reads it at its next prompt or tool call. Install the Codex app, which ships codex.exe, to wake idle chats.",
            )));
        }
        return Ok(shim::unsupported(
            "This Codex is a batch file, which can't safely take a message. Install \
             the Codex app, which ships codex.exe.",
        ));
    }
    if text.len() > ARGV_LIMIT {
        // Too long for `codex queue --message`: the stdin route has no such limit. An idle
        // chat is woken with it (when waking is allowed) or the message waits in the hook
        // inbox; only a message neither route can take is `unsupported`.
        if let Some(receipt) = wake_idle_logged(session, shim::env_id(env), &text, false) {
            return Ok(receipt);
        }
        return Ok(shim::unsupported(&format!(
            "message too long for Codex's command line (limit {ARGV_LIMIT} bytes)"
        )));
    }
    let args = [
        "queue".to_string(),
        "--thread".to_string(),
        thread.to_string(),
        "--message".to_string(),
        text,
    ];
    let span = super::super::trace::start(store, &env.id, "codex_queue_admission");
    let receipt = match run_capture(&binary, &args, QUEUE_TIMEOUT) {
        Ok(done) if done.success => match queued_id(&done.stdout) {
            Some(id) => {
                super::super::trace::waiting(store, &env.id, "codex_queue_wait");
                let receipt = queued_receipt(thread, id);
                if matches!(receipt.state, ReceiptState::Delivered) {
                    super::super::trace::resumed(
                        store,
                        &env.id,
                        "codex_queue_wait",
                        "queue_row_removed",
                    );
                }
                // Still in Codex's queue: watch it, so the sender hears when the thread takes it.
                // A wake line is watched too, but taking it is no pick-up of the body (the hook
                // hands that over; the sender's `picked-up` waits for the transcript).
                if matches!(receipt.state, ReceiptState::Queued | ReceiptState::Held) {
                    if hidden {
                        crate::chat::receipts::watch_codex_wake_line(store, env, id, &session.name);
                    } else {
                        crate::chat::receipts::watch_codex_queue(store, env, id, &session.name);
                    }
                }
                receipt
            }
            None => shim::unknown(
                "Codex exited 0 but did not print the expected \"Queued message\" line, so \
                 the message may not be queued.",
            ),
        },
        Ok(done) => {
            let detail = short(&done.stderr);
            shim::refused(&if detail.is_empty() {
                format!("Codex couldn't queue the message ({}).", done.status)
            } else {
                format!("Codex couldn't queue the message: {detail}")
            })
        }
        Err(RunFailure::NotStarted(reason)) => shim::unsupported(&reason),
        Err(RunFailure::Ambiguous(reason)) => shim::unknown(&format!(
            "{reason} The message may or may not have been queued."
        )),
    };
    span.finish(receipt.state.as_str());
    Ok(receipt)
}
