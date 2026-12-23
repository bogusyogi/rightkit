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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::install_for_tests;

    fn ctx() -> ErrorContext {
        ErrorContext {
            restart_enabled: true,
            shutting_down: false,
            down: false,
            timeout_secs: 120,
        }
    }

    fn lifecycle(state: Lifecycle, recovery_ms: Option<u64>) -> LifecycleEvent {
        LifecycleEvent {
            state,
            generation: 2,
            attempt: 3,
            restart_count_window: 1,
            last_exit_code: Some(42),
            last_exit_reason: Some("eof".into()),
            recovery_ms,
            stderr_tail: None,
            restart_on_demand: false,
            message: "x".into(),
        }
    }

    #[test]
    fn an_engine_reply_keeps_its_code_and_message() {
        install_for_tests();
        let error = map_error(JobError::new("history", "bad cursor"), &ctx());
        assert_eq!(
            (error.code.as_str(), error.message.as_str()),
            ("history", "bad cursor")
        );
    }

    #[test]
    fn needs_auth_platform_is_restored_from_the_wire_message() {
        install_for_tests();
        let error = map_error(JobError::new("needs_auth", "Instagram"), &ctx());
        assert_eq!(error.details.unwrap()["platform"], "Instagram");
    }

    #[test]
    fn a_call_cut_off_by_a_crash_is_engine_restarting_until_down() {
        install_for_tests();
        let lost = JobError::supervisor_retryable("engine_exited", "closed");
        assert_eq!(map_error(lost.clone(), &ctx()).code, "engine_restarting");
        let down = ErrorContext {
            down: true,
            ..ctx()
        };
        assert_eq!(map_error(lost.clone(), &down).code, "down");
        let disabled = ErrorContext {
            restart_enabled: false,
            ..ctx()
        };
        assert_eq!(map_error(lost.clone(), &disabled).code, "down");
        let stopping = ErrorContext {
            shutting_down: true,
            ..ctx()
        };
        assert_eq!(map_error(lost, &stopping).code, "down");
    }

    #[test]
    fn an_oversized_request_refusal_keeps_the_request_too_large_code() {
        install_for_tests();
        // The owner's own refusal text for the engine frame limit, not a hand-written string.
        let over = JobError::supervisor(
            "bad_input",
            FrameError::TooLarge {
                limit: ENGINE_FRAME_LIMIT,
            }
            .to_string(),
        );
        assert_eq!(map_error(over, &ctx()).code, "request_too_large");
        // A different limit is some other bad input.
        let elsewhere = JobError::supervisor(
            "bad_input",
            FrameError::TooLarge { limit: 1024 }.to_string(),
        );
        assert_eq!(map_error(elsewhere, &ctx()).code, "bad_input");
    }

    #[test]
    fn supervisor_timeout_names_the_bound() {
        install_for_tests();
        let error = map_error(JobError::supervisor_retryable("timeout", "t"), &ctx());
        assert_eq!(error.code, "timeout");
        assert!(error.message.contains("120s"), "{}", error.message);
    }

    #[test]
    fn other_supervisor_codes_pass_through() {
        install_for_tests();
        let error = map_error(JobError::supervisor("frame_too_large", "too big"), &ctx());
        assert_eq!(
            (error.code.as_str(), error.message.as_str()),
            ("frame_too_large", "too big")
        );
        assert_eq!(
            map_error(JobError::supervisor("not_ready", "x"), &ctx()).code,
            "not_ready"
        );
    }

    #[test]
    fn lifecycle_messages_are_the_product_strings() {
        install_for_tests();
        // The product name is the made-up test name of the installed config.
        let product = "Ingest Test";
        let ready = lifecycle_event(&lifecycle(Lifecycle::Ready, None), false, true).unwrap();
        assert_eq!(ready.message, format!("{product}'s engine is ready."));
        let recovered =
            lifecycle_event(&lifecycle(Lifecycle::Ready, Some(900)), false, true).unwrap();
        assert_eq!(recovered.message, format!("{product}'s engine recovered."));
        assert_eq!(recovered.recovery_ms, Some(900));
        let recovering =
            lifecycle_event(&lifecycle(Lifecycle::Recovering, None), false, true).unwrap();
        assert!(
            recovering.message.contains("attempt 3"),
            "{}",
            recovering.message
        );
        assert_eq!(recovering.last_exit_code, Some(42));
        let down = |shutting, restart| {
            lifecycle_event(&lifecycle(Lifecycle::Down, None), shutting, restart)
                .unwrap()
                .message
        };
        assert_eq!(down(true, true), format!("{product}'s engine stopped."));
        assert!(down(false, false).contains("automatic restart is disabled"));
        assert!(down(false, true).contains("kept crashing"));
        assert!(lifecycle_event(&lifecycle(Lifecycle::Booting, None), false, true).is_none());
    }

    #[test]
    fn events_decode_from_a_payload_and_from_a_whole_frame() {
        let payload = serde_json::json!({ "event": "model_store_error", "model_id": "m" });
        assert!(matches!(
            decode_event(&payload),
            Some(EngineEvent::ModelStoreError { model_id }) if model_id == "m"
        ));
        let frame = serde_json::json!({ "type": "event", "event": payload });
        assert!(decode_unsolicited(&frame).is_some());
        assert!(decode_unsolicited(&serde_json::json!({ "type": "event" })).is_none());
    }

    #[test]
    fn short_line_is_unchanged() {
        assert_eq!(cap_log_line("hello"), "hello");
    }

    #[test]
    fn long_line_is_cut_on_a_char_boundary_with_a_marker() {
        // 3-byte chars so the 2 KiB cut lands mid-codepoint.
        let line = "\u{20ac}".repeat(2000);
        let out = cap_log_line(&line);
        let dropped = line.len() - (STDERR_LOG_BYTES / 3) * 3;
        assert!(out.ends_with(&format!("\u{2026}(truncated {dropped} bytes)")));
        assert!(out.len() < STDERR_LOG_BYTES + 40);
    }
}
