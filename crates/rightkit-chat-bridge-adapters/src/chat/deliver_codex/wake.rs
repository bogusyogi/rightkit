use super::*;

/// The hidden route once a hook has run on this computer: the full message goes into the
/// hook inbox and only the one-line wake is sent, through Codex's own queue when a window holds
/// the chat (its queue watcher starts the line when idle) or headless when nobody holds it. The
/// app's start-turn (`app_ipc::deliver`) is no longer the wake here; it stays the fallback for
/// machines where no hook has run (`deliver_by_app`). The hook claims the message on the line's
/// prompt. If the wake does not start, the message stays in the inbox (`held`), never sent twice.
#[cfg(unix)]
pub fn deliver_hidden(session: &LocalSession, env: &Envelope) -> Option<Receipt> {
    let thread = session.id.as_str();
    let id = shim::env_id(env);
    codex_hook::enqueue(thread, id, &thread_text(env)).ok()?;
    // A turn may have started since `deliver_by_app` proved the chat idle: a wake would then
    // queue behind it. Look again; anything but idle leaves the message in the inbox for the hook.
    let (run, run_at) = thread_run(thread);
    let state = chat_state(run, run_at, codex_hook::hook_activity(thread));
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

/// Messages the busy route left in the hook inbox, in chats now positively idle: each gets one
/// wake line through `codex queue`, so the chat reads it without waiting for its owner's next
/// prompt (bogusyogi/pulse#861). Only a parked message is offered (`codex_hook::park`, set by
/// the busy routes alone, which queue no line), only once (`take_parked` succeeds for one caller
/// and only while the message still waits unclaimed), and only when hidden delivery is how this
/// computer reaches an idle chat. A stopped chat, or hidden delivery off, leaves the message for
/// the owner's next prompt; a busy chat is asked again on a later pass, and so is a quiet or
/// unknown one until the message has waited long enough for `chat_state_of` to read it as idle.
/// A message that certainly got no line has its sender told it is `held`; after an unclear answer
/// from `codex queue` the sender is told `sent` (not confirmed), and no second line is queued. No
/// headless wake is started: the message is already in the hook inbox, and a wake's stdin would
/// hand it over a second time.
pub fn wake_parked() {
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
            let answer = match outcome {
                "left" | "refused" | "not_started" => Some((
                    crate::chat::receipts::HELD,
                    "No wake line reached this Codex chat; the message waits for its next prompt or tool call.",
                )),
                "unknown" => Some((
                    crate::chat::receipts::SENT,
                    "Delivery is unknown: the wake line may or may not have been queued. The message waits for this Codex chat's next prompt or tool call; do not send it again.",
                )),
                _ => None,
            };
            if let Some((state, detail)) = answer {
                crate::chat::receipts::note_route(&store, &item.id, state, detail);
            }
        }
        super::super::sendlog::event(
            rightkit_logs::Level::Info,
            "chat.wake.parked",
            serde_json::json!({ "harness": "codex", "outcome": outcome }),
        );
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
