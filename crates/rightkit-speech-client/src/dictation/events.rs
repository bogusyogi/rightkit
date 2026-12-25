use serde_json::{json, Map, Value};

use super::code::VoiceCode;

#[derive(Debug, Clone, PartialEq)]
pub enum VoiceEvent {
    SessionStart,
    SessionEnd,
    MicOpened,
    MicClosed,
    /// The microphone was lost while recording; what it heard is transcribed.
    CutShort {
        code: VoiceCode,
    },
    TranscriptionRequested {
        request_id: String,
        size: u64,
        duration_ms: u64,
    },
    Queued {
        position: u32,
        reason: String,
    },
    Completed {
        ms: u64,
    },
    Failed {
        code: VoiceCode,
    },
}

impl VoiceEvent {
    /// Whether this event reports a failure.
    pub fn is_failure(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::SessionStart => "voice_session_start",
            Self::SessionEnd => "voice_session_end",
            Self::MicOpened => "voice_mic_opened",
            Self::MicClosed => "voice_mic_closed",
            Self::CutShort { .. } => "voice_cut_short",
            Self::TranscriptionRequested { .. } => "voice_transcription_requested",
            Self::Queued { .. } => "voice_queued",
            Self::Completed { .. } => "voice_completed",
            Self::Failed { .. } => "voice_failed",
        }
    }

    pub fn fields(&self) -> Map<String, Value> {
        let value = match self {
            Self::TranscriptionRequested {
                request_id,
                size,
                duration_ms,
            } => {
                json!({"request_id": request_id, "size": size, "duration_ms": duration_ms})
            }
            Self::Queued { position, reason } => json!({"position": position, "reason": reason}),
            Self::Completed { ms } => json!({"ms": ms}),
            Self::Failed { code } | Self::CutShort { code } => json!({"code": code.as_str()}),
            _ => json!({}),
        };
        match value {
            Value::Object(map) => map,
            _ => Map::new(),
        }
    }
}

/// Receives a session's events. A receiver must not call back into `Dictation` from `emit`: the
/// session's last events are sent while it is held, so the call would never return.
pub trait VoiceEvents: Send + Sync {
    fn emit(&self, event: &VoiceEvent);
}
