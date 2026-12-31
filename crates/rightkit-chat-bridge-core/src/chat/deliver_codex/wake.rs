use super::*;

/// The headless half of hidden delivery: start `codex exec resume` on the wake line for an idle
/// chat the Codex app has not loaded. The message is already in the hook inbox; a start that
/// fails leaves it there (`held`), so it is never lost or sent twice.
#[cfg(unix)]
pub fn wake_hidden_headless(session: &LocalSession, id: &str, line: &str) -> Receipt {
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
pub fn wake_hidden_headless_inner(session: &LocalSession, id: &str, line: &str) -> Receipt {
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
pub fn queue_wake_line(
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
pub fn queue_wake_line_inner(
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

pub fn parked_step(state: ChatState, hidden: bool) -> ParkedStep {
    match state {
        ChatState::Idle if hidden => ParkedStep::Queue,
        ChatState::Idle | ChatState::Stopped => ParkedStep::Leave,
        ChatState::Busy | ChatState::Quiet | ChatState::Unknown => ParkedStep::Wait,
    }
}

/// The one wake line for a parked message: `queued`, `refused`, `not_started` or `unknown`. Never retried: a
/// refused or unclear line leaves the message for the hook.
pub fn queue_parked_line(binary: &Path, item: &codex_hook::Parked) -> &'static str {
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
        Err(RunFailure::NotStarted(_)) => "not_started",
        _ => "unknown",
    }
}
