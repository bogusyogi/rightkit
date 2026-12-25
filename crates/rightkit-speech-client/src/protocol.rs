//! Contract types: discovery files, roles, transcript types and the v1
//! `EngineFrame` envelope. Field names and values are HeardRight's v1 wire
//! format, unchanged. Everything added for protocol minor 1 (engine selection,
//! language, engine inventory, progress) is optional on the wire.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{json, Value};

use crate::capture::{CaptureCommand, CaptureReply};

pub const SPEECH_FAMILY: &str = "parakeet-tdt-v3";
/// The service name under `<suite>/runtime/`: HeardRight's `speech-service` directory.
pub const SERVICE_NAME: &str = "speech-service";
pub const SERVICE_PROTOCOL_MAJOR: u32 = 1;
/// Minor 0: HeardRight's original host (Parakeet only, no progress frames).
pub const SERVICE_PROTOCOL_MINOR: u32 = 0;
/// Minor 1 (additive): engine inventory in capabilities, optional `engine` and
/// `language` on file requests, `engine`/`language` echoed in results, and
/// `file_transcription_progress` frames. A client sends the new fields only to a
/// host whose `service.json` says `protocol_minor >= 1`.
pub const SERVICE_PROTOCOL_MINOR_ENGINES: u32 = 1;
/// Minor 2 (additive): optional `verbatim: true` on file requests — raw ASR
/// words with the model's own timings: no filler (`uh`/`um`) removal and no
/// cleanup that drops, merges or reorders words. A host that honours it lists
/// [`CAPABILITY_VERBATIM`] in its capabilities; clients send `verbatim` only to
/// such a host and refuse otherwise, so editing apps never get a cleaned
/// transcript silently.
pub const SERVICE_PROTOCOL_MINOR_VERBATIM: u32 = 2;
pub const CAPABILITY_FILE_TRANSCRIPTION: &str = "file_transcription";
pub const CAPABILITY_VERBATIM: &str = "file_transcription_verbatim";
/// Minor 3 (additive): the explicit job-queue contract, advertised as
/// [`CAPABILITY_QUEUE`]. A host that lists it:
///
/// 1. answers every file request at once with a `file_transcription_progress`
///    frame: `state: "queued"`, `job_id` (= the request's `request_id`),
///    `position` (0 = next) and `reason` (`dictation_active` / `behind_jobs` /
///    `loading_model`);
/// 2. re-sends the job's current state on every change and at least every
///    [`QUEUE_KEEPALIVE_MS`] while it holds the job;
/// 3. reports `state: "running"` with `fraction`, then the result or a typed error;
/// 4. treats `request_id` as the idempotency key: a file request whose
///    `request_id` matches a queued or running job attaches to that job instead
///    of enqueueing it twice, and one matching a job finished within
///    [`QUEUE_RESULT_RETENTION_MS`] gets the stored result again;
/// 5. answers `file_transcription_status {job_id}` with one progress frame, the
///    stored result, or [`ERROR_JOB_UNKNOWN`].
///
/// Clients of such a host never time out on silence: the host is gone only when
/// the connection closes, its pid dies, or `service.json` is withdrawn or
/// replaced. The client then re-discovers and resubmits with the same `request_id`.
pub const SERVICE_PROTOCOL_MINOR_QUEUE: u32 = 3;
pub const CAPABILITY_QUEUE: &str = "file_transcription_queue";
pub const SCHEMA_STATUS: &str = "file_transcription_status";
/// Minor 3: no queued, running or recently finished job has that id. Not retryable; resubmit.
pub const ERROR_JOB_UNKNOWN: &str = "speech_service_job_unknown";
/// Minor 3: the host's maximum interval between job-state frames.
pub const QUEUE_KEEPALIVE_MS: u64 = 2_000;
/// Minor 3: how long a host keeps a finished job's result for re-attach.
pub const QUEUE_RESULT_RETENTION_MS: u64 = 600_000;
/// Minor 4 (additive): a cancel frame and capture ownership.
///
/// 1. A host that lists [`CAPABILITY_CANCEL`] accepts a [`SCHEMA_CANCEL`] frame
///    (`{kind: "request_cancel", job_id}`) on the connection that submitted the job, or
///    on another one: it stops the job (queued or running) and discards its result.
///    The sender does not wait for a reply and the host may send none. A client that
///    cancels a file request sends it before it closes the connection, to a host that
///    lists the capability; to any other host nothing changes (the connection just closes).
/// 2. A host that lists [`CAPABILITY_CAPTURE`] arbitrates the microphone through
///    [`SCHEMA_CAPTURE`] frames (`capture_acquire`, `capture_heartbeat`,
///    `capture_release`, `capture_cancel`) and answers with a `capture_state` frame.
///    Priority is HeardRight dictation, then Pulse conversation, then batch; one mode is
///    active at a time; a meeting is never silently preempted; a stuck owner is fenced
///    and the capture is not handed on until its release is proven. The rules are in
///    [`crate::CaptureArbiter`].
///
/// Old hosts do not list either capability and reject the new schemas as not allowed; old
/// clients never send them. A client sends them only to a host whose `service.json` says
/// `protocol_minor >= 4` and whose capabilities list the matching entry.
pub const SERVICE_PROTOCOL_MINOR_CAPTURE: u32 = 4;
pub const CAPABILITY_CANCEL: &str = "request_cancel";
pub const CAPABILITY_CAPTURE: &str = "capture_ownership";
pub const SCHEMA_CANCEL: &str = "request_cancel";
pub const SCHEMA_CAPTURE: &str = "capture_control";
pub const ERROR_HOST_HANDOFF: &str = "speech_service_host_handoff";
pub const ERROR_NOT_ALLOWED: &str = "speech_service_request_not_allowed";
/// Minor 1: the requested engine is unknown, not installed, or not ready. Not retryable.
pub const ERROR_ENGINE_UNAVAILABLE: &str = "speech_service_engine_unavailable";
pub const SCHEMA_PROGRESS: &str = "file_transcription_progress";
pub const SERVICE_ALLOWED_SCHEMAS: &[&str] = &[
    "engine_health",
    "engine_capabilities",
    "engine_info",
    "file_transcription_request",
    "file_transcription_status",
];
/// The request schemas a minor-4 host accepts in addition to [`SERVICE_ALLOWED_SCHEMAS`].
pub const SERVICE_ALLOWED_SCHEMAS_CAPTURE: &[&str] = &[SCHEMA_CANCEL, SCHEMA_CAPTURE];
/// Minor 5 (additive): session events and the conversation-engine inventory.
///
/// 1. A host that lists [`CAPABILITY_SESSION_EVENTS`] accepts a [`SCHEMA_SESSION_CONTROL`]
///    frame (`session_subscribe` with a [`SessionSubscription`], or `session_unsubscribe`) and
///    from then on writes one [`SCHEMA_SESSION_EVENT`] frame on that connection for every
///    session change: listening, partial words, final words, routed, task state
///    ([`SessionEvent`]). Each frame carries the session id in the envelope `session_id`, a
///    per-connection `seq` that starts at 1 and rises by one, and the `utterance_id` when the
///    host has one. A subscriber that sets `renders` true draws the session itself, so the
///    pill may run report-only. Event frames are host to client only and are never request
///    schemas.
/// 2. A host that lists [`CAPABILITY_CONVERSATION_ENGINE`] adds `conversation_engines`
///    (a list of [`ConversationEngineInfo`]) to its capabilities payload. A cascade engine is
///    built from separate parts; a duplex engine is one speech model. A tool call from either
///    kind is a proposal for the ladder, never an effect.
///
/// Old hosts list neither capability and reject the control schema as not allowed; old clients
/// never send it. A client sends it only to a host whose `service.json` says
/// `protocol_minor >= 5` and whose capabilities list the matching entry.
pub const SERVICE_PROTOCOL_MINOR_SESSION: u32 = 5;
pub const CAPABILITY_SESSION_EVENTS: &str = "session_events";
pub const CAPABILITY_CONVERSATION_ENGINE: &str = "conversation_engine";
pub const SCHEMA_SESSION_CONTROL: &str = "session_control";
pub const SCHEMA_SESSION_EVENT: &str = "session_event";
/// The request schemas a minor-5 host accepts in addition to [`SERVICE_ALLOWED_SCHEMAS`] and
/// [`SERVICE_ALLOWED_SCHEMAS_CAPTURE`].
pub const SERVICE_ALLOWED_SCHEMAS_SESSION: &[&str] = &[SCHEMA_SESSION_CONTROL];
const KIND_SESSION_SUBSCRIBE: &str = "session_subscribe";
const KIND_SESSION_UNSUBSCRIBE: &str = "session_unsubscribe";
const ENGINE_PROTOCOL_MAJOR: u16 = 1;
const ENGINE_PROTOCOL_MINOR: u16 = 0;
const ENGINE_SCHEMA_VERSION: u16 = 1;
const SERVICE_ENGINE_VERSION: &str = "rightkit-speech-client";

pub const ENGINE_PARAKEET: &str = "parakeet";
pub const ENGINE_WHISPER: &str = "whisper";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostRole {
    HeardRightShell,
    HeardRightHeadless,
    ScrapeRight,
    CutRight,
    /// Prana, hosting the engine only where no HeardRight is installed. Outranked by every role
    /// except [`HostRole::Neutral`].
    Prana,
    /// A caller that is no app's host, such as `right-ctl` (since 0.5.3, finding F07). Ranked
    /// below every other role, so it never asks a running host to yield: it uses whichever host
    /// runs, or starts the installed HeardRight. Wire value `neutral`.
    Neutral,
}

impl HostRole {
    pub fn rank(self) -> u8 {
        match self {
            Self::HeardRightShell => 0,
            Self::HeardRightHeadless => 1,
            Self::ScrapeRight => 2,
            Self::CutRight => 3,
            Self::Prana => 4,
            Self::Neutral => 5,
        }
    }
    pub fn outranks(self, other: Self) -> bool {
        self.rank() < other.rank()
    }
    /// The wire value (`service.json` `role`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::HeardRightShell => "heard_right_shell",
            Self::HeardRightHeadless => "heard_right_headless",
            Self::ScrapeRight => "scrape_right",
            Self::CutRight => "cut_right",
            Self::Prana => "prana",
            Self::Neutral => "neutral",
        }
    }
    pub fn from_wire(s: &str) -> Option<Self> {
        [
            Self::HeardRightShell,
            Self::HeardRightHeadless,
            Self::ScrapeRight,
            Self::CutRight,
            Self::Prana,
            Self::Neutral,
        ]
        .into_iter()
        .find(|r| r.as_str() == s)
    }
    /// `HR_SPEECH_SERVICE_ROLE` values (the engine's override spelling).
    pub fn parse_env(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "scraperight" => Some(Self::ScrapeRight),
            "cutright" => Some(Self::CutRight),
            "prana" => Some(Self::Prana),
            "neutral" => Some(Self::Neutral),
            "heardright_shell" | "heardright" => Some(Self::HeardRightShell),
            "heardright_headless" => Some(Self::HeardRightHeadless),
            _ => None,
        }
    }
    /// Role -> rank table for `rightkit_daemon::ServiceConfig::known_roles`.
    pub fn rank_table() -> std::collections::BTreeMap<String, u8> {
        [
            Self::HeardRightShell,
            Self::HeardRightHeadless,
            Self::ScrapeRight,
            Self::CutRight,
            Self::Prana,
            Self::Neutral,
        ]
        .into_iter()
        .map(|r| (r.as_str().to_string(), r.rank()))
        .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceRecord {
    pub protocol_major: u32,
    pub protocol_minor: u32,
    pub role: HostRole,
    pub pid: u32,
    pub endpoint: String,
    pub engine_version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakeoverRequest {
    pub role: HostRole,
    pub pid: u32,
    pub requested_at_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledEngine {
    pub engine_path: PathBuf,
    pub engine_version: String,
}

pub fn service_dir(root: &Path) -> PathBuf {
    root.join("runtime").join(SERVICE_NAME)
}
pub fn service_record_path(root: &Path) -> PathBuf {
    service_dir(root).join("service.json")
}
pub fn takeover_request_path(root: &Path) -> PathBuf {
    service_dir(root).join("takeover.json")
}
pub fn installed_heardright_path(root: &Path) -> PathBuf {
    service_dir(root).join("installed").join("heardright.json")
}

/// HeardRight's endpoint naming. Windows: `\\.\pipe\orthic-labs-speech-<user_tag>-<fnv1a8(root)>`
/// (`user_tag` is the current user's SID). Unix: `<service_dir>/speech.sock`.
pub fn endpoint_for(root: &Path, user_tag: &str) -> String {
    if cfg!(windows) {
        format!(
            r"\\.\pipe\orthic-labs-speech-{user_tag}-{}",
            suite_root_tag(root)
        )
    } else {
        service_dir(root)
            .join("speech.sock")
            .to_string_lossy()
            .into_owned()
    }
}

fn suite_root_tag(root: &Path) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in root
        .to_string_lossy()
        .to_lowercase()
        .replace('\\', "/")
        .trim_end_matches('/')
        .bytes()
    {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// One word with its timing in milliseconds: the suite-wide type owned by
/// `rightkit-transcript` (wire fields `text`, `start_ms`, `end_ms`, unchanged; an
/// optional `source_ms: [start, end]` is present only when the host sets it, is
/// omitted when absent, and a payload without it still parses).
pub use rightkit_transcript::TimedWord;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileTranscript {
    pub text: String,
    pub srt: String,
    pub vtt: String,
    #[serde(default)]
    pub words: Vec<TimedWord>,
}

/// Which engine should decode. On the wire a bare string: `"auto"`,
/// `"parakeet"`, `"whisper"`, or any future engine id the host reports in its
/// capabilities. Omitted on the wire = the host's current default (Parakeet on
/// a v1.0 host).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum EngineSelector {
    /// The host picks by language and readiness.
    #[default]
    Auto,
    Named(String),
}

impl EngineSelector {
    pub fn parakeet() -> Self {
        Self::Named(ENGINE_PARAKEET.into())
    }
    pub fn whisper() -> Self {
        Self::Named(ENGINE_WHISPER.into())
    }
    pub fn as_str(&self) -> &str {
        match self {
            Self::Auto => "auto",
            Self::Named(n) => n,
        }
    }
    pub fn parse(s: &str) -> Self {
        let s = s.trim().to_ascii_lowercase();
        if s.is_empty() || s == "auto" {
            Self::Auto
        } else {
            Self::Named(s)
        }
    }
}

impl fmt::Display for EngineSelector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
impl Serialize for EngineSelector {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}
impl<'de> Deserialize<'de> for EngineSelector {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self::parse(&String::deserialize(d)?))
    }
}

/// One engine a host can run, from the minor-1 capabilities payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    /// `parakeet`, `whisper`, or a future id.
    pub id: String,
    /// BCP-47-ish language codes the engine decodes; empty = unspecified/multilingual.
    #[serde(default)]
    pub languages: Vec<String>,
    /// Installed and able to decode now.
    #[serde(default)]
    pub ready: bool,
    /// Currently resident in memory (a ready engine may still need a cold load).
    #[serde(default)]
    pub loaded: bool,
    #[serde(default)]
    pub model: Option<String>,
}

/// Parsed capabilities response.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Capabilities {
    pub capabilities: Vec<String>,
    /// Engine inventory. A v1.0 host reports none; [`Capabilities::engines_or_default`] supplies Parakeet.
    pub engines: Vec<EngineInfo>,
}

impl Capabilities {
    pub fn supports_file_transcription(&self) -> bool {
        self.capabilities
            .iter()
            .any(|c| c == CAPABILITY_FILE_TRANSCRIPTION)
    }
    /// The host honours `verbatim` file requests (minor 2).
    pub fn supports_verbatim(&self) -> bool {
        self.capabilities.iter().any(|c| c == CAPABILITY_VERBATIM)
    }
    /// The host implements the minor-3 job-queue contract.
    pub fn supports_queue(&self) -> bool {
        self.capabilities.iter().any(|c| c == CAPABILITY_QUEUE)
    }
    /// The host accepts a cancel frame (minor 4).
    pub fn supports_cancel(&self) -> bool {
        self.capabilities.iter().any(|c| c == CAPABILITY_CANCEL)
    }
    /// The host arbitrates capture ownership (minor 4).
    pub fn supports_capture(&self) -> bool {
        self.capabilities.iter().any(|c| c == CAPABILITY_CAPTURE)
    }
    /// The host publishes session events (minor 5).
    pub fn supports_session_events(&self) -> bool {
        self.capabilities
            .iter()
            .any(|c| c == CAPABILITY_SESSION_EVENTS)
    }
    /// The host lists conversation engines (minor 5).
    pub fn supports_conversation_engine(&self) -> bool {
        self.capabilities
            .iter()
            .any(|c| c == CAPABILITY_CONVERSATION_ENGINE)
    }
    pub fn engines_or_default(&self) -> Vec<EngineInfo> {
        if self.engines.is_empty() && self.supports_file_transcription() {
            vec![EngineInfo {
                id: ENGINE_PARAKEET.into(),
                languages: vec![],
                ready: true,
                loaded: false,
                model: Some(SPEECH_FAMILY.into()),
            }]
        } else {
            self.engines.clone()
        }
    }
    pub fn engine(&self, id: &str) -> Option<EngineInfo> {
        self.engines_or_default().into_iter().find(|e| e.id == id)
    }
    /// Ready engines able to decode `language` (all ready engines when `language` is `None`
    /// or an engine lists no languages).
    pub fn ready_for(&self, language: Option<&str>) -> Vec<EngineInfo> {
        self.engines_or_default()
            .into_iter()
            .filter(|e| {
                e.ready
                    && language.is_none_or(|l| {
                        e.languages.is_empty()
                            || e.languages.iter().any(|x| x.eq_ignore_ascii_case(l))
                    })
            })
            .collect()
    }
}

/// Transcript plus which engine produced it (minor-1 hosts; `None` from a v1.0 host, which is Parakeet).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileTranscriptResult {
    pub transcript: FileTranscript,
    pub engine: Option<String>,
    pub language: Option<String>,
}

/// Minor-1 progress report from the host.
#[derive(Debug, Clone, PartialEq)]
pub struct HostProgress {
    /// 0.0..=1.0 when the host knows it.
    pub fraction: Option<f32>,
    pub state: ProgressState,
    pub message: Option<String>,
    /// Minor 3: the job id (= the file request's `request_id`).
    pub job_id: Option<String>,
    /// Minor 3, queued only: jobs ahead of this one (0 = next).
    pub position: Option<u32>,
    /// Minor 3, queued only: why the job is waiting.
    pub reason: Option<QueueReason>,
}

/// Why a minor-3 job is waiting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueReason {
    DictationActive,
    BehindJobs,
    LoadingModel,
    Other(String),
}

impl QueueReason {
    /// Another app holds the speech model; the queued job has asked it to yield. It arrives as
    /// [`Self::Other`], so exhaustive matches in published hosts keep compiling.
    pub const WAITING_FOR_MODEL_LEASE: &'static str = "waiting_for_model_lease";

    pub fn is_waiting_for_model_lease(&self) -> bool {
        matches!(self, Self::Other(reason) if reason == Self::WAITING_FOR_MODEL_LEASE)
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::DictationActive => "dictation_active",
            Self::BehindJobs => "behind_jobs",
            Self::LoadingModel => "loading_model",
            Self::Other(s) => s,
        }
    }
    pub fn from_wire(s: &str) -> Self {
        match s {
            "dictation_active" => Self::DictationActive,
            "behind_jobs" => Self::BehindJobs,
            "loading_model" => Self::LoadingModel,
            o => Self::Other(o.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgressState {
    Queued,
    Running,
    /// File work yields to dictation; the host keeps sending these so a stall timer does not fire.
    PausedForDictation,
    Other(String),
}

impl ProgressState {
    fn from_wire(s: &str) -> Self {
        match s {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "paused_for_dictation" => Self::PausedForDictation,
            o => Self::Other(o.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceErrorPayload {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    #[serde(default)]
    pub diagnostics: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceEnvelope {
    pub protocol_major: u16,
    pub protocol_minor: u16,
    pub schema_name: String,
    pub schema_version: u16,
    pub engine_version: String,
    pub request_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    pub trace_id: String,
    #[serde(default)]
    pub payload: Option<Value>,
    #[serde(default)]
    pub error: Option<ServiceErrorPayload>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceRequest {
    Health,
    Capabilities,
    Info,
    FileTranscription {
        path: String,
    },
    /// Minor 3: one-shot query for a job's state.
    Status {
        job_id: String,
    },
}

/// A request frame as a minor-4 host sees it: the v1 requests plus the cancel frame and
/// capture commands. [`ServiceEnvelope::request`] is unchanged and still knows only the v1
/// requests, so existing exhaustive matches on [`ServiceRequest`] keep compiling.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExtendedRequest {
    /// Any request [`ServiceEnvelope::request`] accepts.
    Base(ServiceRequest),
    /// Minor 4: stop a queued or running job. Fire and forget.
    Cancel { job_id: String },
    /// Minor 4: a capture-ownership command.
    Capture(CaptureCommand),
    /// Minor 5: start receiving session events on this connection.
    SessionSubscribe(SessionSubscription),
    /// Minor 5: stop receiving session events on this connection.
    SessionUnsubscribe { subscriber: String },
}

/// Minor 5: who is listening to session events and whether it draws them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSubscription {
    /// A short stable name for the subscriber, such as `notch`.
    pub subscriber: String,
    /// True when the subscriber draws the listening state and the words itself, so the pill
    /// may run report-only. False for a subscriber that only observes.
    pub renders: bool,
}

/// Minor 5: where an utterance went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionRoute {
    Command,
    Handoff,
    Dictation,
    Other(String),
}

impl SessionRoute {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Command => "command",
            Self::Handoff => "handoff",
            Self::Dictation => "dictation",
            Self::Other(s) => s,
        }
    }
    pub fn from_wire(s: &str) -> Self {
        match s {
            "command" => Self::Command,
            "handoff" => Self::Handoff,
            "dictation" => Self::Dictation,
            o => Self::Other(o.into()),
        }
    }
}

/// Minor 5: one change in a speech session.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SessionEvent {
    Listening,
    Partial {
        text: String,
    },
    Final {
        text: String,
    },
    Routed {
        route: SessionRoute,
    },
    /// `state` is the host's own word for the task state; the speech crates do not interpret it.
    TaskState {
        task_id: String,
        state: String,
    },
}

/// Minor 5: a [`SessionEvent`] with its order and utterance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEventFrame {
    pub seq: u64,
    pub utterance_id: Option<String>,
    pub event: SessionEvent,
}

impl SessionEventFrame {
    fn to_payload(&self) -> Value {
        let mut payload = json!({"kind": SCHEMA_SESSION_EVENT, "seq": self.seq});
        if let Some(id) = &self.utterance_id {
            payload["utterance_id"] = json!(id);
        }
        match &self.event {
            SessionEvent::Listening => payload["event"] = json!("listening"),
            SessionEvent::Partial { text } => {
                payload["event"] = json!("partial");
                payload["text"] = json!(text);
            }
            SessionEvent::Final { text } => {
                payload["event"] = json!("final");
                payload["text"] = json!(text);
            }
            SessionEvent::Routed { route } => {
                payload["event"] = json!("routed");
                payload["route"] = json!(route.as_str());
            }
            SessionEvent::TaskState { task_id, state } => {
                payload["event"] = json!("task_state");
                payload["task_id"] = json!(task_id);
                payload["state"] = json!(state);
            }
        }
        payload
    }

    fn from_payload(payload: &Value) -> Option<Self> {
        (payload.get("kind").and_then(Value::as_str) == Some(SCHEMA_SESSION_EVENT)).then_some(())?;
        let text = || {
            payload
                .get("text")
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        let field = |name: &str| {
            payload
                .get(name)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let event = match payload.get("event").and_then(Value::as_str)? {
            "listening" => SessionEvent::Listening,
            "partial" => SessionEvent::Partial { text: text()? },
            "final" => SessionEvent::Final { text: text()? },
            "routed" => SessionEvent::Routed {
                route: SessionRoute::from_wire(&field("route")?),
            },
            "task_state" => SessionEvent::TaskState {
                task_id: field("task_id")?,
                state: field("state")?,
            },
            _ => return None,
        };
        Some(Self {
            seq: payload.get("seq").and_then(Value::as_u64)?,
            utterance_id: field("utterance_id"),
            event,
        })
    }
}

/// Minor 5: how a conversation engine is built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConversationEngineKind {
    /// Separate parts: a turn model, a streaming recogniser, the ladder, streaming speech out.
    Cascade,
    /// One speech model that listens and speaks.
    Duplex,
    Other(String),
}

impl ConversationEngineKind {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Cascade => "cascade",
            Self::Duplex => "duplex",
            Self::Other(s) => s,
        }
    }
    pub fn from_wire(s: &str) -> Self {
        match s {
            "cascade" => Self::Cascade,
            "duplex" => Self::Duplex,
            o => Self::Other(o.into()),
        }
    }
}

impl Serialize for ConversationEngineKind {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}
impl<'de> Deserialize<'de> for ConversationEngineKind {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Self::from_wire(&String::deserialize(d)?))
    }
}

/// Minor 5: one conversation engine a host can run, from the `conversation_engines` list in
/// the capabilities payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationEngineInfo {
    pub id: String,
    pub kind: ConversationEngineKind,
    /// Installed and able to run now.
    #[serde(default)]
    pub ready: bool,
    /// Currently resident in memory.
    #[serde(default)]
    pub loaded: bool,
    #[serde(default)]
    pub model: Option<String>,
}

/// Minor-1 optional fields of a file request (see [`ServiceEnvelope::file_options`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FileOptions {
    pub engine: Option<EngineSelector>,
    pub language: Option<String>,
    /// Minor 2: raw words, no disfluency removal (see [`SERVICE_PROTOCOL_MINOR_VERBATIM`]).
    pub verbatim: bool,
}

impl ServiceEnvelope {
    fn base(
        schema_name: &str,
        request_id: &str,
        trace_id: &str,
        payload: Option<Value>,
        error: Option<ServiceErrorPayload>,
    ) -> Self {
        Self {
            protocol_major: ENGINE_PROTOCOL_MAJOR,
            protocol_minor: ENGINE_PROTOCOL_MINOR,
            schema_name: schema_name.into(),
            schema_version: ENGINE_SCHEMA_VERSION,
            engine_version: SERVICE_ENGINE_VERSION.into(),
            request_id: request_id.into(),
            session_id: None,
            trace_id: trace_id.into(),
            payload,
            error,
        }
    }
    pub fn health(request_id: &str, trace_id: &str) -> Self {
        Self::base(
            "engine_health",
            request_id,
            trace_id,
            Some(json!({"kind":"health","status":"ok","diagnostics":null})),
            None,
        )
    }
    pub fn capabilities(request_id: &str, trace_id: &str) -> Self {
        Self::base(
            "engine_capabilities",
            request_id,
            trace_id,
            Some(json!({"kind":"capabilities","capabilities":["file_transcription"]})),
            None,
        )
    }
    /// Minor-1 capabilities response carrying the engine inventory.
    pub fn capabilities_with_engines(
        request_id: &str,
        trace_id: &str,
        engines: &[EngineInfo],
    ) -> Self {
        Self::capabilities_full(request_id, trace_id, engines, false)
    }
    /// Capabilities response; `verbatim` advertises [`CAPABILITY_VERBATIM`] (minor 2).
    /// Only set it when the host really skips filler removal for `verbatim` requests.
    pub fn capabilities_full(
        request_id: &str,
        trace_id: &str,
        engines: &[EngineInfo],
        verbatim: bool,
    ) -> Self {
        let extra: &[&str] = if verbatim {
            &[CAPABILITY_VERBATIM]
        } else {
            &[]
        };
        Self::capabilities_with(request_id, trace_id, engines, extra)
    }
    /// Capabilities response listing `file_transcription` plus `extra`
    /// (for example [`CAPABILITY_VERBATIM`], [`CAPABILITY_QUEUE`]). List only what the host implements.
    pub fn capabilities_with(
        request_id: &str,
        trace_id: &str,
        engines: &[EngineInfo],
        extra: &[&str],
    ) -> Self {
        let mut capabilities = vec![CAPABILITY_FILE_TRANSCRIPTION];
        capabilities.extend(
            extra
                .iter()
                .copied()
                .filter(|c| *c != CAPABILITY_FILE_TRANSCRIPTION),
        );
        Self::base(
            "engine_capabilities",
            request_id,
            trace_id,
            Some(json!({"kind":"capabilities","capabilities":capabilities,"engines":engines})),
            None,
        )
    }
    pub fn info(
        request_id: &str,
        trace_id: &str,
        cold_load_s: Option<f64>,
        engine_version: Option<String>,
    ) -> Self {
        Self::base(
            "engine_info",
            request_id,
            trace_id,
            Some(
                json!({"kind":"engine_info","mode":"speech_service","cold_load_s":cold_load_s,"engine_version":engine_version}),
            ),
            None,
        )
    }
    /// A file request exactly as a v1.0 client sends it.
    pub fn file_request(request_id: &str, trace_id: &str, path: String) -> Self {
        Self::file_request_with(request_id, trace_id, path, &FileOptions::default())
    }
    /// A file request; `engine`/`language` are included only when set, so a default
    /// request is byte-identical to the v1.0 one.
    pub fn file_request_with(
        request_id: &str,
        trace_id: &str,
        path: String,
        opts: &FileOptions,
    ) -> Self {
        let mut payload = json!({"kind":"file_transcription_request","path":path});
        if let Some(e) = &opts.engine {
            payload["engine"] = json!(e);
        }
        if let Some(l) = &opts.language {
            payload["language"] = json!(l);
        }
        if opts.verbatim {
            payload["verbatim"] = json!(true);
        }
        Self::base(
            "file_transcription_request",
            request_id,
            trace_id,
            Some(payload),
            None,
        )
    }
    pub fn file_result(request_id: &str, trace_id: &str, transcript: FileTranscript) -> Self {
        Self::file_result_with(request_id, trace_id, transcript, None, None)
    }
    /// Minor-1 result echoing the engine and language actually used.
    pub fn file_result_with(
        request_id: &str,
        trace_id: &str,
        transcript: FileTranscript,
        engine: Option<&str>,
        language: Option<&str>,
    ) -> Self {
        let mut payload = json!({"kind":"file_transcription_result","text":transcript.text,"srt":transcript.srt,"vtt":transcript.vtt,"words":transcript.words});
        if let Some(e) = engine {
            payload["engine"] = json!(e);
        }
        if let Some(l) = language {
            payload["language"] = json!(l);
        }
        Self::base(
            "file_transcription_result",
            request_id,
            trace_id,
            Some(payload),
            None,
        )
    }
    /// Minor-1 progress frame for `request_id`.
    /// Minor-3 job-state frame (host side). `request_id` is the job id.
    /// `position`/`reason` belong to `queued`; `fraction` to `running`.
    pub fn job_progress(
        job_id: &str,
        trace_id: &str,
        state: &str,
        position: Option<u32>,
        reason: Option<&QueueReason>,
        fraction: Option<f32>,
    ) -> Self {
        Self::base(
            SCHEMA_PROGRESS,
            job_id,
            trace_id,
            Some(json!({
                "kind": SCHEMA_PROGRESS, "job_id": job_id, "state": state,
                "position": position, "reason": reason.map(QueueReason::as_str),
                "fraction": fraction, "message": null,
            })),
            None,
        )
    }
    /// Minor-3 one-shot job query (client side).
    pub fn status_request(request_id: &str, trace_id: &str, job_id: &str) -> Self {
        Self::base(
            SCHEMA_STATUS,
            request_id,
            trace_id,
            Some(json!({"kind": SCHEMA_STATUS, "job_id": job_id})),
            None,
        )
    }
    /// Minor-4 cancel frame (client): stop `job_id`. Send only to a host that lists
    /// [`CAPABILITY_CANCEL`]; do not wait for a reply.
    pub fn cancel_job(request_id: &str, trace_id: &str, job_id: &str) -> Self {
        Self::base(
            SCHEMA_CANCEL,
            request_id,
            trace_id,
            Some(json!({"kind": SCHEMA_CANCEL, "job_id": job_id})),
            None,
        )
    }
    /// Minor-4 capture command (client). Send only to a host that lists [`CAPABILITY_CAPTURE`].
    pub fn capture_request(request_id: &str, trace_id: &str, command: &CaptureCommand) -> Self {
        Self::base(
            SCHEMA_CAPTURE,
            request_id,
            trace_id,
            Some(command.to_payload()),
            None,
        )
    }
    /// Minor-4 `capture_state` reply (host).
    pub fn capture_state_frame(request_id: &str, trace_id: &str, reply: &CaptureReply) -> Self {
        Self::base(
            SCHEMA_CAPTURE,
            request_id,
            trace_id,
            Some(reply.to_payload()),
            None,
        )
    }
    /// Reads a `capture_state` reply (client).
    pub fn capture_reply(&self) -> Option<CaptureReply> {
        (self.schema_name == SCHEMA_CAPTURE).then_some(())?;
        CaptureReply::from_payload(self.payload.as_ref()?)
    }
    /// Minor-5 subscribe frame (client). Send only to a host that lists
    /// [`CAPABILITY_SESSION_EVENTS`].
    pub fn session_subscribe(
        request_id: &str,
        trace_id: &str,
        subscription: &SessionSubscription,
    ) -> Self {
        Self::base(
            SCHEMA_SESSION_CONTROL,
            request_id,
            trace_id,
            Some(json!({
                "kind": KIND_SESSION_SUBSCRIBE,
                "subscriber": subscription.subscriber,
                "renders": subscription.renders,
            })),
            None,
        )
    }
    /// Minor-5 unsubscribe frame (client). Fire and forget.
    pub fn session_unsubscribe(request_id: &str, trace_id: &str, subscriber: &str) -> Self {
        Self::base(
            SCHEMA_SESSION_CONTROL,
            request_id,
            trace_id,
            Some(json!({"kind": KIND_SESSION_UNSUBSCRIBE, "subscriber": subscriber})),
            None,
        )
    }
    /// Minor-5 session event frame (host) for `session_id`.
    pub fn session_event_frame(
        request_id: &str,
        trace_id: &str,
        session_id: &str,
        frame: &SessionEventFrame,
    ) -> Self {
        let mut envelope = Self::base(
            SCHEMA_SESSION_EVENT,
            request_id,
            trace_id,
            Some(frame.to_payload()),
            None,
        );
        envelope.session_id = Some(session_id.into());
        envelope
    }
    /// Reads a session event frame (client). `None` for any other frame and for an event name
    /// this version does not know.
    pub fn session_event(&self) -> Option<SessionEventFrame> {
        (self.schema_name == SCHEMA_SESSION_EVENT).then_some(())?;
        SessionEventFrame::from_payload(self.payload.as_ref()?)
    }
    /// Minor-5 capabilities response: [`ServiceEnvelope::capabilities_with`] plus
    /// [`CAPABILITY_CONVERSATION_ENGINE`] and the `conversation_engines` list when
    /// `conversation` is not empty. With an empty list the frame equals `capabilities_with`.
    pub fn capabilities_with_conversation(
        request_id: &str,
        trace_id: &str,
        engines: &[EngineInfo],
        extra: &[&str],
        conversation: &[ConversationEngineInfo],
    ) -> Self {
        if conversation.is_empty() {
            return Self::capabilities_with(request_id, trace_id, engines, extra);
        }
        let mut listed: Vec<&str> = extra.to_vec();
        if !listed.contains(&CAPABILITY_CONVERSATION_ENGINE) {
            listed.push(CAPABILITY_CONVERSATION_ENGINE);
        }
        let mut envelope = Self::capabilities_with(request_id, trace_id, engines, &listed);
        if let Some(payload) = envelope.payload.as_mut() {
            payload["conversation_engines"] = json!(conversation);
        }
        envelope
    }
    /// The `conversation_engines` of a capabilities frame (empty from a host below minor 5).
    pub fn conversation_engines(&self) -> Vec<ConversationEngineInfo> {
        if self.schema_name != "engine_capabilities" {
            return Vec::new();
        }
        self.payload
            .as_ref()
            .and_then(|p| p.get("conversation_engines"))
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default()
    }
    pub fn progress(
        request_id: &str,
        trace_id: &str,
        fraction: Option<f32>,
        state: &str,
        message: Option<&str>,
    ) -> Self {
        Self::base(
            SCHEMA_PROGRESS,
            request_id,
            trace_id,
            Some(
                json!({"kind":SCHEMA_PROGRESS,"fraction":fraction,"state":state,"message":message}),
            ),
            None,
        )
    }
    pub fn error(
        request_id: &str,
        trace_id: &str,
        code: &str,
        message: &str,
        retryable: bool,
    ) -> Self {
        Self::base(
            "engine_error",
            request_id,
            trace_id,
            None,
            Some(ServiceErrorPayload {
                code: code.into(),
                message: message.into(),
                retryable,
                diagnostics: None,
            }),
        )
    }
    pub fn validate_envelope(&self) -> Result<(), &'static str> {
        if self.protocol_major != ENGINE_PROTOCOL_MAJOR {
            return Err("protocol major mismatch");
        }
        if self.schema_version != ENGINE_SCHEMA_VERSION {
            return Err("unsupported schema version");
        }
        Ok(())
    }
    pub fn request(&self) -> Result<ServiceRequest, &'static str> {
        if self.error.is_some() {
            return Err("normal frame carried error payload");
        }
        let kind = self
            .payload
            .as_ref()
            .and_then(|value| value.get("kind"))
            .and_then(Value::as_str);
        match (self.schema_name.as_str(), kind) {
            ("engine_health", Some("health"))
                if self.payload.as_ref().is_some_and(valid_health) =>
            {
                Ok(ServiceRequest::Health)
            }
            ("engine_capabilities", Some("capabilities"))
                if self.payload.as_ref().is_some_and(valid_capabilities) =>
            {
                Ok(ServiceRequest::Capabilities)
            }
            ("engine_info", Some("engine_info"))
                if self.payload.as_ref().is_some_and(valid_info) =>
            {
                Ok(ServiceRequest::Info)
            }
            ("file_transcription_request", Some("file_transcription_request")) => self
                .payload
                .as_ref()
                .and_then(|v| v.get("path"))
                .and_then(Value::as_str)
                .map(|path| ServiceRequest::FileTranscription { path: path.into() })
                .ok_or("missing file path"),
            (SCHEMA_STATUS, Some(SCHEMA_STATUS)) => self
                .payload
                .as_ref()
                .and_then(|v| v.get("job_id"))
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(|id| ServiceRequest::Status { job_id: id.into() })
                .ok_or("missing job id"),
            _ if is_allowed_schema(&self.schema_name) => Err("payload schema mismatch"),
            _ => Err("request not allowed"),
        }
    }
    /// Classify a request frame for a minor-4 host: the cancel frame and capture commands, else
    /// whatever [`request`](Self::request) says. A host checks [`is_allowed_schema_for_minor`] first.
    pub fn request_extended(&self) -> Result<ExtendedRequest, &'static str> {
        if self.error.is_some() {
            return Err("normal frame carried error payload");
        }
        let kind = self
            .payload
            .as_ref()
            .and_then(|value| value.get("kind"))
            .and_then(Value::as_str);
        match (self.schema_name.as_str(), kind) {
            (SCHEMA_CANCEL, Some(SCHEMA_CANCEL)) => self
                .payload
                .as_ref()
                .and_then(|v| v.get("job_id"))
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .map(|id| ExtendedRequest::Cancel { job_id: id.into() })
                .ok_or("missing job id"),
            (SCHEMA_CAPTURE, Some(kind)) => self
                .payload
                .as_ref()
                .and_then(|v| CaptureCommand::from_payload(kind, v))
                .map(ExtendedRequest::Capture)
                .ok_or("invalid capture command"),
            (SCHEMA_SESSION_CONTROL, Some(KIND_SESSION_SUBSCRIBE)) => {
                let payload = self.payload.as_ref();
                let subscriber = payload
                    .and_then(|v| v.get("subscriber"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .ok_or("missing subscriber")?;
                Ok(ExtendedRequest::SessionSubscribe(SessionSubscription {
                    subscriber: subscriber.into(),
                    renders: payload
                        .and_then(|v| v.get("renders"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                }))
            }
            (SCHEMA_SESSION_CONTROL, Some(KIND_SESSION_UNSUBSCRIBE)) => self
                .payload
                .as_ref()
                .and_then(|v| v.get("subscriber"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(|s| ExtendedRequest::SessionUnsubscribe {
                    subscriber: s.into(),
                })
                .ok_or("missing subscriber"),
            (SCHEMA_SESSION_CONTROL, _) => Err("invalid session command"),
            _ => self.request().map(ExtendedRequest::Base),
        }
    }
    /// The minor-1 `engine`/`language` of a file request (both `None` from a v1.0 client).
    pub fn file_options(&self) -> FileOptions {
        let p = self.payload.as_ref();
        FileOptions {
            engine: p
                .and_then(|v| v.get("engine"))
                .and_then(Value::as_str)
                .map(EngineSelector::parse),
            language: p
                .and_then(|v| v.get("language"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|s| !s.is_empty()),
            verbatim: p
                .and_then(|v| v.get("verbatim"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }
    pub fn health_status(&self) -> Option<&str> {
        let status = self.payload.as_ref()?.get("status")?.as_str()?;
        matches!(status, "ok" | "degraded" | "unavailable").then_some(status)
    }
    pub fn health_unavailable(&self) -> bool {
        self.schema_name == "engine_health" && self.health_status() == Some("unavailable")
    }
    pub fn transcript(&self) -> Option<FileTranscript> {
        (self.schema_name == "file_transcription_result").then_some(())?;
        let value = self.payload.as_ref()?;
        (value.get("kind").and_then(Value::as_str) == Some("file_transcription_result"))
            .then_some(())?;
        serde_json::from_value(value.clone()).ok()
    }
    /// Transcript with the minor-1 `engine`/`language` echo.
    pub fn transcript_result(&self) -> Option<FileTranscriptResult> {
        let transcript = self.transcript()?;
        let p = self.payload.as_ref()?;
        Some(FileTranscriptResult {
            transcript,
            engine: p.get("engine").and_then(Value::as_str).map(str::to_string),
            language: p
                .get("language")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }
    pub fn capabilities_info(&self) -> Option<Capabilities> {
        (self.schema_name == "engine_capabilities").then_some(())?;
        let p = self.payload.as_ref()?;
        let capabilities = p
            .get("capabilities")?
            .as_array()?
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        let engines = p
            .get("engines")
            .and_then(|e| serde_json::from_value(e.clone()).ok())
            .unwrap_or_default();
        Some(Capabilities {
            capabilities,
            engines,
        })
    }
    pub fn host_progress(&self) -> Option<HostProgress> {
        (self.schema_name == SCHEMA_PROGRESS).then_some(())?;
        let p = self.payload.as_ref()?;
        Some(HostProgress {
            fraction: p.get("fraction").and_then(Value::as_f64).map(|f| f as f32),
            state: ProgressState::from_wire(
                p.get("state").and_then(Value::as_str).unwrap_or("running"),
            ),
            message: p.get("message").and_then(Value::as_str).map(str::to_string),
            job_id: p.get("job_id").and_then(Value::as_str).map(str::to_string),
            position: p
                .get("position")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok()),
            reason: p
                .get("reason")
                .and_then(Value::as_str)
                .map(QueueReason::from_wire),
        })
    }
}

/// Whether a v1.0 to v1.3 host accepts `schema`. The minor-4 and minor-5 schemas are not in this list:
/// see [`is_allowed_schema_for_minor`].
pub fn is_allowed_schema(schema: &str) -> bool {
    SERVICE_ALLOWED_SCHEMAS.contains(&schema)
}

/// Whether a host speaking protocol minor `minor` accepts `schema`.
pub fn is_allowed_schema_for_minor(schema: &str, minor: u32) -> bool {
    is_allowed_schema(schema)
        || (minor >= SERVICE_PROTOCOL_MINOR_CAPTURE
            && SERVICE_ALLOWED_SCHEMAS_CAPTURE.contains(&schema))
        || (minor >= SERVICE_PROTOCOL_MINOR_SESSION
            && SERVICE_ALLOWED_SCHEMAS_SESSION.contains(&schema))
}

fn valid_health(value: &Value) -> bool {
    matches!(
        value.get("status").and_then(Value::as_str),
        Some("ok" | "degraded" | "unavailable")
    )
}

fn valid_capabilities(value: &Value) -> bool {
    value
        .get("capabilities")
        .and_then(Value::as_array)
        .is_some_and(|items| items.iter().all(Value::is_string))
}

fn valid_info(value: &Value) -> bool {
    value.get("mode").is_some_and(Value::is_string)
        && value
            .get("cold_load_s")
            .is_none_or(|field| field.is_null() || field.is_number())
        && value
            .get("engine_version")
            .is_none_or(|field| field.is_null() || field.is_string())
}

// Hosts already send these bytes: the named reason must read and write the same ones.
#[test]
fn a_model_lease_wait_keeps_its_wire_name() {
    let reason = QueueReason::from_wire("waiting_for_model_lease");
    assert!(reason.is_waiting_for_model_lease());
    assert_eq!(reason.as_str(), "waiting_for_model_lease");
    assert!(!QueueReason::LoadingModel.is_waiting_for_model_lease());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_wire_names_round_trip_and_rank_orders_takeover() {
        for role in [
            HostRole::HeardRightShell,
            HostRole::HeardRightHeadless,
            HostRole::ScrapeRight,
            HostRole::CutRight,
        ] {
            assert_eq!(HostRole::from_wire(role.as_str()), Some(role));
            assert_eq!(serde_json::to_value(role).unwrap(), json!(role.as_str()));
            assert_eq!(HostRole::rank_table()[role.as_str()], role.rank());
        }
        assert!(HostRole::HeardRightShell.outranks(HostRole::CutRight));
        assert!(!HostRole::CutRight.outranks(HostRole::CutRight));
        assert_eq!(HostRole::parse_env(" CutRight "), Some(HostRole::CutRight));
        assert_eq!(HostRole::parse_env("bogus"), None);
    }

    #[test]
    fn engine_selector_serializes_as_wire_string_and_normalizes_input() {
        assert_eq!(
            serde_json::to_value(EngineSelector::whisper()).unwrap(),
            json!("whisper")
        );
        assert_eq!(
            serde_json::to_value(EngineSelector::Auto).unwrap(),
            json!("auto")
        );
        let parsed: EngineSelector = serde_json::from_value(json!("  Parakeet ")).unwrap();
        assert_eq!(parsed, EngineSelector::parakeet());
        let auto: EngineSelector = serde_json::from_value(json!("")).unwrap();
        assert_eq!(auto, EngineSelector::Auto);
    }

    #[test]
    fn service_record_and_takeover_request_round_trip_through_json() {
        let record = ServiceRecord {
            protocol_major: SERVICE_PROTOCOL_MAJOR,
            protocol_minor: SERVICE_PROTOCOL_MINOR_ENGINES,
            role: HostRole::ScrapeRight,
            pid: 4242,
            endpoint: "pipe-or-socket".into(),
            engine_version: "1.2.3".into(),
        };
        let back: ServiceRecord =
            serde_json::from_str(&serde_json::to_string(&record).unwrap()).unwrap();
        assert_eq!(back, record);
        assert_eq!(
            serde_json::to_value(&record).unwrap()["role"],
            "scrape_right"
        );

        let ask = TakeoverRequest {
            role: HostRole::HeardRightShell,
            pid: 7,
            requested_at_ms: 99,
        };
        let back: TakeoverRequest =
            serde_json::from_value(serde_json::to_value(&ask).unwrap()).unwrap();
        assert_eq!(back, ask);
    }

    #[test]
    fn verbatim_round_trips_through_the_request_and_capabilities() {
        let opts = FileOptions {
            verbatim: true,
            ..Default::default()
        };
        let req = ServiceEnvelope::file_request_with("r", "t", "/a.wav".into(), &opts);
        assert!(req.file_options().verbatim, "a host reads the flag back");
        let plain =
            ServiceEnvelope::file_request_with("r", "t", "/a.wav".into(), &FileOptions::default());
        assert!(!plain.file_options().verbatim);
        assert!(plain.payload.as_ref().unwrap().get("verbatim").is_none());
        let caps = ServiceEnvelope::capabilities_full("r", "t", &[], true)
            .capabilities_info()
            .unwrap();
        assert!(caps.supports_verbatim() && caps.supports_file_transcription());
        assert!(caps.capabilities.iter().any(|c| c == CAPABILITY_VERBATIM));
        let caps = ServiceEnvelope::capabilities_with_engines("r", "t", &[])
            .capabilities_info()
            .unwrap();
        assert!(!caps.supports_verbatim());
    }

    #[test]
    fn timed_word_source_ms_is_optional_on_the_wire() {
        // A 0.3 payload (no `source_ms`) still parses, and `source_ms` defaults to None.
        let legacy: FileTranscript = serde_json::from_value(json!({
            "text": "hi",
            "srt": "",
            "vtt": "",
            "words": [{"text": "hi", "start_ms": 0, "end_ms": 400}]
        }))
        .unwrap();
        assert_eq!(legacy.words, vec![TimedWord::new("hi", 0, 400)]);
        assert_eq!(legacy.words[0].source_ms, None);

        // A word without a source span serialises exactly as the 0.3 wire did.
        let wire = serde_json::to_value(&legacy).unwrap();
        assert_eq!(
            wire["words"][0],
            json!({"text": "hi", "start_ms": 0, "end_ms": 400})
        );

        // A word with a source span round-trips it.
        let mut mapped = TimedWord::new("hi", 100, 300);
        mapped.source_ms = Some((1000, 1200));
        let transcript = FileTranscript {
            text: "hi".into(),
            srt: String::new(),
            vtt: String::new(),
            words: vec![mapped.clone()],
        };
        let value = serde_json::to_value(&transcript).unwrap();
        assert_eq!(value["words"][0]["source_ms"], json!([1000, 1200]));
        let back: FileTranscript = serde_json::from_value(value).unwrap();
        assert_eq!(back.words, vec![mapped]);
    }

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("fixtures")
                .join(name),
        )
        .unwrap()
    }

    #[test]
    fn frames_match_heardright_v1_fixtures_exactly() {
        // Requests this client sends: byte-for-byte HeardRight's field set and order,
        // modulo the client's own engine_version label.
        let normalise = |s: &str| -> Value {
            let mut v: Value = serde_json::from_str(s.trim()).unwrap();
            v["engine_version"] = json!("x");
            v
        };
        for (frame, name) in [
            (
                ServiceEnvelope::file_request("r1", "t", "a.wav".into()),
                "v1_file_request.json",
            ),
            (ServiceEnvelope::health("r1", "t"), "v1_health_request.json"),
        ] {
            let ours = serde_json::to_string(&frame).unwrap();
            assert_eq!(normalise(&ours), normalise(&fixture(name)), "{name}");
            // Field order is part of "exact": same keys in the same order.
            let keys = |s: &str| {
                serde_json::from_str::<serde_json::Map<String, Value>>(s)
                    .unwrap()
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
            };
            assert_eq!(keys(&ours), keys(&fixture(name)), "{name} key order");
        }
        // Frames a v1 host sends: this client parses them.
        let result: ServiceEnvelope =
            serde_json::from_str(fixture("v1_file_result.json").trim()).unwrap();
        assert_eq!(result.transcript().unwrap().words[0].end_ms, 100);
        assert_eq!(result.transcript_result().unwrap().engine, None);
        let handoff: ServiceEnvelope =
            serde_json::from_str(fixture("v1_handoff_error.json").trim()).unwrap();
        assert!(handoff
            .error
            .as_ref()
            .is_some_and(|e| e.code == ERROR_HOST_HANDOFF && e.retryable));
        let denied: ServiceEnvelope =
            serde_json::from_str(fixture("v1_not_allowed_error.json").trim()).unwrap();
        assert_eq!(denied.error.unwrap().code, ERROR_NOT_ALLOWED);
        // Discovery files written by a v1 host parse; ours serialise back to the same fields.
        let rec: ServiceRecord = serde_json::from_str(&fixture("v1_service_record.json")).unwrap();
        assert_eq!(
            (rec.role, rec.protocol_minor, rec.engine_version.as_str()),
            (HostRole::HeardRightShell, 0, "0.9.0")
        );
        assert_eq!(
            serde_json::to_value(&rec).unwrap(),
            serde_json::from_str::<Value>(&fixture("v1_service_record.json")).unwrap()
        );
        let tk: TakeoverRequest = serde_json::from_str(&fixture("v1_takeover.json")).unwrap();
        assert_eq!(tk.role, HostRole::ScrapeRight);
        assert_eq!(
            serde_json::to_value(&tk).unwrap(),
            serde_json::from_str::<Value>(&fixture("v1_takeover.json")).unwrap()
        );
        let inst: InstalledEngine = serde_json::from_str(&fixture("v1_installed.json")).unwrap();
        assert!(inst
            .engine_path
            .to_string_lossy()
            .ends_with("heardright-engine.exe"));
        // Endpoint naming.
        let root = Path::new("/Users/me/Library/Application Support/Orthic Labs/shared");
        assert_eq!(
            service_dir(root),
            root.join("runtime").join("speech-service")
        );
        #[cfg(windows)]
        assert_eq!(
            endpoint_for(root, "x"),
            r"\\.\pipe\orthic-labs-speech-x-3d6dad29"
        );
        #[cfg(not(windows))]
        assert_eq!(
            endpoint_for(root, "x"),
            root.join("runtime/speech-service/speech.sock")
                .to_string_lossy()
        );
        assert_eq!(
            SERVICE_ALLOWED_SCHEMAS,
            [
                "engine_health",
                "engine_capabilities",
                "engine_info",
                "file_transcription_request",
                // minor 3 (queue contract); HeardRight adds it with the queue
                "file_transcription_status"
            ]
        );
    }
}
