//! Release records, progress, transport values and checks shared by update hosts.

use serde::Serialize;
use std::any::Any;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::Url;

/// The event progress is sent as.
pub const EVENT_UPDATE_PROGRESS: &str = "rightkit://update-progress";
/// Least time between two progress events of one download (the last one always goes).
pub const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(100);
/// Most live handles at once.
pub const MAX_HANDLES: usize = 4;
/// How long a handle lives after the check that made it.
pub const DEFAULT_HANDLE_TTL: Duration = Duration::from_secs(60 * 60);

// ---- vocabulary ------------------------------------------------------------------------------

/// What kind of release. A patch is public; an update is entitlement-gated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateKind {
    Patch,
    Update,
}

/// Why an update (or a request) is refused. Serialises to the `UpdateRefusal` the renderer knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateRefusal {
    NotLicensed,
    Expired,
    Revoked,
    TierIneligible,
    Busy,
    Unresolved,
    DisabledNoPublicPatch,
    Offline,
    None,
}

impl UpdateRefusal {
    /// The refusal for a wire name (`UpdateAuthError::refusal()` of the licence crate).
    pub fn from_wire(name: &str) -> Self {
        match name {
            "expired" => Self::Expired,
            "revoked" => Self::Revoked,
            "tierIneligible" => Self::TierIneligible,
            "busy" => Self::Busy,
            "unresolved" => Self::Unresolved,
            "disabledNoPublicPatch" => Self::DisabledNoPublicPatch,
            "offline" => Self::Offline,
            "none" => Self::None,
            _ => Self::NotLicensed,
        }
    }

    pub fn message(self) -> UpdateMessage {
        match self {
            Self::Busy => UpdateMessage::Busy,
            Self::Unresolved => UpdateMessage::Unresolved,
            Self::Expired => UpdateMessage::Expired,
            Self::Revoked => UpdateMessage::Revoked,
            Self::Offline => UpdateMessage::NetworkUnavailable,
            Self::None => UpdateMessage::None,
            _ => UpdateMessage::UpdateRefused,
        }
    }
}

/// The fixed message codes (a subset of `UPDATE_MESSAGES` in `@rightkit/app-update/native`). The
/// renderer owns the text; native sends only the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateMessage {
    None,
    Unconfigured,
    Busy,
    /// An install waits until the app is idle (`UpdateHost::set_busy`). The app supplies the words.
    Deferred,
    /// An update is installed; nothing else can be checked or installed until the app restarts.
    RestartRequired,
    Unresolved,
    NetworkUnavailable,
    Revoked,
    Expired,
    Forbidden,
    Unsupported,
    UpdateRefused,
    UpdateFailed,
    VerifyFailed,
    StoreFailed,
    Unknown,
}

/// Machine states of the update flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateState {
    Idle,
    Checking,
    Available,
    Downloading,
    Downloaded,
    Installing,
    /// The installer finished and the app still runs: a restart finishes the update.
    Installed,
    Failed,
}

/// Error codes a command rejects with (`UpdateErrorCode` in the renderer package).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateErrorCode {
    Unconfigured,
    Busy,
    Unresolved,
    Network,
    Store,
    Verify,
    Forbidden,
    Unsupported,
    Unknown,
}

/// The answer to `rightkit_update_check`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckView {
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<UpdateKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    pub eligible: bool,
    pub refusal: UpdateRefusal,
    /// Present only for an available, eligible release.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handle_id: Option<String>,
    /// Unix milliseconds of this check.
    pub checked_at: u64,
    /// Always `true`: the view was read from native state just now.
    pub fresh: bool,
}

/// The answer to `rightkit_update_status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatusView {
    pub state: UpdateState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub handle_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<UpdateKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    pub message: UpdateMessage,
}

/// One `rightkit://update-progress` payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub handle_id: String,
    pub received: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
}

impl UpdateProgress {
    /// `received` never exceeds `total` (the renderer refuses a payload that does).
    pub fn new(handle_id: &str, received: u64, total: Option<u64>) -> Self {
        Self {
            handle_id: handle_id.to_owned(),
            received: total.map_or(received, |t| received.min(t)),
            total,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadState {
    Downloaded,
    Cancelled,
    Failed,
    Refused,
}

/// The answer to `rightkit_update_download`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateDownloadResult {
    pub handle_id: String,
    pub state: DownloadState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<UpdateRefusal>,
    pub message: UpdateMessage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallState {
    Installing,
    Refused,
    Failed,
}

/// Why an install was refused: a refusal, or the handle's own state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum InstallReason {
    /// The app is busy with work an install must not interrupt (`UpdateHost::set_busy`). The handle
    /// stays valid; install again when the app is idle.
    Deferred,
    NotLicensed,
    Expired,
    Revoked,
    TierIneligible,
    Busy,
    Unresolved,
    DisabledNoPublicPatch,
    Offline,
    None,
    /// The handle is from an older check, expired, unknown, not downloaded, or its staged bytes changed.
    Stale,
    /// The handle already began installing.
    Consumed,
}

impl From<UpdateRefusal> for InstallReason {
    fn from(r: UpdateRefusal) -> Self {
        match r {
            UpdateRefusal::NotLicensed => Self::NotLicensed,
            UpdateRefusal::Expired => Self::Expired,
            UpdateRefusal::Revoked => Self::Revoked,
            UpdateRefusal::TierIneligible => Self::TierIneligible,
            UpdateRefusal::Busy => Self::Busy,
            UpdateRefusal::Unresolved => Self::Unresolved,
            UpdateRefusal::DisabledNoPublicPatch => Self::DisabledNoPublicPatch,
            UpdateRefusal::Offline => Self::Offline,
            UpdateRefusal::None => Self::None,
        }
    }
}

/// The answer to `rightkit_update_install`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInstallResult {
    pub state: InstallState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<InstallReason>,
    pub message: UpdateMessage,
}

/// The answer to `rightkit_update_cancel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CancelResult {
    pub cancelled: bool,
}

// ---- seams -----------------------------------------------------------------------------------

/// Headers for ONE request. Not `Clone`, not `Serialize`, redacted `Debug`; values are zeroed on
/// drop. They exist only between the authority and the transport.
pub struct RequestHeaders {
    entries: Vec<(String, String)>,
}

impl RequestHeaders {
    pub fn new(entries: Vec<(String, String)>) -> Self {
        Self { entries }
    }

    /// No header at all (the public route).
    pub fn none() -> Self {
        Self::new(Vec::new())
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Header names, never values.
    pub fn names(&self) -> Vec<&str> {
        self.entries.iter().map(|(n, _)| n.as_str()).collect()
    }

    /// Call `set(name, value)` for each header, for a transport that sets headers one by one. Mark
    /// the values sensitive there and do not log them.
    pub fn each(&self, mut set: impl FnMut(&str, &str)) {
        for (name, value) in &self.entries {
            set(name, value);
        }
    }
}

impl std::fmt::Debug for RequestHeaders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "RequestHeaders({} header(s), <redacted>)",
            self.entries.len()
        )
    }
}

impl Drop for RequestHeaders {
    fn drop(&mut self) {
        for (_, value) in &mut self.entries {
            let mut bytes = std::mem::take(value).into_bytes();
            bytes.fill(0);
            std::hint::black_box(&bytes);
        }
    }
}

/// An opaque binding an `UpdateAuthority` made at the start of an update. The host only carries it.
#[derive(Clone)]
pub struct BindingToken(Arc<dyn Any + Send + Sync>);

impl BindingToken {
    pub fn new<T: Any + Send + Sync>(binding: T) -> Self {
        Self(Arc::new(binding))
    }

    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.0.downcast_ref::<T>()
    }
}

impl std::fmt::Debug for BindingToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BindingToken(..)")
    }
}

/// Which route a release takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateRoute {
    /// A patch: no licence, no headers.
    Public,
    /// An update: entitlement-gated.
    Private,
}

/// A release the transport found. Native-only: it has no `Serialize`, and the artifact URL never
/// reaches a DTO.
#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    /// The immutable release this is (a version or id the authority binds to).
    pub release_id: String,
    pub version: String,
    pub kind: UpdateKind,
    pub date: Option<String>,
    pub notes_summary: Option<String>,
    pub tier: Option<String>,
    /// The platform this artifact is for (see [`current_platform`]).
    pub platform: String,
    pub artifact_url: Url,
}

/// The digest and length of the bytes a download staged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedIdentity {
    /// Lowercase hex SHA-256.
    pub sha256: String,
    pub length: u64,
}

/// A staged, verified artifact. Not `Clone`: install consumes it.
pub struct StagedArtifact {
    pub identity: StagedIdentity,
    /// The transport's own handle to the staged bytes (a path, an in-memory update object).
    pub token: Box<dyn Any + Send + Sync>,
}

impl std::fmt::Debug for StagedArtifact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StagedArtifact")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

/// Why a transport step failed. Fixed set: the host never forwards transport text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportError {
    Network,
    /// A request was refused by the authorizer (the licence changed, a host was not allowed).
    Refused(UpdateRefusal),
    Cancelled,
    /// The signature or digest did not verify.
    Verify,
    /// The installer did not run to completion.
    Interrupted,
    Failed,
}

/// The answer to `rightkit_update_release_status`: the closed shape of
/// `ReleaseStatus` in `@rightkit/app-update` (`isReleaseStatus`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseStatusView {
    /// Always `1`.
    pub schema: u8,
    pub app_key: String,
    pub platform: Option<String>,
    pub patch_version: Option<String>,
    pub update_version: Option<String>,
}

/// Longest value a release-status field may carry.
const MAX_STATUS_TEXT: usize = 256;

/// Validate a release-status body against the shape `isReleaseStatus` accepts: a JSON object with
/// exactly the keys `schema` (the number 1), `appKey` (a non-empty string) and `platform`,
/// `patchVersion`, `updateVersion` (each a string or null, none missing). Anything else, and any
/// string over 256 characters or holding a control character, is `None`.
pub fn parse_release_status(body: &[u8]) -> Option<ReleaseStatusView> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let record = value.as_object()?;
    const KEYS: [&str; 5] = [
        "schema",
        "appKey",
        "platform",
        "patchVersion",
        "updateVersion",
    ];
    if record.len() != KEYS.len() || !KEYS.iter().all(|k| record.contains_key(*k)) {
        return None;
    }
    let text = |v: &serde_json::Value| -> Option<String> {
        let t = v.as_str()?;
        (t.chars().count() <= MAX_STATUS_TEXT && !t.chars().any(char::is_control))
            .then(|| t.to_owned())
    };
    let nullable = |v: &serde_json::Value| -> Option<Option<String>> {
        if v.is_null() {
            Some(None)
        } else {
            text(v).map(Some)
        }
    };
    if record["schema"].as_f64() != Some(1.0) {
        return None;
    }
    let app_key = text(&record["appKey"]).filter(|k| !k.is_empty())?;
    Some(ReleaseStatusView {
        schema: 1,
        app_key,
        platform: nullable(&record["platform"])?,
        patch_version: nullable(&record["patchVersion"])?,
        update_version: nullable(&record["updateVersion"])?,
    })
}

// ---- policy ----------------------------------------------------------------------------------

/// The platform string releases are matched against: `<os>-<arch>` with the updater's names
/// (`windows`, `darwin`, `linux`; `x86_64`, `aarch64`, ...).
pub fn current_platform() -> String {
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    };
    format!("{os}-{}", std::env::consts::ARCH)
}

// ---- progress --------------------------------------------------------------------------------

/// Bounds the progress events of one download: at most one per [`PROGRESS_MIN_INTERVAL`], never a
/// regression, the last one always.
#[derive(Debug)]
pub struct ProgressThrottle {
    min_interval: Duration,
    last_emit: Option<Instant>,
    last_received: u64,
}

impl ProgressThrottle {
    pub fn new(min_interval: Duration) -> Self {
        Self {
            min_interval,
            last_emit: None,
            last_received: 0,
        }
    }

    /// Whether to send this reading now.
    pub fn admit(&mut self, now: Instant, received: u64, total: Option<u64>) -> bool {
        if received < self.last_received {
            return false;
        }
        let done = total.is_some_and(|t| received >= t);
        let due = self
            .last_emit
            .is_none_or(|t| now.saturating_duration_since(t) >= self.min_interval);
        if done || due {
            self.last_emit = Some(now);
            self.last_received = received;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_status_distinguishes_absent_and_explicit_null() {
        let mut record = serde_json::json!({
            "schema": 1, "appKey": "editor", "platform": null, "patchVersion": null,
            "updateVersion": "2.0.0"
        });
        let status = parse_release_status(record.to_string().as_bytes()).unwrap();
        assert_eq!(status.update_version.as_deref(), Some("2.0.0"));
        assert_eq!(status.patch_version, None);
        record.as_object_mut().unwrap().remove("patchVersion");
        assert!(parse_release_status(record.to_string().as_bytes()).is_none());
    }
}
