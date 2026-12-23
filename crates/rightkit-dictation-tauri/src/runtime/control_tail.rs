// Shared imports live on the module root (runtime.rs); `use super::*` keeps
// this file on the same namespace the include!-based layout provided.
#[allow(unused_imports)]
use super::*;

pub fn engine_state_snapshot_is_transcribing_session(state: &str, session_id: &str) -> bool {
    state == format!("Transcribing {{ session_id: {session_id:?} }}")
}

pub fn sidecar_file_transcribe_timeout(path: &std::path::Path) -> Duration {
    let size_mb = std::fs::metadata(path)
        .map(|m| m.len() / (1024 * 1024))
        .unwrap_or(0);
    let timeout_secs = size_mb
        .saturating_mul(2)
        .saturating_add(SIDECAR_FILE_TRANSCRIBE_TIMEOUT_MIN_SECS)
        .clamp(
            SIDECAR_FILE_TRANSCRIBE_TIMEOUT_MIN_SECS,
            SIDECAR_FILE_TRANSCRIBE_TIMEOUT_MAX_SECS,
        );
    Duration::from_secs(timeout_secs)
}

#[derive(Debug, PartialEq, Eq)]
pub enum SidecarControlTail {
    Deliver,
    Reset,
}

pub fn apply_sidecar_control_tail(
    transcript: &mut String,
    want_enter: &mut bool,
) -> SidecarControlTail {
    let Some(command) = rightkit_text_polish::text_pipeline::parse_control_command(transcript)
    else {
        return SidecarControlTail::Deliver;
    };
    use rightkit_text_polish::text_pipeline::ControlIntent;
    match command.intent {
        ControlIntent::Cancel => SidecarControlTail::Reset,
        ControlIntent::Stop | ControlIntent::Send => {
            *transcript = command.clean_text;
            if matches!(command.intent, ControlIntent::Send) {
                *want_enter = true;
            }
            SidecarControlTail::Deliver
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        apply_sidecar_control_tail, engine_state_snapshot_is_transcribing_session,
        SidecarControlTail,
    };

    #[test]
    fn shell_strips_sidecar_control_tail_before_delivery() {
        let mut text = "Keep this Zephyr stop".to_string();
        let mut enter = false;
        assert_eq!(
            apply_sidecar_control_tail(&mut text, &mut enter),
            SidecarControlTail::Deliver
        );
        assert_eq!(text, "Keep this");
        assert!(!enter);
    }

    #[test]
    fn shell_preserves_send_intent_from_sidecar_control_tail() {
        let mut text = "Ship it Zephyr send".to_string();
        let mut enter = false;
        assert_eq!(
            apply_sidecar_control_tail(&mut text, &mut enter),
            SidecarControlTail::Deliver
        );
        assert_eq!(text, "Ship it");
        assert!(enter);
    }

    #[test]
    fn shell_cancel_tail_resets_without_delivery() {
        let mut text = "Ignore this Zephyr cancel".to_string();
        let mut enter = false;
        assert_eq!(
            apply_sidecar_control_tail(&mut text, &mut enter),
            SidecarControlTail::Reset
        );
        assert_eq!(text, "Ignore this Zephyr cancel");
        assert!(!enter);
    }

    #[test]
    fn sidecar_state_probe_recognizes_matching_transcribe_session() {
        assert!(engine_state_snapshot_is_transcribing_session(
            r#"Transcribing { session_id: "session-18" }"#,
            "session-18"
        ));
        assert!(!engine_state_snapshot_is_transcribing_session(
            r#"Transcribing { session_id: "session-17" }"#,
            "session-18"
        ));
        assert!(!engine_state_snapshot_is_transcribing_session(
            "Idle",
            "session-18"
        ));
    }
}
