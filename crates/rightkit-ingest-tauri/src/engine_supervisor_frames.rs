//! Translation between `rightkit-job-queue`'s supervisor vocabulary (wire
//! `Value`s, `JobError`, `LifecycleEvent`) and the app's own: `EngineEvent`,
//! `EngineError` and `EngineLifecycleEvent`. Pure functions, so the product
//! strings and error codes are testable without a child process.

use rightkit_ingest_protocol::{
    parse_event, EngineError, EngineEvent, WireError, ENGINE_FRAME_LIMIT,
};
use rightkit_job_queue::{ErrorOrigin, JobError, Lifecycle, LifecycleEvent};
use rightkit_sidecar::FrameError;
use serde_json::Value;

use crate::engine_supervisor::EngineLifecycleEvent;

/// Most bytes of one engine stderr line written to the shell's log.
pub(super) const STDERR_LOG_BYTES: usize = 2 * 1024;

/// The `event` payload of a progress event (the callback form of a call).
pub(super) fn decode_event(payload: &Value) -> Option<EngineEvent> {
    parse_event(payload)
}

/// The whole frame of an unsolicited event: `{"type":"event","event":{..}}`.
pub(super) fn decode_unsolicited(frame: &Value) -> Option<EngineEvent> {
    frame.get("event").and_then(parse_event)
}

/// The text of the owner's local oversize refusal for a request over the engine frame limit. The supervisor reports it as
/// `bad_input` with `FrameError::TooLarge`'s own `Display` (rightkit-job-queue 0.4.0 client.rs:854-863 `e.to_string()`), and only a
/// string reaches us, so the string is built from the owner's type, never typed by hand: a wording change in the owner changes
/// both the producer and this comparison.
fn oversize_refusal() -> String {
    FrameError::TooLarge {
        limit: ENGINE_FRAME_LIMIT,
    }
    .to_string()
}

/// What the error mapping needs to know about the supervisor at the time.
pub(super) struct ErrorContext {
    pub restart_enabled: bool,
    pub shutting_down: bool,
    pub down: bool,
    /// Seconds named in a `timeout` message.
    pub timeout_secs: u64,
}

/// A supervisor error as the app's `EngineError`. An error the engine itself
/// answered keeps its code and message (restoring `needs_auth` details); one the
/// supervisor raised gets the app's stable code and text.
pub(super) fn map_error(error: JobError, ctx: &ErrorContext) -> EngineError {
    if error.origin != ErrorOrigin::Supervisor {
        return rightkit_ingest_protocol::engine_error_from_wire(WireError::new(
            error.code,
            error.message,
        ));
    }
    match error.code.as_str() {
        "timeout" => EngineError::new(
            "timeout",
            format!(
                "{}'s engine did not respond within {}s. It will restart automatically.",
                rightkit_ingest_protocol::host::host().product,
                ctx.timeout_secs
            ),
        ),
        // The engine went away under this call; a retry makes sense once it is back.
        "engine_exited" | "engine_write" => {
            if ctx.restart_enabled && !ctx.shutting_down && !ctx.down {
                EngineError::new(
                    "engine_restarting",
                    format!(
                        "{}'s engine restarted before this command finished. Try again.",
                        rightkit_ingest_protocol::host::host().product
                    ),
                )
            } else {
                EngineError::new("down", "engine is down")
            }
        }
        "not_ready" => EngineError::new("not_ready", "engine did not become ready"),
        // The owner refuses an oversized request locally, before anything is written.
        "bad_input" if error.message.contains(&oversize_refusal()) => EngineError::new(
            "request_too_large",
            "request is too large to send to the engine",
        ),
        _ => EngineError::new(error.code, error.message),
    }
}

/// The app's lifecycle event for a supervisor transition. `Booting` is not
/// announced (the app has never shown it as a transition).
pub(super) fn lifecycle_event(
    event: &LifecycleEvent,
    shutting_down: bool,
    restart_enabled: bool,
) -> Option<EngineLifecycleEvent> {
    if event.state == Lifecycle::Booting {
        return None;
    }
    let product = rightkit_ingest_protocol::host::host().product;
    let message = match event.state {
        Lifecycle::Ready if event.recovery_ms.is_some() => format!("{product}'s engine recovered."),
        Lifecycle::Ready => format!("{product}'s engine is ready."),
        Lifecycle::Recovering => format!(
            "{product}'s engine restarted after exiting unexpectedly (attempt {}).",
            event.attempt
        ),
        Lifecycle::Down if shutting_down => format!("{product}'s engine stopped."),
        Lifecycle::Down if !restart_enabled => {
            format!("{product}'s engine stopped and automatic restart is disabled.")
        }
        Lifecycle::Down => format!("{product}'s engine kept crashing and automatic restart stopped. Restart {product} if this does not recover."),
        Lifecycle::Booting => return None,
    };
    Some(EngineLifecycleEvent {
        state: event.state,
        generation: event.generation,
        attempt: u32::try_from(event.attempt).unwrap_or(u32::MAX),
        restart_count_window: event.restart_count_window,
        last_exit_code: event.last_exit_code,
        last_exit_reason: event.last_exit_reason.clone(),
        recovery_ms: event.recovery_ms,
        message,
    })
}

/// Cap one logged child line at `STDERR_LOG_BYTES`, cutting on a UTF-8 boundary
/// and appending a marker that names how many bytes were dropped (#170).
pub(super) fn cap_log_line(line: &str) -> std::borrow::Cow<'_, str> {
    if line.len() <= STDERR_LOG_BYTES {
        return std::borrow::Cow::Borrowed(line);
    }
    let kept = &line[..line.floor_char_boundary(STDERR_LOG_BYTES)];
    std::borrow::Cow::Owned(format!(
        "{kept}\u{2026}(truncated {} bytes)",
        line.len() - kept.len()
    ))
}
