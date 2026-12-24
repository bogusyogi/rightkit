use crate::ClientError;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceCode {
    MicUnsupported,
    MicDenied,
    MicMissing,
    MicBusy,
    MicConstraints,
    MicFailed,
    NoHost,
    HostLost,
    ProtocolMismatch,
    HostUnavailable,
    Timeout,
    Unsupported,
    InputUnreadable,
    TooLarge,
    QueueFull,
    LeaseUnavailable,
    FreeLimit,
    EngineError,
    Cancelled,
    SpeechOutputUnavailable,
    ReadAloudFailed,
}

impl VoiceCode {
    pub const ALL: [VoiceCode; 21] = [
        Self::MicUnsupported,
        Self::MicDenied,
        Self::MicMissing,
        Self::MicBusy,
        Self::MicConstraints,
        Self::MicFailed,
        Self::NoHost,
        Self::HostLost,
        Self::ProtocolMismatch,
        Self::HostUnavailable,
        Self::Timeout,
        Self::Unsupported,
        Self::InputUnreadable,
        Self::TooLarge,
        Self::QueueFull,
        Self::LeaseUnavailable,
        Self::FreeLimit,
        Self::EngineError,
        Self::Cancelled,
        Self::SpeechOutputUnavailable,
        Self::ReadAloudFailed,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MicUnsupported => "mic_unsupported",
            Self::MicDenied => "mic_denied",
            Self::MicMissing => "mic_missing",
            Self::MicBusy => "mic_busy",
            Self::MicConstraints => "mic_constraints",
            Self::MicFailed => "mic_failed",
            Self::NoHost => "no_host",
            Self::HostLost => "host_lost",
            Self::ProtocolMismatch => "protocol_mismatch",
            Self::HostUnavailable => "host_unavailable",
            Self::Timeout => "timeout",
            Self::Unsupported => "unsupported",
            Self::InputUnreadable => "input_unreadable",
            Self::TooLarge => "too_large",
            Self::QueueFull => "queue_full",
            Self::LeaseUnavailable => "lease_unavailable",
            Self::FreeLimit => "free_limit",
            Self::EngineError => "engine_error",
            Self::Cancelled => "cancelled",
            Self::SpeechOutputUnavailable => "speech_output_unavailable",
            Self::ReadAloudFailed => "read_aloud_failed",
        }
    }

    pub fn from_client(error: &ClientError) -> Self {
        match error {
            ClientError::NoService | ClientError::NoLiveHost => Self::NoHost,
            ClientError::HandoffRetry | ClientError::HostGone | ClientError::Io(_) => {
                Self::HostLost
            }
            ClientError::ProtocolMismatch { .. } => Self::ProtocolMismatch,
            ClientError::Timeout => Self::Timeout,
            ClientError::Cancelled => Self::Cancelled,
            ClientError::Unsupported(_) => Self::Unsupported,
            ClientError::InputUnreadable { .. } => Self::InputUnreadable,
            ClientError::StageLimitExceeded { .. } => Self::TooLarge,
            ClientError::Engine { code, message } => Self::from_engine(code, message),
            _ => Self::EngineError,
        }
    }

    fn from_engine(code: &str, message: &str) -> Self {
        match code {
            "unavailable" | "speech_service_engine_unavailable" => Self::HostUnavailable,
            "E_QUEUE_FULL" => Self::QueueFull,
            "model_lease_unavailable" => Self::LeaseUnavailable,
            "speech_service_host_handoff" => Self::HostLost,
            "E_PERMISSION" => Self::InputUnreadable,
            _ if message.starts_with("Free transcription is limited") => Self::FreeLimit,
            _ => Self::EngineError,
        }
    }

    pub fn from_capture(detail: &str) -> Self {
        let d = detail.to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|w| d.contains(w));
        if has(&[
            "permission",
            "denied",
            "not allowed",
            "not authorized",
            "authoriz",
        ]) {
            Self::MicDenied
        } else if has(&[
            "no input device",
            "no default",
            "device not found",
            "not found",
            "no device",
        ]) {
            Self::MicMissing
        } else if has(&["busy", "in use", "exclusive"]) {
            Self::MicBusy
        } else if has(&["unsupported", "not supported", "sample rate", "config"]) {
            Self::MicConstraints
        } else {
            Self::MicFailed
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct VoiceFailure {
    pub code: VoiceCode,
}

impl VoiceFailure {
    /// What a caller that may not use dictation is answered: `Unsupported`.
    pub fn refused_caller() -> Self {
        VoiceCode::Unsupported.into()
    }

    /// The result of [`super::Dictation::start`] run on a host's blocking thread. A task that did
    /// not finish is `MicFailed`.
    pub fn joined_start<T, E>(joined: Result<Result<T, Self>, E>) -> Result<T, Self> {
        joined.unwrap_or_else(|_| Err(VoiceCode::MicFailed.into()))
    }

    /// The result of [`super::Dictation::stop`] run on a host's blocking thread. A task that did
    /// not finish is `EngineError`.
    pub fn joined_stop<T, E>(joined: Result<Result<T, Self>, E>) -> Result<T, Self> {
        joined.unwrap_or_else(|_| Err(VoiceCode::EngineError.into()))
    }
}

impl From<VoiceCode> for VoiceFailure {
    fn from(code: VoiceCode) -> Self {
        Self { code }
    }
}
