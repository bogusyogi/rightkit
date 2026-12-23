use crate::{
    AuthStateSnapshot, EnginePaths, EntitlementsSnapshot, JobEvent, JobInfo, Kind, MediaSpec,
    ModelProgressEvent, Settings,
};
use serde::{Deserialize, Serialize};

// Engine wire: one JSON line = one `rightkit_sidecar::wire::Frame`. stdout =
// protocol only; stderr = logs. Both sides speak the shared envelope:
//   engine -> shell  hello{engine,version,contract_version}, event{id?,event}, response
//   shell -> engine  request{id,method,params}
// The four snapshots the shell used to push as one-way frames (Init,
// ReplaceEntitlements, ReplaceAuthState, SetSettings) are ordinary requests, so
// the shell supervisor replays them into every replacement engine as its
// handshake and every one is answered.
// ---------------------------------------------------------------------------

pub use rightkit_media_fetch::protocol::{
    EngineError, PlaylistResponse, ProfileImagesResponse, PLAYLIST_DEFAULT_LIMIT,
    PLAYLIST_MAX_LIMIT, PROFILE_DEFAULT_LIMIT, PROFILE_MAX_LIMIT,
};
pub use rightkit_sidecar::wire::{Frame, WireError};

/// The wire form of an [`EngineError`]. `WireError` has no `details`, so the one code that uses
/// them, `needs_auth`, carries its platform (`details.platform`) as the message;
/// [`engine_error_from_wire`] restores it.
pub fn engine_error_into_wire(error: EngineError) -> WireError {
    let message = match (error.code.as_str(), &error.details) {
        ("needs_auth", Some(details)) => details
            .get("platform")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .unwrap_or(error.message),
        _ => error.message,
    };
    WireError::new(error.code, message)
}

/// Inverse of [`engine_error_into_wire`].
pub fn engine_error_from_wire(error: WireError) -> EngineError {
    let details =
        (error.code == "needs_auth").then(|| serde_json::json!({ "platform": error.message }));
    EngineError {
        code: error.code,
        message: error.message,
        details,
    }
}

/// Contract version the engine advertises in its `hello` frame and the shell
/// requires. Bump it when the request/response shapes change incompatibly.
pub const ENGINE_CONTRACT_VERSION: u32 = 1;

/// Largest single frame line in either direction (16 MiB). A
/// `GetTranscriptFull` reply carries several variants of a long transcript, so
/// several MiB is legitimate. The shell supervisor reads with this limit and the
/// engine refuses to write a reply over it (`reply_too_large`).
pub const ENGINE_FRAME_LIMIT: usize = 16 * 1024 * 1024;

/// Payload of the `Init` request: the four snapshots the shell hands the engine
/// on boot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitPayload {
    pub settings: Settings,
    pub paths: EnginePaths,
    pub entitlements: EntitlementsSnapshot,
    pub auth: AuthStateSnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum EngineRequest {
    /// First request after `hello`: builds the engine. Boxed: the snapshots are large.
    Init(Box<InitPayload>),
    /// Replace the running settings snapshot.
    SetSettings(Settings),
    /// Replace the running entitlements snapshot.
    ReplaceEntitlements(EntitlementsSnapshot),
    /// Replace the running auth snapshot.
    ReplaceAuthState(AuthStateSnapshot),
    Health,
    SubmitJobs {
        jobs: Vec<JobInfo>,
    },
    CancelJob {
        id: String,
    },
    RemoveJob {
        id: String,
    },
    GetSnapshot,
    /// Cursor-paged history. Returns a `HistoryPage`.
    GetHistoryPage {
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        cursor: Option<String>,
        #[serde(default)]
        limit: Option<u32>,
        /// Server-side order; absent means newest first.
        #[serde(default)]
        sort: Option<crate::types::HistorySort>,
    },
    /// Slim detail: metadata + a bounded `text` preview + `variants` sizes.
    /// Full variants are served one at a time by `GetTranscriptVariant`.
    GetTranscript {
        id: String,
    },
    /// One transcript variant as a `TranscriptVariant` (bounded by the frame cap).
    GetTranscriptVariant {
        id: String,
        kind: crate::types::TranscriptVariantKind,
    },
    /// All-variants reply (may exceed the frame cap on large rows).
    /// For shell consumers that need every variant at once (export, sync).
    GetTranscriptFull {
        id: String,
    },
    /// Internal shell ↔ engine lookup used by local OS actions such as
    /// `open_file`, `reveal_in_folder`, and `open_source_url`. React never
    /// invokes this directly; it keeps transcript paths/source URLs engine-
    /// authoritative without changing the React command surface.
    GetTranscriptRow {
        id: String,
    },
    DeleteTranscript {
        id: String,
    },
    /// WS-12: merge a transcript that arrived over iCloud sync (from the
    /// phone) into desktop history. The `item_id` is the canonical identity
    /// — re-imports upsert, they never duplicate.
    ImportTranscript {
        item: crate::types::TranscriptImport,
    },
    Doctor,
    /// Speech status. The name is historical: speech runs only in the speech service, so this reports
    /// whether one is running (`tdt_model_ok`) and nothing else.
    WhisperRuntimeStatus,
    /// Status of every catalog model in the shared store (`deep` = full
    /// SHA-256 verify). Returns a `ModelStoreStatusDto`.
    ModelStoreStatus {
        #[serde(default)]
        deep: bool,
    },
    /// Download/repair one model (every catalog model when `model_id` is
    /// absent). Runs off the request loop and answers when finished with a
    /// `ModelStoreStatusDto`; progress flows as `ModelStoreProgress` events.
    ModelStoreEnsure {
        #[serde(default)]
        model_id: Option<String>,
    },
    /// Drop this app's registry ref and prune unreferenced models. Returns the
    /// removed model ids.
    ModelStoreUnregister,
    Shutdown,
    /// Clear the engine's own daily log family through its `TracingGuard`: the active file is
    /// truncated and the inactive daily files of its family are removed. Answered inline with `{}`.
    ClearLogs,
    /// #248: save the images of a signed-in profile's newest posts. The engine
    /// lists the profile in the signed-in browser, then queues one
    /// `MediaAction::Images` job per post. Pro (needs sign-in). Answers a
    /// `ProfileImagesResponse`; see the profile-batch section below.
    SubmitProfileImages {
        url: String,
        #[serde(default)]
        limit: Option<u32>,
    },
    /// #251: queue one job per entry of a playlist or channel URL. The engine
    /// enumerates it with `yt-dlp --flat-playlist` (bounded by `limit`) and
    /// submits each entry with the parent's `media` spec. Answers a
    /// `PlaylistResponse`; see the playlist section below.
    SubmitPlaylist {
        url: String,
        #[serde(default)]
        limit: Option<u32>,
        #[serde(default)]
        media: Option<MediaSpec>,
    },
    /// #27: map an iCloud queue request mode (+ optional quality tag) to the
    /// engine's `MediaSpec`. Answered inline with a `CloudMediaPlan`; a bad
    /// quality tag is a `cloud_sync_quality` error.
    CloudSyncPlanMedia {
        mode: CloudQueueMode,
        #[serde(default)]
        quality: Option<String>,
    },
    /// #27: drive the engine-hosted iCloud sync service (settings, worker,
    /// state). `dir` is the shell's sync folder. Answered inline with a
    /// `CloudSyncServiceStatus`; failures are `cloud_sync` errors.
    CloudSyncControl {
        dir: String,
        op: CloudSyncControlOp,
    },
    /// #27: the shell's transport pump asks for the next CloudKit call the
    /// engine's sync worker is waiting on. Runs off the request loop and holds
    /// for up to `wait_ms` (clamped by the engine); answers a `CloudTransportPoll`.
    CloudSyncTransportPoll {
        #[serde(default)]
        wait_ms: u32,
    },
    /// #27: the shell's answer to one polled transport call. Answered inline
    /// with `{}`; an unknown `call_id` (already timed out) is a `cloud_sync` error.
    CloudSyncTransportReply {
        call_id: u64,
        reply: CloudTransportReply,
    },
    /// #26: build (or reuse) the compatibility playback copy of a saved
    /// transcript's media. Runs off the request loop and answers when the copy
    /// is ready with a `PreparePlaybackResponse`; see the playback section
    /// below. Errors use code `playback` with a `PLAYBACK_*:` message prefix.
    PreparePlayback {
        id: String,
        request_id: String,
        cache_root: String,
    },
    /// #26: cancel the in-flight `PreparePlayback` with this `request_id`.
    /// Answered inline with `{}`, whether or not such a request exists.
    CancelPlayback {
        request_id: String,
    },
}

impl EngineRequest {
    /// Split into the wire `method` and its `params` object.
    pub fn to_call(&self) -> Result<(String, serde_json::Value), serde_json::Error> {
        let mut value = serde_json::to_value(self)?;
        let method = value
            .as_object_mut()
            .and_then(|map| map.remove("method"))
            .and_then(|m| m.as_str().map(str::to_string))
            .unwrap_or_default();
        Ok((method, value))
    }

    /// Rebuild a request from a wire `method` and `params`.
    pub fn from_call(method: &str, params: serde_json::Value) -> Result<Self, serde_json::Error> {
        let mut map = match params {
            serde_json::Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        map.insert(
            "method".into(),
            serde_json::Value::String(method.to_string()),
        );
        serde_json::from_value(serde_json::Value::Object(map))
    }

    /// Method name for log and error text. Never carries a payload.
    pub fn name(&self) -> &'static str {
        match self {
            EngineRequest::Init(_) => "Init",
            EngineRequest::SetSettings(_) => "SetSettings",
            EngineRequest::ReplaceEntitlements(_) => "ReplaceEntitlements",
            EngineRequest::ReplaceAuthState(_) => "ReplaceAuthState",
            EngineRequest::Health => "Health",
            EngineRequest::SubmitJobs { .. } => "SubmitJobs",
            EngineRequest::CancelJob { .. } => "CancelJob",
            EngineRequest::RemoveJob { .. } => "RemoveJob",
            EngineRequest::GetSnapshot => "GetSnapshot",
            EngineRequest::GetHistoryPage { .. } => "GetHistoryPage",
            EngineRequest::GetTranscript { .. } => "GetTranscript",
            EngineRequest::GetTranscriptRow { .. } => "GetTranscriptRow",
            EngineRequest::GetTranscriptFull { .. } => "GetTranscriptFull",
            EngineRequest::GetTranscriptVariant { .. } => "GetTranscriptVariant",
            EngineRequest::DeleteTranscript { .. } => "DeleteTranscript",
            EngineRequest::ImportTranscript { .. } => "ImportTranscript",
            EngineRequest::Doctor => "Doctor",
            EngineRequest::WhisperRuntimeStatus => "WhisperRuntimeStatus",
            EngineRequest::ModelStoreStatus { .. } => "ModelStoreStatus",
            EngineRequest::ModelStoreEnsure { .. } => "ModelStoreEnsure",
            EngineRequest::ModelStoreUnregister => "ModelStoreUnregister",
            EngineRequest::Shutdown => "Shutdown",
            EngineRequest::ClearLogs => "ClearLogs",
            EngineRequest::SubmitProfileImages { .. } => "SubmitProfileImages",
            EngineRequest::SubmitPlaylist { .. } => "SubmitPlaylist",
            EngineRequest::PreparePlayback { .. } => "PreparePlayback",
            EngineRequest::CloudSyncPlanMedia { .. } => "CloudSyncPlanMedia",
            EngineRequest::CloudSyncControl { .. } => "CloudSyncControl",
            EngineRequest::CloudSyncTransportPoll { .. } => "CloudSyncTransportPoll",
            EngineRequest::CloudSyncTransportReply { .. } => "CloudSyncTransportReply",
            EngineRequest::CancelPlayback { .. } => "CancelPlayback",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum EngineEvent {
    JobUpdate(JobEvent),
    JobKind {
        id: String,
        job_kind: Kind,
    },
    /// Model-store download progress; the shell re-emits it unchanged as
    /// `model-store://progress`.
    ModelStoreProgress(ModelProgressEvent),
    /// A model download failed; the shell emits `ModelProgressEvent::error`.
    ModelStoreError {
        model_id: String,
    },
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// A successful `response` frame.
pub fn ok_response(id: u64, result: serde_json::Value) -> Frame {
    Frame::ok(id, result)
}

/// A failed `response` frame.
pub fn err_response(id: u64, error: EngineError) -> Frame {
    Frame::err(id, engine_error_into_wire(error))
}

/// An `event` frame: progress of request `id`, or unsolicited when `None`.
pub fn event_frame(id: Option<u64>, event: &EngineEvent) -> Frame {
    Frame::event(
        id,
        serde_json::to_value(event).unwrap_or(serde_json::Value::Null),
    )
}

/// Decode the `event` payload of an event frame.
pub fn parse_event(event: &serde_json::Value) -> Option<EngineEvent> {
    serde_json::from_value(event.clone()).ok()
}

// ---------------------------------------------------------------------------
// Profile batch (#248)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Playback (#26)
// ---------------------------------------------------------------------------

/// Result of `PreparePlayback`: the verified derivative the webview may play.
/// `cache_root` in the request is shell policy (the app cache scope); the engine
/// writes derivatives under it and the shell allowlists only the returned file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PreparePlaybackResponse {
    pub path: String,
}

// ---------------------------------------------------------------------------
// Playlist and channel batch (#251)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Cloud sync (#27)
// ---------------------------------------------------------------------------

/// Phone-requested job mode (the iCloud `QueueRequest.mode` tag).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CloudQueueMode {
    Transcribe,
    DownloadAudio,
    DownloadVideo,
    /// Wire tag `both`.
    #[serde(rename = "both")]
    TranscribeAndDownload,
    /// #264: standalone image download.
    Images,
}

/// Result of `CloudSyncPlanMedia`: `None` means a plain transcribe job.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CloudMediaPlan {
    pub media: Option<MediaSpec>,
}

/// The user's answer when the signed-in iCloud account changes (mirrors
/// `rightkit_sync::ConsentChoice`). `Merge` publishes this Mac's transcripts
/// into the new account; `StartFresh` keeps every transcript that exists now on
/// this Mac only. Nothing local is deleted either way.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CloudConsentChoice {
    Merge,
    StartFresh,
}

/// One operation on the engine-hosted sync service; every one answers a
/// `CloudSyncServiceStatus`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum CloudSyncControlOp {
    /// Load the settings and start the worker when sync is enabled. Idempotent;
    /// the shell sends it on boot and again after an engine restart.
    Start,
    /// Persist the toggle, then start or stop the worker. Off is a hard fence.
    SetEnabled {
        enabled: bool,
    },
    /// Nudge the worker out of its idle sleep.
    SyncNow,
    /// Answer the pending account-change consent request (state
    /// `consent_needed`). Ignored when nothing is pending.
    GrantConsent {
        choice: CloudConsentChoice,
    },
    Status,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CloudSyncServiceState {
    Off,
    Syncing,
    Ready,
    Unavailable,
    /// The signed-in iCloud account changed; nothing syncs until the user
    /// answers with `CloudSyncControlOp::GrantConsent`.
    ConsentNeeded,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CloudSyncServiceStatus {
    pub enabled: bool,
    pub state: CloudSyncServiceState,
    /// The user-facing reason when `state` is `unavailable`.
    #[serde(default)]
    pub detail: Option<String>,
}

/// One call the engine's sync worker needs the app process to make against
/// CloudKit. Records are `rightkit-sync` `RawRecord`s as JSON values.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum CloudTransportCall {
    /// Account availability. The reply carries the account scope.
    Availability,
    Prepare,
    FetchChanges {
        #[serde(default)]
        since: Option<Vec<u8>>,
    },
    /// The next part of a change page the last `FetchChanges` answered with
    /// `partial: true`.
    FetchPageMore,
    FetchRecord {
        record_name: String,
    },
    SaveRecords {
        records: Vec<serde_json::Value>,
        /// `true` = full overwrite, `false` = conditional on the change tag.
        overwrite: bool,
    },
    /// Release the transport (stop the CloudKit helper process).
    Stop,
}

/// A polled call and the id its reply must carry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CloudTransportEnvelope {
    pub call_id: u64,
    pub call: CloudTransportCall,
}

/// Result of `CloudSyncTransportPoll`: `None` when nothing was waiting.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CloudTransportPoll {
    #[serde(default)]
    pub call: Option<CloudTransportEnvelope>,
}

/// One change page of the zone. A page whose records would not fit one IPC frame
/// is relayed in parts: every part but the last has `partial: true` and only
/// records; the engine asks for the next with `FetchPageMore`, and the last part
/// carries the deletions, the token and `more_coming`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CloudChangePage {
    #[serde(default)]
    pub partial: bool,
    #[serde(default)]
    pub records: Vec<serde_json::Value>,
    #[serde(default)]
    pub deleted_record_names: Vec<String>,
    #[serde(default)]
    pub new_token: Option<Vec<u8>>,
    #[serde(default)]
    pub more_coming: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudRecordOutcome {
    pub record_name: String,
    #[serde(default)]
    pub error: Option<rightkit_sync::wire::WireError>,
    /// The server's record when `error` is `conflict`.
    #[serde(default)]
    pub server_record: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum CloudTransportOk {
    Done,
    Available {
        #[serde(default)]
        account_scope: Option<String>,
    },
    Page {
        page: CloudChangePage,
    },
    Record {
        #[serde(default)]
        record: Option<serde_json::Value>,
    },
    Saved {
        outcomes: Vec<CloudRecordOutcome>,
    },
}

/// The shell's answer to one transport call. `generation` is the auth
/// generation after the call, so the engine can cancel a pass that straddles
/// an account switch without a round trip per check.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudTransportReply {
    #[serde(default)]
    pub generation: u64,
    pub result: Result<CloudTransportOk, rightkit_sync::wire::WireError>,
}
