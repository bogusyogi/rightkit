//! The pill event for a shell cue ([`PillCue`]) and for a committed state
//! ([`pill_look`]), with every word the user reads supplied by the host.

use rightkit_dictation_core::pill::PillEvent;
use rightkit_dictation_core::state::AppState;

use crate::dictation_error::label_for_error;
use crate::shell::PillCue;
use crate::state_decisions::{pill_look, PillLook};

/// The host's pill wording.
#[derive(Clone, Copy)]
pub struct PillLabels {
    pub pasted: &'static str,
    /// Inserted and Enter was part of it.
    pub sent: &'static str,
    pub pasted_unverified: &'static str,
    pub cancelled: &'static str,
    pub ready_to_copy: &'static str,
    pub copied: &'static str,
    pub command_accessibility_denied: &'static str,
    pub command_failed: &'static str,
    /// Wording for a voice command that ran, from the engine's `action` and `detail`.
    pub command_succeeded: fn(&str, Option<&str>) -> String,
}

fn status(label: &str) -> PillEvent {
    PillEvent::Status {
        label: label.to_string(),
    }
}

fn error(label: &str) -> PillEvent {
    PillEvent::Error {
        label: label.to_string(),
    }
}

/// The pill event for a cue the runtime raised.
pub fn event_for_cue(cue: PillCue, labels: &PillLabels) -> PillEvent {
    match cue {
        PillCue::Recording => PillEvent::Recording,
        PillCue::Processing => PillEvent::Processing { cancellable: false },
        PillCue::Voice { level } => PillEvent::Voice { level },
        PillCue::Pasted => status(labels.pasted),
        PillCue::CommandSucceeded { action, detail } => PillEvent::Status {
            label: (labels.command_succeeded)(&action, detail.as_deref()),
        },
        PillCue::CommandFailed {
            accessibility_denied,
        } => error(if accessibility_denied {
            labels.command_accessibility_denied
        } else {
            labels.command_failed
        }),
        PillCue::Error { message } => error(label_for_error(&message)),
    }
}

/// The pill event for a committed state.
pub fn event_for_state(state: &AppState, labels: &PillLabels) -> PillEvent {
    match pill_look(state) {
        PillLook::Idle => PillEvent::Idle,
        PillLook::Recording => PillEvent::Recording,
        PillLook::Processing => PillEvent::Processing { cancellable: false },
        PillLook::Pasted { send_enter } => status(if send_enter {
            labels.sent
        } else {
            labels.pasted
        }),
        PillLook::PastedUnverified => status(labels.pasted_unverified),
        PillLook::Cancelled => status(labels.cancelled),
        PillLook::ReadyToCopy => status(labels.ready_to_copy),
        PillLook::Copied => status(labels.copied),
        PillLook::Error { message } => error(label_for_error(message)),
    }
}

/// The pill event after the pill's visibility setting changed: a session in progress is drawn
/// again, anything else hides the pill.
pub fn event_for_visibility_refresh(state: &AppState, labels: &PillLabels) -> PillEvent {
    match state {
        AppState::Recording { .. } | AppState::Transcribing { .. } | AppState::Pasting { .. } => {
            event_for_state(state, labels)
        }
        _ => PillEvent::Hide,
    }
}

/// Redraw or hide the pill from the runtime's committed state.
pub fn refresh_after_visibility_change(
    labels: &PillLabels,
    show: impl FnOnce(PillEvent),
) -> Result<(), String> {
    let state = crate::runtime_lock::runtime_lock_for_commands()?.app_state();
    show(event_for_visibility_refresh(&state, labels));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_transcript_library::delivery::CopyFallbackReason;

    #[test]
    fn a_visibility_change_hides_a_pill_with_no_session_in_progress() {
        assert_eq!(
            format!(
                "{:?}",
                event_for_visibility_refresh(&AppState::Armed, &LABELS)
            ),
            format!("{:?}", PillEvent::Hide)
        );
    }

    fn succeeded(action: &str, detail: Option<&str>) -> String {
        format!("{action}:{}", detail.unwrap_or_default())
    }

    const LABELS: PillLabels = PillLabels {
        pasted: "pasted",
        sent: "sent",
        pasted_unverified: "unverified",
        cancelled: "cancelled",
        ready_to_copy: "ready",
        copied: "copied",
        command_accessibility_denied: "grant",
        command_failed: "failed",
        command_succeeded: succeeded,
    };

    #[test]
    fn cues_and_states_take_the_host_wording() {
        assert_eq!(
            format!("{:?}", event_for_cue(PillCue::Pasted, &LABELS)),
            format!("{:?}", status("pasted"))
        );
        for (denied, label) in [(true, "grant"), (false, "failed")] {
            let cue = PillCue::CommandFailed {
                accessibility_denied: denied,
            };
            assert_eq!(
                format!("{:?}", event_for_cue(cue, &LABELS)),
                format!("{:?}", error(label))
            );
        }
        assert_eq!(
            format!("{:?}", event_for_state(&AppState::Armed, &LABELS)),
            format!("{:?}", PillEvent::Idle)
        );
    }

    fn label(event: PillEvent) -> String {
        format!("{event:?}")
    }

    fn copied(transcript: &str, reason: CopyFallbackReason) -> AppState {
        AppState::CopiedFallback {
            delivery_id: "delivery-3".to_string(),
            transcript: transcript.to_string(),
            reason,
            send_enter: false,
        }
    }

    #[test]
    fn app_state_routes_to_typed_pill_events() {
        let pasted = |send_enter| AppState::Pasted {
            delivery_id: "delivery-1".to_string(),
            transcript: "hello".to_string(),
            send_enter,
        };
        for (state, expected) in [
            (
                AppState::Recording {
                    session_id: "session-1".to_string(),
                },
                PillEvent::Recording,
            ),
            (
                AppState::Transcribing {
                    session_id: "session-1".to_string(),
                },
                PillEvent::Processing { cancellable: false },
            ),
            (
                AppState::Pasting {
                    session_id: "session-1".to_string(),
                    transcript: "hello".to_string(),
                    send_enter: false,
                },
                PillEvent::Processing { cancellable: false },
            ),
            (pasted(false), status("pasted")),
            (pasted(true), status("sent")),
            (
                copied("hello", CopyFallbackReason::PasteFailed),
                status("copied"),
            ),
            (
                copied("", CopyFallbackReason::EmptyTranscript),
                status("cancelled"),
            ),
            (
                AppState::Error {
                    message: "engine returned error: E_QUALITY_GATE: empty_output".to_string(),
                    last_transcript: None,
                },
                error("No clear speech"),
            ),
        ] {
            assert_eq!(
                label(event_for_state(&state, &LABELS)),
                label(expected),
                "{}",
                crate::state_decisions::state_tag(&state)
            );
        }
    }

    /// A lossy clipboard snapshot leaves the user's clipboard untouched, so the pill must not
    /// claim the transcript was copied.
    #[test]
    fn lossy_snapshot_fallback_says_ready_to_copy_not_copied() {
        let state = copied("hello", CopyFallbackReason::ClipboardLossySnapshot);
        assert_eq!(
            label(event_for_state(&state, &LABELS)),
            label(status("ready"))
        );
    }

    #[test]
    fn written_fallback_still_says_copied() {
        let state = copied("hello", CopyFallbackReason::FocusChanged);
        assert_eq!(
            label(event_for_state(&state, &LABELS)),
            label(status("copied"))
        );
    }
}
