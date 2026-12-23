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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        entitlements_snapshot_for_tier, AuthStateSnapshot, EnginePaths, HistorySort, JobEvent,
        Kind, LicenseTier, MediaAction, MediaSpec, ModelProgressEvent, Settings, Stage,
        TranscriptImport, TranscriptVariantKind, VideoQuality,
    };
    use serde_json::{json, Value};

    /// One request per variant: (request, wire method, log name).
    fn sample_requests() -> Vec<(EngineRequest, &'static str, &'static str)> {
        let paths = EnginePaths {
            resource_dir: "/r".into(),
            app_data_dir: "/a".into(),
            model_path: "/m".into(),
            tdt_model_dir: None,
            ort_dylib_path: None,
            pdfium_path: None,
            tls_client_path: None,
            whisper_runtime_root: "/w".into(),
            ffmpeg: None,
            ytdlp: None,
        };
        let init = InitPayload {
            settings: Settings::default(),
            paths,
            entitlements: entitlements_snapshot_for_tier(LicenseTier::Free),
            auth: AuthStateSnapshot::default(),
        };
        let item = TranscriptImport {
            item_id: "item-1".into(),
            title: None,
            text: "text".into(),
            markdown: None,
            timed_json: None,
            source: "https://x.test".into(),
            kind: None,
            duration_s: None,
            created_at_ms: 0,
            origin_device_id: None,
            request_id: None,
        };
        let transport_reply = CloudTransportReply {
            generation: 0,
            result: Ok(CloudTransportOk::Done),
        };
        vec![
            (EngineRequest::Init(Box::new(init)), "init", "Init"),
            (
                EngineRequest::SetSettings(Settings::default()),
                "set_settings",
                "SetSettings",
            ),
            (
                EngineRequest::ReplaceEntitlements(entitlements_snapshot_for_tier(
                    LicenseTier::Pro,
                )),
                "replace_entitlements",
                "ReplaceEntitlements",
            ),
            (
                EngineRequest::ReplaceAuthState(AuthStateSnapshot::default()),
                "replace_auth_state",
                "ReplaceAuthState",
            ),
            (EngineRequest::Health, "health", "Health"),
            (
                EngineRequest::SubmitJobs { jobs: vec![] },
                "submit_jobs",
                "SubmitJobs",
            ),
            (
                EngineRequest::CancelJob { id: "j".into() },
                "cancel_job",
                "CancelJob",
            ),
            (
                EngineRequest::RemoveJob { id: "j".into() },
                "remove_job",
                "RemoveJob",
            ),
            (EngineRequest::GetSnapshot, "get_snapshot", "GetSnapshot"),
            (
                EngineRequest::GetHistoryPage {
                    query: None,
                    cursor: None,
                    limit: None,
                    sort: None,
                },
                "get_history_page",
                "GetHistoryPage",
            ),
            (
                EngineRequest::GetTranscript { id: "t".into() },
                "get_transcript",
                "GetTranscript",
            ),
            (
                EngineRequest::GetTranscriptVariant {
                    id: "t".into(),
                    kind: TranscriptVariantKind::Srt,
                },
                "get_transcript_variant",
                "GetTranscriptVariant",
            ),
            (
                EngineRequest::GetTranscriptFull { id: "t".into() },
                "get_transcript_full",
                "GetTranscriptFull",
            ),
            (
                EngineRequest::GetTranscriptRow { id: "t".into() },
                "get_transcript_row",
                "GetTranscriptRow",
            ),
            (
                EngineRequest::DeleteTranscript { id: "t".into() },
                "delete_transcript",
                "DeleteTranscript",
            ),
            (
                EngineRequest::ImportTranscript { item },
                "import_transcript",
                "ImportTranscript",
            ),
            (EngineRequest::Doctor, "doctor", "Doctor"),
            (
                EngineRequest::WhisperRuntimeStatus,
                "whisper_runtime_status",
                "WhisperRuntimeStatus",
            ),
            (
                EngineRequest::ModelStoreStatus { deep: false },
                "model_store_status",
                "ModelStoreStatus",
            ),
            (
                EngineRequest::ModelStoreEnsure { model_id: None },
                "model_store_ensure",
                "ModelStoreEnsure",
            ),
            (
                EngineRequest::ModelStoreUnregister,
                "model_store_unregister",
                "ModelStoreUnregister",
            ),
            (EngineRequest::Shutdown, "shutdown", "Shutdown"),
            (EngineRequest::ClearLogs, "clear_logs", "ClearLogs"),
            (
                EngineRequest::SubmitProfileImages {
                    url: "https://p.test".into(),
                    limit: None,
                },
                "submit_profile_images",
                "SubmitProfileImages",
            ),
            (
                EngineRequest::SubmitPlaylist {
                    url: "https://p.test".into(),
                    limit: None,
                    media: None,
                },
                "submit_playlist",
                "SubmitPlaylist",
            ),
            (
                EngineRequest::CloudSyncPlanMedia {
                    mode: CloudQueueMode::Images,
                    quality: None,
                },
                "cloud_sync_plan_media",
                "CloudSyncPlanMedia",
            ),
            (
                EngineRequest::CloudSyncControl {
                    dir: "/sync".into(),
                    op: CloudSyncControlOp::Start,
                },
                "cloud_sync_control",
                "CloudSyncControl",
            ),
            (
                EngineRequest::CloudSyncTransportPoll { wait_ms: 0 },
                "cloud_sync_transport_poll",
                "CloudSyncTransportPoll",
            ),
            (
                EngineRequest::CloudSyncTransportReply {
                    call_id: 1,
                    reply: transport_reply,
                },
                "cloud_sync_transport_reply",
                "CloudSyncTransportReply",
            ),
            (
                EngineRequest::PreparePlayback {
                    id: "t".into(),
                    request_id: "r".into(),
                    cache_root: "/cache".into(),
                },
                "prepare_playback",
                "PreparePlayback",
            ),
            (
                EngineRequest::CancelPlayback {
                    request_id: "r".into(),
                },
                "cancel_playback",
                "CancelPlayback",
            ),
        ]
    }

    #[test]
    fn every_request_has_its_snake_case_wire_method_and_its_log_name() {
        for (request, method, name) in sample_requests() {
            let (wire_method, params) = request.to_call().unwrap();
            assert_eq!(wire_method, method, "{name}");
            assert_eq!(request.name(), name);
            assert!(
                params.get("method").is_none(),
                "{name}: method must leave params"
            );
        }
    }

    #[test]
    fn every_request_survives_a_to_call_and_from_call_round_trip() {
        for (request, _, name) in sample_requests() {
            let (method, params) = request.to_call().unwrap();
            let rebuilt = EngineRequest::from_call(&method, params.clone()).unwrap();
            assert_eq!(rebuilt.to_call().unwrap(), (method, params), "{name}");
        }
    }

    #[test]
    fn from_call_fills_omitted_params_with_their_serde_defaults() {
        let Ok(EngineRequest::GetHistoryPage {
            query,
            cursor,
            limit,
            sort,
        }) = EngineRequest::from_call("get_history_page", json!({}))
        else {
            panic!("expected GetHistoryPage");
        };
        assert!(query.is_none() && cursor.is_none() && limit.is_none() && sort.is_none());

        let Ok(EngineRequest::ModelStoreStatus { deep }) =
            EngineRequest::from_call("model_store_status", json!({}))
        else {
            panic!("expected ModelStoreStatus");
        };
        assert!(!deep);

        assert!(matches!(
            EngineRequest::from_call("health", Value::Null),
            Ok(EngineRequest::Health)
        ));
    }

    #[test]
    fn from_call_reads_history_sort_from_its_snake_case_name() {
        let Ok(EngineRequest::GetHistoryPage { sort, .. }) =
            EngineRequest::from_call("get_history_page", json!({"sort": "oldest"}))
        else {
            panic!("expected GetHistoryPage");
        };
        assert_eq!(sort, Some(HistorySort::Oldest));
    }

    #[test]
    fn from_call_refuses_unknown_methods_missing_and_mistyped_params() {
        assert!(EngineRequest::from_call("no_such_method", json!({})).is_err());
        // Wire methods are snake_case: the Rust variant name is not one.
        assert!(EngineRequest::from_call("Health", json!({})).is_err());
        assert!(EngineRequest::from_call("cancel_job", json!({})).is_err());
        assert!(EngineRequest::from_call("submit_jobs", json!({"jobs": "nope"})).is_err());
        assert!(EngineRequest::from_call("get_history_page", json!({"sort": "random"})).is_err());
    }

    #[test]
    fn from_call_takes_the_method_argument_over_a_method_key_in_params() {
        let request = EngineRequest::from_call("health", json!({"method": "shutdown"})).unwrap();
        assert!(matches!(request, EngineRequest::Health));
    }

    #[test]
    fn cloud_sync_control_reads_its_nested_op_and_refuses_unknown_ops() {
        let Ok(EngineRequest::CloudSyncControl { dir, op }) = EngineRequest::from_call(
            "cloud_sync_control",
            json!({"dir": "/sync", "op": {"op": "grant_consent", "choice": "start_fresh"}}),
        ) else {
            panic!("expected CloudSyncControl");
        };
        assert_eq!(dir, "/sync");
        assert_eq!(
            op,
            CloudSyncControlOp::GrantConsent {
                choice: CloudConsentChoice::StartFresh
            }
        );
        assert!(EngineRequest::from_call(
            "cloud_sync_control",
            json!({"dir": "/sync", "op": {"op": "explode"}})
        )
        .is_err());
    }

    #[test]
    fn engine_error_wire_uses_the_platform_as_message_for_needs_auth_only() {
        let needs =
            EngineError::new("needs_auth", "Sign in").with_details(json!({"platform": "tiktok"}));
        assert_eq!(
            engine_error_into_wire(needs),
            WireError::new("needs_auth", "tiktok")
        );

        let other =
            EngineError::new("cloud_sync", "boom").with_details(json!({"platform": "tiktok"}));
        assert_eq!(
            engine_error_into_wire(other),
            WireError::new("cloud_sync", "boom")
        );
    }

    #[test]
    fn engine_error_wire_keeps_the_message_when_needs_auth_has_no_usable_platform() {
        let cases = [
            EngineError::new("needs_auth", "Sign in"),
            EngineError::new("needs_auth", "Sign in").with_details(json!({"other": 1})),
            EngineError::new("needs_auth", "Sign in").with_details(json!({"platform": 5})),
        ];
        for error in cases {
            assert_eq!(
                engine_error_into_wire(error),
                WireError::new("needs_auth", "Sign in")
            );
        }
    }

    #[test]
    fn engine_error_from_wire_restores_platform_details_for_needs_auth_only() {
        let restored = engine_error_from_wire(WireError::new("needs_auth", "instagram"));
        assert_eq!(restored.code, "needs_auth");
        assert_eq!(restored.message, "instagram");
        assert_eq!(restored.details, Some(json!({"platform": "instagram"})));

        let other = engine_error_from_wire(WireError::new("blocked", "nope"));
        assert_eq!(other.code, "blocked");
        assert_eq!(other.message, "nope");
        assert_eq!(other.details, None);
    }

    #[test]
    fn engine_error_wire_round_trip_keeps_code_and_platform_but_replaces_the_message() {
        let original = EngineError::new("needs_auth", "Sign in to continue")
            .with_details(json!({"platform": "x"}));
        let back = engine_error_from_wire(engine_error_into_wire(original));
        assert_eq!(back.code, "needs_auth");
        assert_eq!(back.details, Some(json!({"platform": "x"})));
        // The wire has no details field, so the platform rides in the message and the human text is lost.
        assert_eq!(back.message, "x");
    }

    #[test]
    fn ok_response_answers_the_request_with_its_result() {
        let Frame::Response {
            id,
            ok,
            result,
            error,
            ..
        } = ok_response(7, json!({"a": 1}))
        else {
            panic!("not a response frame");
        };
        assert_eq!((id, ok), (7, true));
        assert_eq!(result, Some(json!({"a": 1})));
        assert_eq!(error, None);
    }

    #[test]
    fn err_response_carries_the_wire_error_with_the_needs_auth_platform_as_message() {
        let error = EngineError::new("needs_auth", "Sign in first")
            .with_details(json!({"platform": "instagram"}));
        let Frame::Response {
            id,
            ok,
            result,
            error,
            ..
        } = err_response(9, error)
        else {
            panic!("not a response frame");
        };
        assert_eq!((id, ok), (9, false));
        assert_eq!(result, None);
        assert_eq!(error, Some(WireError::new("needs_auth", "instagram")));
    }

    #[test]
    fn event_frame_carries_a_job_update_that_parse_event_reads_back() {
        let event = EngineEvent::JobUpdate(JobEvent {
            id: "job-1".into(),
            stage: Stage::Downloading,
            pct: 40,
            msg: Some("fetching".into()),
            error: None,
            error_kind: None,
            needs_auth: None,
        });
        let Frame::Event {
            id, event: payload, ..
        } = event_frame(Some(5), &event)
        else {
            panic!("not an event frame");
        };
        assert_eq!(id, Some(5));
        let Some(EngineEvent::JobUpdate(back)) = parse_event(&payload) else {
            panic!("job update did not parse");
        };
        assert_eq!(back.id, "job-1");
        assert_eq!(back.stage, Stage::Downloading);
        assert_eq!(back.pct, 40);
        assert_eq!(back.msg.as_deref(), Some("fetching"));
    }

    #[test]
    fn event_frame_without_a_request_id_is_unsolicited() {
        let event = EngineEvent::ModelStoreError {
            model_id: "m".into(),
        };
        assert!(matches!(
            event_frame(None, &event),
            Frame::Event { id: None, .. }
        ));
    }

    #[test]
    fn parse_event_reads_job_kind_and_camel_case_model_progress() {
        let kind = json!({"event": "job_kind", "id": "j", "job_kind": "tiktok"});
        let Some(EngineEvent::JobKind { id, job_kind }) = parse_event(&kind) else {
            panic!("job_kind did not parse");
        };
        assert_eq!(id, "j");
        assert_eq!(job_kind, Kind::TikTok);

        let progress = json!({
            "event": "model_store_progress",
            "modelId": "whisper",
            "phase": "download",
            "file": "a.bin",
            "received": 5,
            "total": 10
        });
        let Some(EngineEvent::ModelStoreProgress(ModelProgressEvent {
            model_id,
            phase,
            file,
            received,
            total,
        })) = parse_event(&progress)
        else {
            panic!("model_store_progress did not parse");
        };
        assert_eq!(model_id, "whisper");
        assert_eq!(phase, "download");
        assert_eq!(file.as_deref(), Some("a.bin"));
        assert_eq!((received, total), (5, 10));
    }

    #[test]
    fn parse_event_refuses_unknown_missing_field_and_non_object_events() {
        assert!(parse_event(&json!({"event": "not_an_event"})).is_none());
        assert!(parse_event(&json!({"event": "model_store_error"})).is_none());
        assert!(parse_event(&json!("job_update")).is_none());
    }

    #[test]
    fn cloud_queue_mode_uses_the_phone_wire_tags() {
        let cases = [
            ("transcribe", CloudQueueMode::Transcribe),
            ("download_audio", CloudQueueMode::DownloadAudio),
            ("download_video", CloudQueueMode::DownloadVideo),
            ("both", CloudQueueMode::TranscribeAndDownload),
            ("images", CloudQueueMode::Images),
        ];
        for (tag, mode) in cases {
            assert_eq!(
                serde_json::from_value::<CloudQueueMode>(json!(tag)).unwrap(),
                mode,
                "{tag}"
            );
        }
        assert!(
            serde_json::from_value::<CloudQueueMode>(json!("transcribe_and_download")).is_err()
        );
    }

    #[test]
    fn cloud_sync_state_and_consent_use_snake_case_tags() {
        let states = [
            ("off", CloudSyncServiceState::Off),
            ("syncing", CloudSyncServiceState::Syncing),
            ("ready", CloudSyncServiceState::Ready),
            ("unavailable", CloudSyncServiceState::Unavailable),
            ("consent_needed", CloudSyncServiceState::ConsentNeeded),
        ];
        for (tag, state) in states {
            assert_eq!(
                serde_json::from_value::<CloudSyncServiceState>(json!(tag)).unwrap(),
                state,
                "{tag}"
            );
        }
        let choices = [
            ("merge", CloudConsentChoice::Merge),
            ("start_fresh", CloudConsentChoice::StartFresh),
        ];
        for (tag, choice) in choices {
            assert_eq!(
                serde_json::from_value::<CloudConsentChoice>(json!(tag)).unwrap(),
                choice,
                "{tag}"
            );
        }
        assert!(serde_json::from_value::<CloudSyncServiceState>(json!("consent-needed")).is_err());
    }

    #[test]
    fn cloud_sync_service_status_detail_is_optional() {
        let status: CloudSyncServiceStatus =
            serde_json::from_value(json!({"enabled": true, "state": "unavailable"})).unwrap();
        assert_eq!(
            status,
            CloudSyncServiceStatus {
                enabled: true,
                state: CloudSyncServiceState::Unavailable,
                detail: None,
            }
        );
    }

    #[test]
    fn cloud_media_plan_without_media_is_a_plain_transcribe() {
        let plan: CloudMediaPlan = serde_json::from_value(json!({})).unwrap();
        assert_eq!(plan.media, None);

        let plan: CloudMediaPlan =
            serde_json::from_value(json!({"media": {"action": "download", "video": "source"}}))
                .unwrap();
        assert_eq!(
            plan.media,
            Some(MediaSpec {
                action: MediaAction::Download,
                video: Some(VideoQuality::Source),
                audio: None,
            })
        );
    }

    #[test]
    fn cloud_transport_call_fetch_changes_takes_an_optional_byte_token() {
        let fresh: CloudTransportCall =
            serde_json::from_value(json!({"call": "fetch_changes"})).unwrap();
        assert_eq!(fresh, CloudTransportCall::FetchChanges { since: None });

        let with: CloudTransportCall =
            serde_json::from_value(json!({"call": "fetch_changes", "since": [0, 255]})).unwrap();
        assert_eq!(
            with,
            CloudTransportCall::FetchChanges {
                since: Some(vec![0, 255])
            }
        );

        assert!(serde_json::from_value::<CloudTransportCall>(
            json!({"call": "fetch_changes", "since": [256]})
        )
        .is_err());
        assert!(serde_json::from_value::<CloudTransportCall>(json!({"call": "nope"})).is_err());
    }

    #[test]
    fn cloud_transport_poll_without_a_call_is_empty_and_with_one_carries_its_id() {
        let empty: CloudTransportPoll = serde_json::from_value(json!({})).unwrap();
        assert_eq!(empty, CloudTransportPoll::default());
        assert!(empty.call.is_none());

        let polled: CloudTransportPoll =
            serde_json::from_value(json!({"call": {"call_id": 4, "call": {"call": "stop"}}}))
                .unwrap();
        assert_eq!(
            polled.call,
            Some(CloudTransportEnvelope {
                call_id: 4,
                call: CloudTransportCall::Stop,
            })
        );
    }

    #[test]
    fn cloud_change_page_defaults_to_an_empty_final_page() {
        let page: CloudChangePage = serde_json::from_value(json!({})).unwrap();
        assert_eq!(page, CloudChangePage::default());
        assert!(!page.partial);
        assert!(!page.more_coming);
        assert!(page.records.is_empty());
        assert!(page.deleted_record_names.is_empty());
        assert_eq!(page.new_token, None);
    }

    #[test]
    fn cloud_transport_reply_carries_ok_and_err_as_externally_tagged_results() {
        let ok = CloudTransportReply {
            generation: 3,
            result: Ok(CloudTransportOk::Available {
                account_scope: Some("scope".into()),
            }),
        };
        assert_eq!(
            serde_json::to_value(&ok).unwrap(),
            json!({"generation": 3, "result": {"Ok": {"reply": "available", "account_scope": "scope"}}})
        );

        let err = CloudTransportReply {
            generation: 0,
            result: Err(rightkit_sync::wire::WireError::new(
                "unavailable",
                "no account",
                None,
            )),
        };
        assert_eq!(
            serde_json::to_value(&err).unwrap(),
            json!({"generation": 0, "result": {"Err": {"kind": "unavailable", "message": "no account"}}})
        );
    }

    #[test]
    fn cloud_transport_reply_generation_defaults_to_zero_and_reads_both_arms() {
        let bare: CloudTransportReply =
            serde_json::from_value(json!({"result": {"Ok": {"reply": "done"}}})).unwrap();
        assert_eq!(bare.generation, 0);
        assert!(matches!(bare.result, Ok(CloudTransportOk::Done)));

        let failed: CloudTransportReply =
            serde_json::from_value(json!({"result": {"Err": {"kind": "k"}}})).unwrap();
        assert!(failed.result.is_err());
    }

    #[test]
    fn cloud_record_outcome_error_and_server_record_are_optional() {
        let outcome: CloudRecordOutcome =
            serde_json::from_value(json!({"record_name": "r1"})).unwrap();
        assert_eq!(outcome.record_name, "r1");
        assert!(outcome.error.is_none());
        assert!(outcome.server_record.is_none());
    }
}
