//! Native update host: `rightkit_update_check / _status / _release_status / _download / _install / _cancel`
//! (feature `update`, PK13-2, K13 "updates").
//!
//! `@rightkit/app-update/native` owns policy, status copy and UI scheduling; this module is the
//! native half it talks to. The renderer asks and is told; it never carries a URL, a header, a
//! token or a licence revision.
//!
//! ```ignore
//! let host = UpdateHost::new(
//!     UpdatePolicy::new(UpdateHostPolicy::new(["updates.example.com"], ["dl.example.com"])?),
//!     LicenseAuthority::new(update_auth_provider),      // feature `update-license`
//!     TauriUpdateTransport::new(app.handle().clone(), native_update_config)?,
//! )?;
//! HostServices::builder()
//!     .update(ServiceTrust::for_labels(["main", "settings"]), host)
//!     /* ... */
//!     .build()?
//!     .install(app.handle())?;
//! // invoke_handler: rightkit_tauri_shell::handler![...]  (the five commands are listed for you)
//! ```
//!
//! # Rules
//!
//! * **Closed DTOs.** Every answer is one of [`UpdateCheckView`], [`UpdateStatusView`],
//!   [`UpdateDownloadResult`], [`UpdateInstallResult`], `{ cancelled }` or an [`UpdateHostError`]:
//!   fixed fields, fixed message codes ([`UpdateMessage`]), no free text from the transport or the
//!   authority. The release's artifact URL stays in native memory ([`ReleaseInfo`] has no
//!   `Serialize`); request headers exist only as [`RequestHeaders`] (not `Clone`, not
//!   `Serialize`, redacted `Debug`, zeroed on drop), handed to the transport inside one request.
//! * **Authorization per request, inside the allowlist.** The transport asks
//!   [`RequestAuthorizer::authorize`] for the headers of EVERY request it makes, redirect hops
//!   included. The compiled [`UpdateHostPolicy`] (https only, no userinfo, exact hosts) is checked
//!   BEFORE the authority is asked, so a redirect to a host outside the allowlist gets no headers
//!   and the authority never sees it.
//! * **A binding, never recaptured.** The check captures the licence binding once
//!   ([`UpdateAuthority::begin`]); download and install use that same binding
//!   ([`UpdateAuthority::validate`]). The revision is rechecked before the download starts, when it
//!   ends, and at install admission. A licence that changed since the check refuses the update.
//! * **Opaque, generation-bound handles.** `handleId` is 128 random bits. Every `check` starts a new
//!   generation; a handle of an older generation, an expired one or an unknown one is `stale`; one
//!   that began installing is `consumed` and can never install again.
//! * **Staging identity.** The digest and length the download staged are recorded; install
//!   re-reads them and refuses (`stale`) when they changed.
//! * **Platform and tier.** A release for another platform is not offered; a release whose tier is
//!   not in [`UpdatePolicy::allowed_tiers`] is offered as `eligible: false, refusal: tierIneligible`
//!   with no handle.
//! * **The caller is a trusted app window.** Each command goes through the host caller policy
//!   (`ServiceId::UPDATE`) before it touches the host; a content webview, a foreign origin or an
//!   untrusted label is refused.
//! * **Progress** goes only to the window that started the download, as
//!   `rightkit://update-progress`, at most [`PROGRESS_MIN_INTERVAL`] apart.
//!
//! The Tauri updater itself (HTTP, signature verification, install) is behind [`UpdateTransport`],
//! the same seam [`UpdateAuthority`] is: this crate adds no updater or signing framework, and the
//! licence crate is optional (`update-license`).

#[cfg(feature = "update-license")]
mod accepted_keys;
#[cfg(feature = "update-free")]
pub mod free;
#[cfg(feature = "update-free")]
pub mod github;
pub mod managed_install;
pub mod tauri_transport;
pub use tauri_transport::{client_policy, TauriUpdateConfig, TauriUpdateTransport};

use std::any::Any;
use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{Manager, Url, Webview, Wry};

use crate::caller_gate::{self, CallerFacts};
use crate::error::ShellError;
use crate::host::{self, HostError, HostServices, ServiceId};

/// The event progress is sent as.
pub const EVENT_UPDATE_PROGRESS: &str = "rightkit://update-progress";
/// Least time between two progress events of one download (the last one always goes).
pub const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(100);
/// Most live handles at once.
pub const MAX_HANDLES: usize = 4;
/// How long a handle lives after the check that made it.
pub const DEFAULT_HANDLE_TTL: Duration = Duration::from_secs(60 * 60);
/// Consumed handles remembered so a second install says `consumed` rather than `stale`.
const MAX_TOMBSTONES: usize = 8;
const MAX_TEXT: usize = 2048;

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

    fn message(self) -> UpdateMessage {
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

/// What a command rejects with: `{ code, message }` from the fixed vocabularies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct UpdateHostError {
    pub code: UpdateErrorCode,
    pub message: UpdateMessage,
}

impl UpdateHostError {
    pub fn new(code: UpdateErrorCode, message: UpdateMessage) -> Self {
        Self { code, message }
    }

    fn busy() -> Self {
        Self::new(UpdateErrorCode::Busy, UpdateMessage::Busy)
    }

    /// The code stays `busy`: a renderer package older than `restartRequired` knows it.
    fn restart_required() -> Self {
        Self::new(UpdateErrorCode::Busy, UpdateMessage::RestartRequired)
    }
}

impl std::fmt::Display for UpdateHostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "update error: {:?}", self.code)
    }
}

impl std::error::Error for UpdateHostError {}

impl From<HostError> for UpdateHostError {
    /// A refused caller is `forbidden`, a missing service `unsupported`; nothing else leaks.
    fn from(e: HostError) -> Self {
        match e.code {
            "permission_denied" => Self::new(UpdateErrorCode::Forbidden, UpdateMessage::Forbidden),
            "unsupported" => Self::new(UpdateErrorCode::Unsupported, UpdateMessage::Unsupported),
            _ => Self::new(UpdateErrorCode::Unknown, UpdateMessage::Unknown),
        }
    }
}

impl From<crate::caller_gate::CallerError> for UpdateHostError {
    fn from(_: crate::caller_gate::CallerError) -> Self {
        Self::new(UpdateErrorCode::Forbidden, UpdateMessage::Forbidden)
    }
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

/// The app's busy flag for the install gate (#1019). Trusted update-service callers only (the host's
/// caller gate applies), like the other update commands.
#[tauri::command]
pub fn rightkit_update_set_busy(webview: Webview<Wry>, busy: bool) -> Result<(), UpdateHostError> {
    let host = update_host(&webview, "set_busy")?;
    host.set_busy(busy);
    Ok(())
}

/// Request a relaunch after a completed install (#1132). A host with a quit drain is drained first,
/// so this can answer before the restart. Then the registered release hooks run and the
/// single-instance claims are freed before the new process starts. Requesting restart preserves
/// the normal Tauri exit lifecycle.
#[tauri::command]
pub fn rightkit_update_relaunch(webview: Webview<Wry>) -> Result<(), UpdateHostError> {
    let host = update_host(&webview, "relaunch")?;
    if !host.install_completed() {
        return Err(UpdateHostError::new(
            UpdateErrorCode::Unknown,
            UpdateMessage::UpdateFailed,
        ));
    }
    crate::lifecycle::note_open_window(webview.app_handle());
    crate::lifecycle::request_restart(webview.app_handle());
    Ok(())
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

/// An opaque binding an [`UpdateAuthority`] made at the start of an update. The host only carries it.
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

/// Decides what an update request may carry. The licence adapter is [`LicenseAuthority`]
/// (feature `update-license`); a host with no licensing implements a public-only authority.
pub trait UpdateAuthority: Send + Sync + 'static {
    /// Capture the binding for a new update, once. `Private` is refused unless a valid entitlement
    /// exists now.
    fn begin(&self, route: UpdateRoute) -> Result<BindingToken, UpdateRefusal>;
    /// The same binding, now for release `release_id`. Never recaptures the licence revision.
    fn with_release(&self, binding: &BindingToken, release_id: &str) -> BindingToken;
    /// Revalidate the binding without a request: unchanged revision, valid entitlement.
    fn validate(&self, binding: &BindingToken) -> Result<(), UpdateRefusal>;
    /// The headers `url` may carry for `binding`.
    fn authorize(&self, binding: &BindingToken, url: &Url)
        -> Result<RequestHeaders, UpdateRefusal>;
}

/// The hosts the updater may talk to, compiled into the app. Exact lowercase DNS names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateHostPolicy {
    check_hosts: BTreeSet<String>,
    artifact_hosts: BTreeSet<String>,
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host == host.to_ascii_lowercase()
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

impl UpdateHostPolicy {
    /// `check_hosts` serve the metadata, `artifact_hosts` the artifacts. Each is a lowercase DNS
    /// name with no scheme, port or path; both lists need an entry.
    pub fn new<C, A>(check_hosts: C, artifact_hosts: A) -> Result<Self, ShellError>
    where
        C: IntoIterator,
        C::Item: Into<String>,
        A: IntoIterator,
        A::Item: Into<String>,
    {
        let check_hosts: BTreeSet<String> = check_hosts.into_iter().map(Into::into).collect();
        let artifact_hosts: BTreeSet<String> = artifact_hosts.into_iter().map(Into::into).collect();
        if check_hosts.is_empty()
            || artifact_hosts.is_empty()
            || !check_hosts
                .iter()
                .chain(&artifact_hosts)
                .all(|h| valid_host(h))
        {
            return Err(ShellError::Invalid(
                "update hosts must be non-empty lowercase DNS names (no scheme, port or path)"
                    .into(),
            ));
        }
        Ok(Self {
            check_hosts,
            artifact_hosts,
        })
    }

    /// Whether a request to `url` may be authorized at all: https, no userinfo, no explicit port, a
    /// listed host.
    pub fn allows(&self, url: &Url) -> bool {
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
        {
            return false;
        }
        url.host_str()
            .map(str::to_ascii_lowercase)
            .is_some_and(|h| self.check_hosts.contains(&h) || self.artifact_hosts.contains(&h))
    }

    /// The Right Suite policy for `app_key`, from the RightKit-owned API contract
    /// (`rightkit_license::suite_api`): the current API host is the only check host and the
    /// app's own artifact hosts the only artifact hosts. The retired host is never allowed, and an
    /// app does not receive another app's hosts. An unlisted or malformed key is refused.
    #[cfg(feature = "update-license")]
    pub fn right_suite(app_key: &str) -> Result<Self, ShellError> {
        use rightkit_license::suite_api;
        let artifact_hosts = suite_api::artifact_hosts(app_key)
            .map_err(|e| ShellError::Invalid(format!("Right Suite update hosts: {e}")))?;
        Self::new(
            suite_api::update_check_hosts().iter().copied(),
            artifact_hosts,
        )
    }
}

/// What the transport asks to authorize each request. Checks the compiled allowlist first.
pub struct RequestAuthorizer<'a> {
    hosts: &'a UpdateHostPolicy,
    authority: &'a dyn UpdateAuthority,
    binding: &'a BindingToken,
}

impl RequestAuthorizer<'_> {
    /// The headers `url` may carry. A URL outside the allowlist is refused without asking the
    /// authority, so a redirect cannot carry credentials to another host.
    pub fn authorize(&self, url: &Url) -> Result<RequestHeaders, UpdateRefusal> {
        if !self.hosts.allows(url) {
            return Err(UpdateRefusal::NotLicensed);
        }
        self.authority.authorize(self.binding, url)
    }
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

/// The updater: the Tauri updater / install path behind a narrow seam. Every request it makes asks
/// `auth.authorize(url)` for its headers, including each redirect hop.
pub trait UpdateTransport: Send + Sync + 'static {
    /// Fetch the release metadata. `None`: no newer release.
    fn check(&self, auth: &RequestAuthorizer<'_>) -> Result<Option<ReleaseInfo>, TransportError>;
    /// Download and verify the artifact. `progress(received, total)` returns `false` when the
    /// download was cancelled: stop and answer [`TransportError::Cancelled`].
    fn download(
        &self,
        release: &ReleaseInfo,
        auth: &RequestAuthorizer<'_>,
        progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<StagedArtifact, TransportError>;
    /// Re-read the identity of the staged bytes (so a swap after the download is seen).
    fn staged_identity(&self, staged: &StagedArtifact) -> Result<StagedIdentity, TransportError>;
    /// Run the installer on the staged artifact.
    fn install(&self, staged: StagedArtifact) -> Result<(), TransportError>;
    /// Read the release status at `url` (already checked against the host allowlist): an
    /// unauthenticated GET with the transport's https-only, no-redirect client, whose body must
    /// pass [`parse_release_status`]. A transport without this answers `Failed`.
    fn release_status(&self, _url: &Url) -> Result<ReleaseStatusView, TransportError> {
        Err(TransportError::Failed)
    }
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

/// Fixed configuration of an update host.
#[derive(Debug, Clone)]
pub struct UpdatePolicy {
    pub hosts: UpdateHostPolicy,
    /// Releases for any other platform are not offered. Default [`current_platform`].
    pub platform: String,
    /// When set, only a release whose tier is listed is eligible.
    pub allowed_tiers: Option<BTreeSet<String>>,
    pub max_handles: usize,
    pub handle_ttl: Duration,
    /// Where `release_status` reads from; none means the host answers `unsupported`. Its host
    /// must pass `hosts` (checked again on every read).
    pub release_status_url: Option<Url>,
    /// Let an install that a package manager or a store owns (see [`managed_install`]) update itself.
    /// Default `false`: `UpdateHost::check` refuses it with `unsupported`, because the manager owns the
    /// files and the self-update would fight it.
    pub allow_managed_install: bool,
}

impl UpdatePolicy {
    pub fn new(hosts: UpdateHostPolicy) -> Self {
        Self {
            hosts,
            platform: current_platform(),
            allowed_tiers: None,
            max_handles: MAX_HANDLES,
            handle_ttl: DEFAULT_HANDLE_TTL,
            release_status_url: None,
            allow_managed_install: false,
        }
    }

    /// The Right Suite policy for `app_key`: [`UpdateHostPolicy::right_suite`] hosts plus the
    /// contract's release-status URL for the app.
    #[cfg(feature = "update-license")]
    pub fn right_suite(app_key: &str) -> Result<Self, ShellError> {
        let hosts = UpdateHostPolicy::right_suite(app_key)?;
        let status = rightkit_license::suite_api::release_status_url(app_key)
            .map_err(|e| ShellError::Invalid(format!("Right Suite release status: {e}")))?;
        let mut status = Url::parse(&status)
            .map_err(|_| ShellError::Invalid("Right Suite release status URL".into()))?;
        // The status endpoint filters by `platform` and answers the latest release across all
        // platforms without it, so the status read names this host's OS (`darwin` or `windows`,
        // the updater's platform names without the architecture suffix).
        let os = current_platform();
        let os = os.split('-').next().unwrap_or_default().to_owned();
        status.query_pairs_mut().append_pair("platform", &os);
        Ok(Self::new(hosts).release_status_url(status))
    }

    /// Read the release status from `url`.
    pub fn release_status_url(mut self, url: Url) -> Self {
        self.release_status_url = Some(url);
        self
    }

    pub fn platform(mut self, platform: &str) -> Self {
        self.platform = platform.to_owned();
        self
    }

    pub fn allowed_tiers<I, S>(mut self, tiers: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allowed_tiers = Some(tiers.into_iter().map(Into::into).collect());
        self
    }

    pub fn handle_ttl(mut self, ttl: Duration) -> Self {
        self.handle_ttl = ttl;
        self
    }

    /// Allow self-update of a package-manager-managed install (off by default).
    pub fn allow_managed_install(mut self, allow: bool) -> Self {
        self.allow_managed_install = allow;
        self
    }

    fn tier_allowed(&self, tier: Option<&str>) -> bool {
        match (&self.allowed_tiers, tier) {
            (None, _) => true,
            (Some(allowed), Some(t)) => allowed.contains(t),
            (Some(_), None) => false,
        }
    }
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

// ---- host ------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Checking,
    Downloading,
    Installing,
}

enum Stage {
    Available,
    Downloading,
    Downloaded {
        staged: Option<StagedArtifact>,
        identity: StagedIdentity,
    },
    Failed,
}

struct Entry {
    id: String,
    generation: u64,
    release: ReleaseInfo,
    binding: BindingToken,
    stage: Stage,
    created: Instant,
    cancel: Arc<AtomicBool>,
    received: u64,
    total: Option<u64>,
}

#[derive(Default)]
struct HostState {
    generation: u64,
    phase: Option<Phase>,
    handles: Vec<Entry>,
    consumed: VecDeque<String>,
    last_message: Option<UpdateMessage>,
    failed: bool,
    /// The version and kind an install put in place on the transport. Gates
    /// `rightkit_update_relaunch` (#1132); no operation starts until the app restarts.
    installed: Option<(String, UpdateKind)>,
    /// The app's busy flag (`UpdateHost::set_busy`, #1019).
    app_busy: bool,
}

impl HostState {
    fn phase(&self) -> Phase {
        self.phase.unwrap_or(Phase::Idle)
    }

    /// Whether a check, a download or an install may start now.
    fn admit(&self) -> Result<(), UpdateHostError> {
        if self.installed.is_some() {
            return Err(UpdateHostError::restart_required());
        }
        if self.phase() != Phase::Idle {
            return Err(UpdateHostError::busy());
        }
        Ok(())
    }
}

/// Ends the running phase as failed when the operation panics, so the next check can start.
struct PanicEndsPhase<'a> {
    host: &'a UpdateHost,
    handle_id: Option<&'a str>,
}

impl Drop for PanicEndsPhase<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.host.fail(self.handle_id, UpdateMessage::UpdateFailed);
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn clip(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(MAX_TEXT)
        .collect()
}

fn random_handle() -> Result<String, UpdateHostError> {
    crate::entropy::random_hex(16)
        .map_err(|_| UpdateHostError::new(UpdateErrorCode::Unknown, UpdateMessage::Unknown))
}

fn transport_message(e: TransportError) -> (UpdateErrorCode, UpdateMessage) {
    match e {
        TransportError::Network => (UpdateErrorCode::Network, UpdateMessage::NetworkUnavailable),
        TransportError::Verify => (UpdateErrorCode::Verify, UpdateMessage::VerifyFailed),
        TransportError::Refused(r) => (UpdateErrorCode::Unknown, r.message()),
        TransportError::Cancelled | TransportError::Interrupted | TransportError::Failed => {
            (UpdateErrorCode::Unknown, UpdateMessage::UpdateFailed)
        }
    }
}

/// The update host: the state machine behind the five commands. Register it with
/// [`crate::host::HostServicesBuilder::update`].
pub struct UpdateHost {
    authority: Arc<dyn UpdateAuthority>,
    transport: Arc<dyn UpdateTransport>,
    policy: UpdatePolicy,
    state: Mutex<HostState>,
}

impl UpdateHost {
    pub fn new(
        policy: UpdatePolicy,
        authority: impl UpdateAuthority,
        transport: impl UpdateTransport,
    ) -> Result<Self, ShellError> {
        if policy.max_handles == 0 || policy.handle_ttl.is_zero() {
            return Err(ShellError::Invalid(
                "an update policy needs at least one handle and a non-zero handle lifetime".into(),
            ));
        }
        Ok(Self {
            authority: Arc::new(authority),
            transport: Arc::new(transport),
            policy,
            state: Mutex::new(HostState::default()),
        })
    }

    pub fn policy(&self) -> &UpdatePolicy {
        &self.policy
    }

    fn authorizer<'a>(&'a self, binding: &'a BindingToken) -> RequestAuthorizer<'a> {
        RequestAuthorizer {
            hosts: &self.policy.hosts,
            authority: self.authority.as_ref(),
            binding,
        }
    }

    fn expire(&self, state: &mut HostState, now: Instant) {
        let ttl = self.policy.handle_ttl;
        let phase = state.phase();
        state.handles.retain(|h| {
            let live = matches!(h.stage, Stage::Downloading) && phase == Phase::Downloading;
            live || now.saturating_duration_since(h.created) < ttl
        });
    }

    fn finish(&self, outcome: impl FnOnce(&mut HostState)) {
        let mut state = lock(&self.state);
        state.phase = Some(Phase::Idle);
        outcome(&mut state);
    }

    fn fail(&self, handle_id: Option<&str>, message: UpdateMessage) {
        self.finish(|s| {
            s.failed = true;
            s.last_message = Some(message);
            for h in s
                .handles
                .iter_mut()
                .filter(|h| Some(h.id.as_str()) == handle_id)
            {
                h.stage = Stage::Failed;
            }
        });
    }

    /// Check for an update. Starts a new generation: every earlier handle becomes stale.
    pub fn check(&self) -> Result<UpdateCheckView, UpdateHostError> {
        // A package manager or store owns the files of a managed install: it updates the app, not us.
        if !self.policy.allow_managed_install && managed_install::detect().is_some() {
            return Err(UpdateHostError::new(
                UpdateErrorCode::Unsupported,
                UpdateMessage::Unsupported,
            ));
        }
        {
            let mut state = lock(&self.state);
            state.admit()?;
            state.phase = Some(Phase::Checking);
            state.generation += 1;
            state.failed = false;
            state.last_message = None;
            // Handles of an older generation can never act again; drop their staged bytes.
            state.handles.clear();
        }
        let _guard = PanicEndsPhase {
            host: self,
            handle_id: None,
        };
        let result = self.check_inner();
        match &result {
            Ok(_) => self.finish(|_| {}),
            Err(e) => {
                self.fail(None, e.message);
            }
        }
        result
    }

    fn check_inner(&self) -> Result<UpdateCheckView, UpdateHostError> {
        // The binding is captured once, here, before any request. An update needs a private one;
        // when there is none (no licence, licensing off) the metadata check still runs on the
        // public route so a patch can be found.
        let private = self.authority.begin(UpdateRoute::Private);
        let metadata_binding = match &private {
            Ok(b) => b.clone(),
            Err(_) => self
                .authority
                .begin(UpdateRoute::Public)
                .map_err(|r| UpdateHostError::new(UpdateErrorCode::Unknown, r.message()))?,
        };
        let check = |binding: &BindingToken| self.transport.check(&self.authorizer(binding));
        // (#1132) A valid entitlement below the release's tier must still find public patches: the
        // manifest request refused as tier-ineligible retries on the public route.
        let found = match check(&metadata_binding) {
            Err(TransportError::Refused(UpdateRefusal::TierIneligible)) if private.is_ok() => {
                let public = self
                    .authority
                    .begin(UpdateRoute::Public)
                    .map_err(|r| UpdateHostError::new(UpdateErrorCode::Unknown, r.message()))?;
                check(&public)
            }
            other => other,
        }
        .map_err(|e| {
            let (code, message) = transport_message(e);
            UpdateHostError::new(code, message)
        })?;
        let checked_at = now_epoch_ms();
        let none = |refusal: UpdateRefusal| UpdateCheckView {
            available: false,
            kind: None,
            version: None,
            date: None,
            notes_summary: None,
            tier: None,
            eligible: false,
            refusal,
            handle_id: None,
            checked_at,
            fresh: true,
        };
        let Some(release) = found else {
            return Ok(none(UpdateRefusal::None));
        };
        if release.platform != self.policy.platform {
            // Another platform's release is not an update for this install.
            return Ok(none(UpdateRefusal::None));
        }
        let mut view = UpdateCheckView {
            available: true,
            kind: Some(release.kind),
            version: Some(clip(&release.version)),
            date: release.date.as_deref().map(clip),
            notes_summary: release.notes_summary.as_deref().map(clip),
            tier: release.tier.as_deref().map(clip),
            eligible: false,
            refusal: UpdateRefusal::None,
            handle_id: None,
            checked_at,
            fresh: true,
        };
        let binding = match (release.kind, &private) {
            (UpdateKind::Patch, _) => self
                .authority
                .begin(UpdateRoute::Public)
                .map(|b| self.authority.with_release(&b, &release.release_id)),
            (UpdateKind::Update, Ok(b)) => Ok(self.authority.with_release(b, &release.release_id)),
            (UpdateKind::Update, Err(refusal)) => Err(*refusal),
        };
        let binding = match binding {
            Ok(b) if self.policy.tier_allowed(release.tier.as_deref()) => b,
            Ok(_) => {
                view.refusal = UpdateRefusal::TierIneligible;
                return Ok(view);
            }
            Err(refusal) => {
                view.refusal = refusal;
                return Ok(view);
            }
        };
        let id = random_handle()?;
        let mut state = lock(&self.state);
        let now = Instant::now();
        self.expire(&mut state, now);
        while state.handles.len() >= self.policy.max_handles {
            state.handles.remove(0);
        }
        let generation = state.generation;
        state.handles.push(Entry {
            id: id.clone(),
            generation,
            release,
            binding,
            stage: Stage::Available,
            created: now,
            cancel: Arc::new(AtomicBool::new(false)),
            received: 0,
            total: None,
        });
        view.eligible = true;
        view.handle_id = Some(id);
        Ok(view)
    }

    /// The release status for the configured URL: the closed [`ReleaseStatusView`] or a fixed
    /// error. Unconfigured, or a URL the host policy does not allow, is `unsupported`. It reads
    /// no licence and holds no flow state, so it is not serialised with check or download.
    pub fn release_status(&self) -> Result<ReleaseStatusView, UpdateHostError> {
        let unsupported =
            || UpdateHostError::new(UpdateErrorCode::Unsupported, UpdateMessage::Unsupported);
        let url = self
            .policy
            .release_status_url
            .as_ref()
            .ok_or_else(unsupported)?;
        if !self.policy.hosts.allows(url) {
            return Err(unsupported());
        }
        self.transport.release_status(url).map_err(|e| {
            let (code, message) = transport_message(e);
            UpdateHostError::new(code, message)
        })
    }

    /// The state, read now.
    pub fn status(&self) -> UpdateStatusView {
        let mut state = lock(&self.state);
        self.expire(&mut state, Instant::now());
        if let Some((version, kind)) = &state.installed {
            return UpdateStatusView {
                state: UpdateState::Installed,
                handle_id: None,
                version: Some(clip(version)),
                kind: Some(*kind),
                received: None,
                total: None,
                message: UpdateMessage::RestartRequired,
            };
        }
        let phase = state.phase();
        let current = state
            .handles
            .iter()
            .rev()
            .find(|h| h.generation == state.generation);
        let view_of = |s: UpdateState, e: Option<&Entry>, message| UpdateStatusView {
            state: s,
            handle_id: e.map(|h| h.id.clone()),
            version: e.map(|h| clip(&h.release.version)),
            kind: e.map(|h| h.release.kind),
            received: e
                .filter(|_| s == UpdateState::Downloading)
                .map(|h| h.received),
            total: e
                .filter(|_| s == UpdateState::Downloading)
                .and_then(|h| h.total),
            message,
        };
        let message = state.last_message.unwrap_or(UpdateMessage::None);
        match (phase, current) {
            (Phase::Checking, e) => view_of(UpdateState::Checking, e, message),
            (Phase::Downloading, e) => view_of(UpdateState::Downloading, e, message),
            (Phase::Installing, e) => view_of(UpdateState::Installing, e, message),
            (Phase::Idle, Some(e)) => match e.stage {
                Stage::Available => view_of(UpdateState::Available, Some(e), message),
                Stage::Downloading => view_of(UpdateState::Downloading, Some(e), message),
                Stage::Downloaded { .. } => view_of(UpdateState::Downloaded, Some(e), message),
                Stage::Failed => view_of(UpdateState::Failed, Some(e), message),
            },
            (Phase::Idle, None) if state.failed => view_of(UpdateState::Failed, None, message),
            (Phase::Idle, None) => view_of(UpdateState::Idle, None, UpdateMessage::None),
        }
    }

    /// Whether an install ran to completion on this host (see `rightkit_update_relaunch`).
    pub fn install_completed(&self) -> bool {
        lock(&self.state).installed.is_some()
    }

    /// Tell the host the app is busy (`true`) or idle (`false`) (#1019). While busy an install is
    /// refused as `deferred` and the handle and its staged bytes are kept, so the same handle installs
    /// after the app clears the flag. A check is unaffected.
    pub fn set_busy(&self, busy: bool) {
        lock(&self.state).app_busy = busy;
    }

    /// Cancel the download of `handle_id`. `cancelled: false` when nothing was downloading it.
    pub fn cancel(&self, handle_id: &str) -> CancelResult {
        let state = lock(&self.state);
        let active = state.phase() == Phase::Downloading
            && state
                .handles
                .iter()
                .find(|h| h.id == handle_id && h.generation == state.generation)
                .is_some_and(|h| matches!(h.stage, Stage::Downloading));
        if active {
            if let Some(h) = state.handles.iter().find(|h| h.id == handle_id) {
                h.cancel.store(true, Ordering::Release);
            }
        }
        CancelResult { cancelled: active }
    }

    /// Download the update `handle_id` names. `progress` is called, throttled, on this thread.
    pub fn download(
        &self,
        handle_id: &str,
        progress: &dyn Fn(&UpdateProgress),
    ) -> Result<UpdateDownloadResult, UpdateHostError> {
        let result_for = |state, reason: Option<UpdateRefusal>, message| UpdateDownloadResult {
            handle_id: handle_id.to_owned(),
            state,
            reason,
            message,
        };
        let (release, binding, cancel, generation) = {
            let mut state = lock(&self.state);
            state.admit()?;
            self.expire(&mut state, Instant::now());
            let current = state.generation;
            let Some(entry) = state
                .handles
                .iter_mut()
                .find(|h| h.id == handle_id && h.generation == current)
            else {
                return Ok(result_for(
                    DownloadState::Failed,
                    None,
                    UpdateMessage::UpdateFailed,
                ));
            };
            if !matches!(entry.stage, Stage::Available) {
                return Ok(result_for(
                    DownloadState::Failed,
                    None,
                    UpdateMessage::UpdateFailed,
                ));
            }
            if let Err(refusal) = self.authority.validate(&entry.binding) {
                return Ok(result_for(
                    DownloadState::Refused,
                    Some(refusal),
                    refusal.message(),
                ));
            }
            entry.stage = Stage::Downloading;
            entry.cancel = Arc::new(AtomicBool::new(false));
            let parts = (
                entry.release.clone(),
                entry.binding.clone(),
                Arc::clone(&entry.cancel),
                entry.generation,
            );
            state.phase = Some(Phase::Downloading);
            parts
        };

        let _guard = PanicEndsPhase {
            host: self,
            handle_id: Some(handle_id),
        };
        let mut throttle = ProgressThrottle::new(PROGRESS_MIN_INTERVAL);
        let mut on_progress = |received: u64, total: Option<u64>| -> bool {
            if cancel.load(Ordering::Acquire) {
                return false;
            }
            {
                let mut state = lock(&self.state);
                if let Some(e) = state.handles.iter_mut().find(|h| h.id == handle_id) {
                    e.received = total.map_or(received, |t| received.min(t));
                    e.total = total;
                }
            }
            if throttle.admit(Instant::now(), received, total) {
                progress(&UpdateProgress::new(handle_id, received, total));
            }
            true
        };
        let outcome =
            self.transport
                .download(&release, &self.authorizer(&binding), &mut on_progress);
        // The licence may have changed while the bytes came down: check again before the result
        // counts, whatever the transport saw.
        let revalidated = self.authority.validate(&binding);
        let mut state = lock(&self.state);
        state.phase = Some(Phase::Idle);
        let Some(entry) = state
            .handles
            .iter_mut()
            .find(|h| h.id == handle_id && h.generation == generation)
        else {
            // A newer check cleared the table while this ran.
            return Ok(result_for(
                DownloadState::Failed,
                None,
                UpdateMessage::UpdateFailed,
            ));
        };
        match outcome {
            Ok(staged) => match revalidated {
                Ok(()) => {
                    let identity = staged.identity.clone();
                    entry.stage = Stage::Downloaded {
                        staged: Some(staged),
                        identity,
                    };
                    state.last_message = None;
                    Ok(result_for(
                        DownloadState::Downloaded,
                        None,
                        UpdateMessage::None,
                    ))
                }
                Err(refusal) => {
                    // The bytes are dropped with the staged artifact.
                    entry.stage = Stage::Failed;
                    state.last_message = Some(refusal.message());
                    Ok(result_for(
                        DownloadState::Refused,
                        Some(refusal),
                        refusal.message(),
                    ))
                }
            },
            Err(TransportError::Cancelled) => {
                entry.stage = Stage::Available;
                Ok(result_for(
                    DownloadState::Cancelled,
                    None,
                    UpdateMessage::None,
                ))
            }
            Err(TransportError::Refused(refusal)) => {
                entry.stage = Stage::Failed;
                state.last_message = Some(refusal.message());
                Ok(result_for(
                    DownloadState::Refused,
                    Some(refusal),
                    refusal.message(),
                ))
            }
            Err(other) => {
                let (_, message) = transport_message(other);
                entry.stage = Stage::Failed;
                state.last_message = Some(message);
                Ok(result_for(DownloadState::Failed, None, message))
            }
        }
    }

    /// Install the downloaded update `handle_id` names. Admission rechecks the licence binding and
    /// the staged identity; a handle installs at most once.
    pub fn install(&self, handle_id: &str) -> Result<UpdateInstallResult, UpdateHostError> {
        let refused = |reason: InstallReason, message| UpdateInstallResult {
            state: InstallState::Refused,
            reason: Some(reason),
            message,
        };
        // Phase 1, under the lock: find the handle and take its staged bytes. The slow checks
        // below run without the lock, so `status` stays answerable.
        let (staged, recorded, binding, generation, release) = {
            let mut state = lock(&self.state);
            state.admit()?;
            self.expire(&mut state, Instant::now());
            if state.consumed.iter().any(|c| c == handle_id) {
                return Ok(refused(
                    InstallReason::Consumed,
                    UpdateMessage::UpdateRefused,
                ));
            }
            if state.app_busy {
                return Ok(refused(InstallReason::Deferred, UpdateMessage::Deferred));
            }
            let current = state.generation;
            let Some(entry) = state
                .handles
                .iter_mut()
                .find(|h| h.id == handle_id && h.generation == current)
            else {
                return Ok(refused(InstallReason::Stale, UpdateMessage::UpdateRefused));
            };
            if entry.release.platform != self.policy.platform
                || !self.policy.tier_allowed(entry.release.tier.as_deref())
            {
                return Ok(refused(InstallReason::Stale, UpdateMessage::UpdateRefused));
            }
            let binding = entry.binding.clone();
            let release = (entry.release.version.clone(), entry.release.kind);
            let (staged, recorded) = match &mut entry.stage {
                Stage::Downloaded { staged, identity } => (staged.take(), identity.clone()),
                _ => return Ok(refused(InstallReason::Stale, UpdateMessage::UpdateRefused)),
            };
            let Some(staged) = staged else {
                return Ok(refused(InstallReason::Stale, UpdateMessage::UpdateRefused));
            };
            state.phase = Some(Phase::Installing);
            (staged, recorded, binding, current, release)
        };
        let _guard = PanicEndsPhase {
            host: self,
            handle_id: Some(handle_id),
        };

        // Phase 2, no lock: the licence the update began with must still hold, right now, and the
        // staged bytes must still be the ones that were downloaded.
        let licence = self.authority.validate(&binding);
        let identity = match licence {
            Ok(()) => Some(self.transport.staged_identity(&staged)),
            Err(_) => None,
        };

        // Phase 3, under the lock: put the bytes back on a refusal, or spend the handle.
        let restore = |state: &mut HostState, staged: StagedArtifact, keep: bool| {
            if let Some(entry) = state
                .handles
                .iter_mut()
                .find(|h| h.id == handle_id && h.generation == generation)
            {
                entry.stage = if keep {
                    Stage::Downloaded {
                        identity: recorded.clone(),
                        staged: Some(staged),
                    }
                } else {
                    Stage::Failed
                };
            }
        };
        if let Err(refusal) = licence {
            let mut state = lock(&self.state);
            state.phase = Some(Phase::Idle);
            restore(&mut state, staged, true);
            return Ok(refused(refusal.into(), refusal.message()));
        }
        if identity.as_ref().and_then(|r| r.as_ref().ok()) != Some(&recorded) {
            let mut state = lock(&self.state);
            state.phase = Some(Phase::Idle);
            restore(&mut state, staged, false);
            return Ok(refused(InstallReason::Stale, UpdateMessage::VerifyFailed));
        }
        {
            // Past this point the handle is spent, whatever the installer does.
            let mut state = lock(&self.state);
            state.consumed.push_back(handle_id.to_owned());
            while state.consumed.len() > MAX_TOMBSTONES {
                state.consumed.pop_front();
            }
        }
        match self.transport.install(staged) {
            // The new version is in place. The app usually restarts now; while it keeps running,
            // every answer says that a restart is required.
            Ok(()) => {
                self.finish(|s| s.installed = Some(release));
                Ok(UpdateInstallResult {
                    state: InstallState::Installing,
                    reason: None,
                    message: UpdateMessage::None,
                })
            }
            Err(e) => {
                let (_, message) = transport_message(e);
                self.fail(Some(handle_id), message);
                Ok(UpdateInstallResult {
                    state: InstallState::Failed,
                    reason: None,
                    message,
                })
            }
        }
    }
}

/// The licensed Right Suite update host for `app_key`. The app's `plugins.updater.pubkey` must be
/// the suite contract's key.
#[cfg(feature = "update-license")]
pub fn right_suite_licensed_host(
    app: &tauri::AppHandle<Wry>,
    client: &rightkit_license::LicenseClient,
    app_key: &str,
    check_timeout: Duration,
    download_timeout: Duration,
    requirement: rightkit_license::LicenseRequirement,
) -> Result<UpdateHost, String> {
    let config = suite_transport_config(
        app.config().plugins.0.get("updater"),
        app_key,
        check_timeout,
        download_timeout,
    )?;
    let transport = TauriUpdateTransport::new(app.clone(), config)
        .map_err(|error| format!("update transport is invalid: {error:?}"))?
        .with_suite_keys();
    let auth = rightkit_license::UpdateAuthConfig::right_suite(app_key)
        .map(|config| config.with_requirement(requirement))
        .map_err(|error| format!("update authorization is not configured: {error}"))?;
    let authority = LicenseAuthority::new(rightkit_license::UpdateAuthProvider::new(client, auth));
    let policy = right_suite_update_policy(app_key)?;
    UpdateHost::new(policy, authority, transport)
        .map_err(|error| format!("update host is invalid: {error:?}"))
}

/// The licensed host's policy: the suite hosts and the contract's release-status URL
/// ([`UpdatePolicy::right_suite`]). Without the URL `release_status` answers `unsupported`.
#[cfg(feature = "update-license")]
fn right_suite_update_policy(app_key: &str) -> Result<UpdatePolicy, String> {
    UpdatePolicy::right_suite(app_key)
        .map_err(|error| format!("update host policy is invalid: {error:?}"))
}

#[cfg(feature = "update-license")]
fn suite_transport_config(
    section: Option<&serde_json::Value>,
    app_key: &str,
    check_timeout: Duration,
    download_timeout: Duration,
) -> Result<TauriUpdateConfig, String> {
    let section = section.ok_or("tauri.conf.json has no plugins.updater section")?;
    let public_key = section
        .get("pubkey")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .ok_or("plugins.updater.pubkey is missing")?;
    let config = TauriUpdateConfig::suite_timeouts(app_key, check_timeout, download_timeout)
        .map_err(|error| format!("update transport configuration is invalid: {error:?}"))?;
    if config.public_key.trim() != public_key {
        return Err("plugins.updater.pubkey differs from the Right Suite contract's key".into());
    }
    Ok(config)
}

// ---- licence adapter -------------------------------------------------------------------------

/// [`UpdateAuthority`] over `rightkit-license`'s `UpdateAuthProvider` (feature `update-license`).
#[cfg(feature = "update-license")]
pub struct LicenseAuthority {
    provider: rightkit_license::UpdateAuthProvider,
    refresh_before_private: bool,
}

#[cfg(feature = "update-license")]
impl LicenseAuthority {
    pub fn new(provider: rightkit_license::UpdateAuthProvider) -> Self {
        Self {
            provider,
            refresh_before_private: false,
        }
    }

    /// Re-validate the licence with the server before each private (paid) binding is captured.
    /// Off by default: a binding is captured on every update check of a licensed app, so this
    /// adds one licence request per check and, offline, waits for that request to time out before
    /// the check continues. An app that only wants a fresh entitlement at install time calls
    /// `UpdateAuthProvider::refresh_best_effort` itself there instead.
    pub fn with_refresh_before_private(mut self, on: bool) -> Self {
        self.refresh_before_private = on;
        self
    }
}

#[cfg(feature = "update-license")]
fn license_refusal(error: rightkit_license::UpdateAuthError) -> UpdateRefusal {
    UpdateRefusal::from_wire(error.refusal())
}

#[cfg(feature = "update-license")]
impl UpdateAuthority for LicenseAuthority {
    fn begin(&self, route: UpdateRoute) -> Result<BindingToken, UpdateRefusal> {
        let (revision, route) = match route {
            UpdateRoute::Public => (
                rightkit_license::LicenseRevision::none(),
                rightkit_license::UpdateRoute::Public,
            ),
            UpdateRoute::Private => {
                // When the host asked for it, the licence is re-validated first. This is the one
                // point the revision is captured (a refresh after it would stale the binding). A
                // failed refresh keeps the stored token and never blocks.
                if self.refresh_before_private {
                    self.provider.refresh_best_effort();
                }
                (
                    self.provider.revision().map_err(license_refusal)?,
                    rightkit_license::UpdateRoute::Private,
                )
            }
        };
        Ok(BindingToken::new(rightkit_license::UpdateBinding {
            revision,
            route,
            release_id: String::new(),
            staged: None,
        }))
    }

    fn with_release(&self, binding: &BindingToken, release_id: &str) -> BindingToken {
        match binding.downcast_ref::<rightkit_license::UpdateBinding>() {
            Some(b) => {
                let mut next = b.clone();
                next.release_id = release_id.to_owned();
                BindingToken::new(next)
            }
            None => binding.clone(),
        }
    }

    fn validate(&self, binding: &BindingToken) -> Result<(), UpdateRefusal> {
        let b = binding
            .downcast_ref::<rightkit_license::UpdateBinding>()
            .ok_or(UpdateRefusal::NotLicensed)?;
        self.provider.validate(b).map_err(license_refusal)
    }

    fn authorize(
        &self,
        binding: &BindingToken,
        url: &Url,
    ) -> Result<RequestHeaders, UpdateRefusal> {
        let b = binding
            .downcast_ref::<rightkit_license::UpdateBinding>()
            .ok_or(UpdateRefusal::NotLicensed)?;
        // The licence crate takes the `url` crate's type; this one is the same type re-exported
        // by Tauri, parsed again so a mismatched `url` major cannot break the build.
        let url = url_for_license(url)?;
        let headers = self.provider.authorize(b, &url).map_err(license_refusal)?;
        let mut entries = Vec::new();
        headers
            .each(|name, value| entries.push((name.to_owned(), value.to_owned())))
            .map_err(license_refusal)?;
        Ok(RequestHeaders::new(entries))
    }
}

#[cfg(feature = "update-license")]
fn url_for_license(url: &Url) -> Result<url::Url, UpdateRefusal> {
    url::Url::parse(url.as_str()).map_err(|_| UpdateRefusal::NotLicensed)
}

// ---- commands --------------------------------------------------------------------------------

/// The update host `facts` may use for `action`; the first call of every update command.
pub fn update_host_for(
    host: &HostServices,
    action: &str,
    facts: &CallerFacts<'_>,
) -> Result<Arc<UpdateHost>, HostError> {
    host.service_for::<UpdateHost>(ServiceId::UPDATE, action, facts)
}

fn update_host(webview: &Webview<Wry>, action: &str) -> Result<Arc<UpdateHost>, UpdateHostError> {
    let app = webview.app_handle();
    let services = host::managed(app)?;
    let owned = caller_gate::gather(webview)?;
    Ok(update_host_for(&services, action, &owned.facts())?)
}

async fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, UpdateHostError> + Send + 'static,
) -> Result<T, UpdateHostError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| UpdateHostError::new(UpdateErrorCode::Unknown, UpdateMessage::Unknown))?
}

/// Check for an update.
#[tauri::command]
pub async fn rightkit_update_check(
    webview: Webview<Wry>,
) -> Result<UpdateCheckView, UpdateHostError> {
    let host = update_host(&webview, "check")?;
    off_thread(move || host.check()).await
}

/// The state of the update flow, read now.
#[tauri::command]
pub async fn rightkit_update_status(
    webview: Webview<Wry>,
) -> Result<UpdateStatusView, UpdateHostError> {
    let host = update_host(&webview, "status")?;
    Ok(host.status())
}

/// The release status (`ReleaseStatus` of `@rightkit/app-update`), read natively.
#[tauri::command]
pub async fn rightkit_update_release_status(
    webview: Webview<Wry>,
) -> Result<ReleaseStatusView, UpdateHostError> {
    let host = update_host(&webview, "release_status")?;
    off_thread(move || host.release_status()).await
}

/// Download the update `handle_id` names. Progress goes to the invoking window only.
#[tauri::command]
pub async fn rightkit_update_download(
    webview: Webview<Wry>,
    handle_id: String,
) -> Result<UpdateDownloadResult, UpdateHostError> {
    use tauri::Emitter;
    let host = update_host(&webview, "download")?;
    let app = webview.app_handle().clone();
    let label = webview.label().to_owned();
    off_thread(move || {
        host.download(&handle_id, &|p| {
            let Some(webview) = app.get_webview(&label) else {
                return;
            };
            if host::authorize(&webview, ServiceId::UPDATE, "download").is_err() {
                return;
            }
            let _ = app.emit_to(label.clone(), EVENT_UPDATE_PROGRESS, p.clone());
        })
    })
    .await
}

/// Install the downloaded update `handle_id` names.
#[tauri::command]
pub async fn rightkit_update_install(
    webview: Webview<Wry>,
    handle_id: String,
) -> Result<UpdateInstallResult, UpdateHostError> {
    let host = update_host(&webview, "install")?;
    off_thread(move || host.install(&handle_id)).await
}

/// Cancel the running download of `handle_id`.
#[tauri::command]
pub async fn rightkit_update_cancel(
    webview: Webview<Wry>,
    handle_id: String,
) -> Result<CancelResult, UpdateHostError> {
    let host = update_host(&webview, "cancel")?;
    Ok(host.cancel(&handle_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use serde_json::{json, Value};
    use tauri::Url;

    use crate::caller_gate::CallerFacts;
    use crate::host::{HostError, HostServices, ServiceTrust};
    use crate::NavPolicy;

    const SECRET: &str = "SENTINEL_BEARER_TOKEN";
    const ARTIFACT: &str = "https://dl.example.com/downloads/app/2.0.0/app-secret-path.zip";
    const EVIL: &str = "https://evil.example.net/steal";

    // ---- fakes -----------------------------------------------------------------------------------

    struct World {
        licensed: AtomicBool,
        revision: AtomicU64,
        authorize_calls: AtomicUsize,
        authorized_urls: Mutex<Vec<String>>,
    }

    impl World {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                licensed: AtomicBool::new(true),
                revision: AtomicU64::new(1),
                authorize_calls: AtomicUsize::new(0),
                authorized_urls: Mutex::new(Vec::new()),
            })
        }
    }

    struct FakeBinding {
        revision: u64,
        route: UpdateRoute,
    }

    struct FakeAuthority(Arc<World>);

    impl FakeAuthority {
        fn check(&self, b: &FakeBinding) -> Result<(), UpdateRefusal> {
            if b.route == UpdateRoute::Public {
                return Ok(());
            }
            if !self.0.licensed.load(Ordering::SeqCst) {
                return Err(UpdateRefusal::Revoked);
            }
            if b.revision != self.0.revision.load(Ordering::SeqCst) {
                return Err(UpdateRefusal::NotLicensed);
            }
            Ok(())
        }
    }

    impl UpdateAuthority for FakeAuthority {
        fn begin(&self, route: UpdateRoute) -> Result<BindingToken, UpdateRefusal> {
            if route == UpdateRoute::Private && !self.0.licensed.load(Ordering::SeqCst) {
                return Err(UpdateRefusal::NotLicensed);
            }
            Ok(BindingToken::new(FakeBinding {
                revision: self.0.revision.load(Ordering::SeqCst),
                route,
            }))
        }

        fn with_release(&self, binding: &BindingToken, _release_id: &str) -> BindingToken {
            let b = binding.downcast_ref::<FakeBinding>().unwrap();
            BindingToken::new(FakeBinding {
                revision: b.revision,
                route: b.route,
            })
        }

        fn validate(&self, binding: &BindingToken) -> Result<(), UpdateRefusal> {
            self.check(binding.downcast_ref::<FakeBinding>().unwrap())
        }

        fn authorize(
            &self,
            binding: &BindingToken,
            url: &Url,
        ) -> Result<RequestHeaders, UpdateRefusal> {
            let b = binding.downcast_ref::<FakeBinding>().unwrap();
            self.0.authorize_calls.fetch_add(1, Ordering::SeqCst);
            self.0.authorized_urls.lock().unwrap().push(url.to_string());
            self.check(b)?;
            Ok(match b.route {
                UpdateRoute::Public => RequestHeaders::none(),
                UpdateRoute::Private => RequestHeaders::new(vec![(
                    "Authorization".to_owned(),
                    format!("Bearer {SECRET}"),
                )]),
            })
        }
    }

    type Hook = Box<dyn Fn() + Send + Sync>;

    struct FakeTransport {
        release: Mutex<Option<ReleaseInfo>>,
        staged: Mutex<StagedIdentity>,
        install_result: Mutex<Result<(), TransportError>>,
        chunks: usize,
        follow_redirect: AtomicBool,
        redirect_refused: AtomicBool,
        /// Runs after the first chunk, on the download thread.
        mid_download: Mutex<Option<Hook>>,
        installed: AtomicUsize,
    }

    fn release(kind: UpdateKind, platform: &str, tier: Option<&str>) -> ReleaseInfo {
        ReleaseInfo {
            release_id: "2.0.0".into(),
            version: "2.0.0".into(),
            kind,
            date: Some("2026-10-20T00:00:00Z".into()),
            notes_summary: Some("Fixes".into()),
            tier: tier.map(str::to_owned),
            platform: platform.to_owned(),
            artifact_url: Url::parse(ARTIFACT).unwrap(),
        }
    }

    fn identity(sha: &str) -> StagedIdentity {
        StagedIdentity {
            sha256: sha.into(),
            length: 400,
        }
    }

    impl FakeTransport {
        fn new(release: Option<ReleaseInfo>) -> Arc<Self> {
            Arc::new(Self {
                release: Mutex::new(release),
                staged: Mutex::new(identity("aa")),
                install_result: Mutex::new(Ok(())),
                chunks: 4,
                follow_redirect: AtomicBool::new(false),
                redirect_refused: AtomicBool::new(false),
                mid_download: Mutex::new(None),
                installed: AtomicUsize::new(0),
            })
        }
    }

    struct Shared(Arc<FakeTransport>);

    impl UpdateTransport for Shared {
        fn check(
            &self,
            auth: &RequestAuthorizer<'_>,
        ) -> Result<Option<ReleaseInfo>, TransportError> {
            auth.authorize(&Url::parse("https://updates.example.com/latest.json").unwrap())
                .map_err(TransportError::Refused)?;
            Ok(self.0.release.lock().unwrap().clone())
        }

        fn download(
            &self,
            release: &ReleaseInfo,
            auth: &RequestAuthorizer<'_>,
            progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
        ) -> Result<StagedArtifact, TransportError> {
            auth.authorize(&release.artifact_url)
                .map_err(TransportError::Refused)?;
            if self.0.follow_redirect.load(Ordering::SeqCst) {
                // A redirect hop to a host that is not on the compiled allowlist.
                let hop = auth.authorize(&Url::parse(EVIL).unwrap());
                self.0
                    .redirect_refused
                    .store(hop.is_err(), Ordering::SeqCst);
            }
            let total = self.0.chunks as u64 * 100;
            for i in 1..=self.0.chunks as u64 {
                if !progress(i * 100, Some(total)) {
                    return Err(TransportError::Cancelled);
                }
                if i == 1 {
                    if let Some(hook) = self.0.mid_download.lock().unwrap().as_ref() {
                        hook();
                    }
                    // The next ranged request is authorized again, like a real transfer.
                    auth.authorize(&release.artifact_url)
                        .map_err(TransportError::Refused)?;
                }
            }
            Ok(StagedArtifact {
                identity: self.0.staged.lock().unwrap().clone(),
                token: Box::new(()),
            })
        }

        fn staged_identity(
            &self,
            _staged: &StagedArtifact,
        ) -> Result<StagedIdentity, TransportError> {
            Ok(self.0.staged.lock().unwrap().clone())
        }

        fn install(&self, _staged: StagedArtifact) -> Result<(), TransportError> {
            self.0.installed.fetch_add(1, Ordering::SeqCst);
            *self.0.install_result.lock().unwrap()
        }
    }

    struct Rig {
        host: Arc<UpdateHost>,
        world: Arc<World>,
        transport: Arc<FakeTransport>,
    }

    fn hosts() -> UpdateHostPolicy {
        UpdateHostPolicy::new(["updates.example.com"], ["dl.example.com"]).unwrap()
    }

    fn rig_with(policy: UpdatePolicy, release: Option<ReleaseInfo>) -> Rig {
        let world = World::new();
        let transport = FakeTransport::new(release);
        let host = UpdateHost::new(
            policy,
            FakeAuthority(Arc::clone(&world)),
            Shared(Arc::clone(&transport)),
        )
        .unwrap();
        Rig {
            host: Arc::new(host),
            world,
            transport,
        }
    }

    fn rig(kind: UpdateKind) -> Rig {
        rig_with(
            UpdatePolicy::new(hosts()),
            Some(release(kind, &current_platform(), Some("pro"))),
        )
    }

    fn no_progress() -> impl Fn(&UpdateProgress) {
        |_| {}
    }

    fn json_of<T: serde::Serialize>(v: &T) -> Value {
        serde_json::to_value(v).unwrap()
    }

    /// check, then download; returns the handle.
    fn downloaded(rig: &Rig) -> String {
        let view = rig.host.check().unwrap();
        let id = view.handle_id.expect("an eligible release has a handle");
        let result = rig.host.download(&id, &no_progress()).unwrap();
        assert_eq!(result.state, DownloadState::Downloaded, "{result:?}");
        id
    }

    // ---- the shape of what the renderer gets ------------------------------------------------------

    #[test]
    fn an_eligible_check_answers_exactly_the_closed_view() {
        let r = rig(UpdateKind::Update);
        let view = r.host.check().unwrap();
        let v = json_of(&view);
        let mut keys: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "available",
                "checkedAt",
                "date",
                "eligible",
                "fresh",
                "handleId",
                "kind",
                "notesSummary",
                "refusal",
                "tier",
                "version"
            ]
        );
        assert_eq!(v["available"], true);
        assert_eq!(v["eligible"], true);
        assert_eq!(v["kind"], "update");
        assert_eq!(v["refusal"], "none");
        assert_eq!(v["fresh"], true);
        assert!(v["checkedAt"].as_u64().is_some());
        let handle = v["handleId"].as_str().unwrap();
        assert_eq!(handle.len(), 32);
        assert!(handle.chars().all(|c| c.is_ascii_hexdigit()), "{handle}");
    }

    #[test]
    fn nothing_the_renderer_receives_carries_a_url_a_header_or_a_token() {
        let r = rig(UpdateKind::Update);
        r.transport.follow_redirect.store(true, Ordering::SeqCst);
        let mut seen = Vec::new();
        let view = r.host.check().unwrap();
        seen.push(json_of(&view));
        let id = view.handle_id.clone().unwrap();
        seen.push(json_of(&r.host.status()));
        let progress = Mutex::new(Vec::new());
        let result = r
            .host
            .download(&id, &|p| progress.lock().unwrap().push(json_of(p)))
            .unwrap();
        seen.push(json_of(&result));
        seen.extend(progress.into_inner().unwrap());
        seen.push(json_of(&r.host.status()));
        seen.push(json_of(&r.host.install(&id).unwrap()));
        seen.push(json_of(&r.host.cancel(&id)));
        seen.push(json_of(&r.host.status()));
        // Errors too: a refused caller and a transport failure.
        seen.push(json_of(&UpdateHostError::from(HostError::new(
            "permission_denied",
            "forbidden: the caller is a content webview /secret/path",
        ))));
        let wire = serde_json::to_string(&seen).unwrap();
        for needle in [
            SECRET,
            "Bearer",
            "dl.example.com",
            "updates.example.com",
            "evil.example.net",
            "secret-path",
            "https://",
            "Authorization",
        ] {
            assert!(
                !wire.contains(needle),
                "the renderer saw {needle:?}: {wire}"
            );
        }
        // The authority did hand the transport a secret: it just never reached an answer.
        assert!(r.world.authorize_calls.load(Ordering::SeqCst) >= 2);
    }

    #[test]
    fn errors_are_codes_from_a_fixed_vocabulary() {
        let forbidden = UpdateHostError::from(HostError::new("permission_denied", "x /secret"));
        assert_eq!(
            json_of(&forbidden),
            json!({"code": "forbidden", "message": "forbidden"})
        );
        let unsupported = UpdateHostError::from(HostError::unsupported("no instance"));
        assert_eq!(unsupported.code, UpdateErrorCode::Unsupported);
        assert_eq!(
            UpdateHostError::from(HostError::other("anything")).message,
            UpdateMessage::Unknown
        );
    }

    // ---- eligibility: platform, tier, licence ----------------------------------------------------

    #[test]
    fn a_release_for_another_platform_is_not_offered() {
        let r = rig_with(
            UpdatePolicy::new(hosts()),
            Some(release(UpdateKind::Update, "plan9-mips", Some("pro"))),
        );
        let view = r.host.check().unwrap();
        assert!(!view.available && !view.eligible && view.handle_id.is_none());
        assert_eq!(view.refusal, UpdateRefusal::None);
        assert_eq!(r.host.status().state, UpdateState::Idle);
    }

    #[test]
    fn a_tier_the_app_does_not_allow_is_offered_but_not_eligible() {
        let r = rig_with(
            UpdatePolicy::new(hosts()).allowed_tiers(["pro"]),
            Some(release(
                UpdateKind::Update,
                &current_platform(),
                Some("free"),
            )),
        );
        let view = r.host.check().unwrap();
        assert!(view.available && !view.eligible);
        assert_eq!(view.refusal, UpdateRefusal::TierIneligible);
        assert!(view.handle_id.is_none());
        // A release with no tier at all is not in an allow-list either.
        let r = rig_with(
            UpdatePolicy::new(hosts()).allowed_tiers(["pro"]),
            Some(release(UpdateKind::Update, &current_platform(), None)),
        );
        assert_eq!(
            r.host.check().unwrap().refusal,
            UpdateRefusal::TierIneligible
        );
        // The allowed tier is eligible.
        let r = rig_with(
            UpdatePolicy::new(hosts()).allowed_tiers(["pro"]),
            Some(release(
                UpdateKind::Update,
                &current_platform(),
                Some("pro"),
            )),
        );
        assert!(r.host.check().unwrap().eligible);
    }

    #[test]
    fn an_update_needs_a_licence_but_a_patch_does_not() {
        let r = rig(UpdateKind::Update);
        r.world.licensed.store(false, Ordering::SeqCst);
        let view = r.host.check().unwrap();
        assert!(view.available && !view.eligible);
        assert_eq!(view.refusal, UpdateRefusal::NotLicensed);
        assert!(view.handle_id.is_none(), "no handle for a refused update");

        let r = rig(UpdateKind::Patch);
        r.world.licensed.store(false, Ordering::SeqCst);
        let view = r.host.check().unwrap();
        assert!(view.eligible && view.handle_id.is_some());
        assert_eq!(view.kind, Some(UpdateKind::Patch));
        let id = view.handle_id.unwrap();
        assert_eq!(
            r.host.download(&id, &no_progress()).unwrap().state,
            DownloadState::Downloaded
        );
        assert_eq!(r.host.install(&id).unwrap().state, InstallState::Installing);
    }

    #[test]
    fn no_release_is_not_available_and_not_an_error() {
        let r = rig_with(UpdatePolicy::new(hosts()), None);
        let view = r.host.check().unwrap();
        assert!(!view.available && view.refusal == UpdateRefusal::None);
    }

    // ---- download, progress, cancel --------------------------------------------------------------

    #[test]
    fn progress_is_bounded_ordered_and_ends_at_the_total() {
        let r = rig(UpdateKind::Update);
        let id = r.host.check().unwrap().handle_id.unwrap();
        let events = Mutex::new(Vec::<UpdateProgress>::new());
        let result = r
            .host
            .download(&id, &|p| events.lock().unwrap().push(p.clone()))
            .unwrap();
        assert_eq!(result.state, DownloadState::Downloaded);
        let events = events.into_inner().unwrap();
        // Four instant chunks: the throttle admits the first and the last, not every one.
        assert!((2..=4).contains(&events.len()), "{events:?}");
        assert!(events.windows(2).all(|w| w[0].received <= w[1].received));
        assert!(events
            .iter()
            .all(|e| e.handle_id == id && e.received <= e.total.unwrap()));
        assert_eq!(events.last().unwrap().received, 400);
        assert_eq!(r.host.status().state, UpdateState::Downloaded);
    }

    #[test]
    fn the_throttle_is_time_bounded_never_regresses_and_always_sends_the_last() {
        let mut t = ProgressThrottle::new(Duration::from_millis(100));
        let t0 = std::time::Instant::now();
        assert!(t.admit(t0, 10, Some(1000)), "the first reading goes");
        assert!(!t.admit(t0 + Duration::from_millis(10), 20, Some(1000)));
        assert!(t.admit(t0 + Duration::from_millis(150), 300, Some(1000)));
        assert!(
            !t.admit(t0 + Duration::from_millis(400), 100, Some(1000)),
            "never backwards"
        );
        assert!(
            t.admit(t0 + Duration::from_millis(401), 1000, Some(1000)),
            "the last reading always goes"
        );
        // Unknown totals are throttled by time alone.
        let mut u = ProgressThrottle::new(Duration::from_millis(100));
        assert!(u.admit(t0, 1, None));
        assert!(!u.admit(t0 + Duration::from_millis(1), 2, None));
        // The payload clamps received to the total.
        assert_eq!(UpdateProgress::new("h", 900, Some(500)).received, 500);
    }

    #[test]
    fn a_download_can_be_cancelled_and_started_again() {
        let r = rig(UpdateKind::Update);
        let id = r.host.check().unwrap().handle_id.unwrap();
        let hook_host = Arc::clone(&r.host);
        let hook_id = id.clone();
        let seen = Arc::new(Mutex::new(None::<CancelResult>));
        let sink = Arc::clone(&seen);
        *r.transport.mid_download.lock().unwrap() = Some(Box::new(move || {
            *sink.lock().unwrap() = Some(hook_host.cancel(&hook_id));
        }));
        let result = r.host.download(&id, &no_progress()).unwrap();
        assert_eq!(result.state, DownloadState::Cancelled);
        assert_eq!(
            *seen.lock().unwrap(),
            Some(CancelResult { cancelled: true })
        );
        assert_eq!(
            r.host.status().state,
            UpdateState::Available,
            "cancelled is not failed"
        );
        // Nothing is downloading now, so a cancel is a no-op.
        assert!(!r.host.cancel(&id).cancelled);
        // And the same handle downloads again.
        *r.transport.mid_download.lock().unwrap() = None;
        assert_eq!(
            r.host.download(&id, &no_progress()).unwrap().state,
            DownloadState::Downloaded
        );
    }

    #[test]
    fn the_flow_is_serialised_a_second_operation_is_busy() {
        let r = rig(UpdateKind::Update);
        let id = r.host.check().unwrap().handle_id.unwrap();
        let busy = Arc::new(Mutex::new(Vec::<UpdateErrorCode>::new()));
        let (host, sink, hid) = (Arc::clone(&r.host), Arc::clone(&busy), id.clone());
        *r.transport.mid_download.lock().unwrap() = Some(Box::new(move || {
            let mut codes = sink.lock().unwrap();
            codes.push(host.check().unwrap_err().code);
            codes.push(host.download(&hid, &|_| {}).unwrap_err().code);
            codes.push(host.install(&hid).unwrap_err().code);
            // Status stays answerable and says what is happening.
            assert_eq!(host.status().state, UpdateState::Downloading);
        }));
        r.host.download(&id, &no_progress()).unwrap();
        assert_eq!(*busy.lock().unwrap(), [UpdateErrorCode::Busy; 3]);
    }

    // ---- the licence binding ---------------------------------------------------------------------

    #[test]
    fn a_deactivation_during_the_download_refuses_it_and_the_bytes_are_not_kept() {
        let r = rig(UpdateKind::Update);
        let id = r.host.check().unwrap().handle_id.unwrap();
        let world = Arc::clone(&r.world);
        *r.transport.mid_download.lock().unwrap() = Some(Box::new(move || {
            world.licensed.store(false, Ordering::SeqCst);
        }));
        let result = r.host.download(&id, &no_progress()).unwrap();
        assert_eq!(result.state, DownloadState::Refused);
        assert_eq!(result.reason, Some(UpdateRefusal::Revoked));
        assert_eq!(result.message, UpdateMessage::Revoked);
        assert_eq!(r.host.status().state, UpdateState::Failed);
        let install = r.host.install(&id).unwrap();
        assert_eq!(install.state, InstallState::Refused);
        assert_eq!(install.reason, Some(InstallReason::Stale));
        assert_eq!(r.transport.installed.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_licence_lost_after_the_last_byte_still_refuses_the_download() {
        // The transport finished without another request, so only the end-of-download check sees it.
        let r = rig(UpdateKind::Update);
        let id = r.host.check().unwrap().handle_id.unwrap();
        let world = Arc::clone(&r.world);
        // Flip the licence from the progress callback of the LAST chunk: the transport makes no
        // request after it, so only the end-of-download check can notice.
        let result = r
            .host
            .download(&id, &move |p| {
                if p.received == p.total.unwrap() {
                    world.licensed.store(false, Ordering::SeqCst);
                }
            })
            .unwrap();
        assert_eq!(result.state, DownloadState::Refused, "{result:?}");
        assert_eq!(result.reason, Some(UpdateRefusal::Revoked));
    }

    #[test]
    fn a_changed_licence_revision_at_install_refuses_it_and_a_restored_one_installs() {
        let r = rig(UpdateKind::Update);
        let id = downloaded(&r);
        // Deactivated, then re-activated under a NEW revision: the update began with the old one.
        r.world.licensed.store(false, Ordering::SeqCst);
        let refused = r.host.install(&id).unwrap();
        assert_eq!(refused.state, InstallState::Refused);
        assert_eq!(refused.reason, Some(InstallReason::Revoked));
        r.world.licensed.store(true, Ordering::SeqCst);
        r.world.revision.fetch_add(1, Ordering::SeqCst);
        let refused = r.host.install(&id).unwrap();
        assert_eq!(refused.reason, Some(InstallReason::NotLicensed));
        assert_eq!(r.transport.installed.load(Ordering::SeqCst), 0);
        // Back to the revision the update began with: the staged bytes were kept, and it installs.
        r.world.revision.fetch_sub(1, Ordering::SeqCst);
        let ok = r.host.install(&id).unwrap();
        assert_eq!(ok.state, InstallState::Installing, "{ok:?}");
        assert_eq!(r.transport.installed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_licence_that_changes_before_the_download_starts_refuses_it() {
        let r = rig(UpdateKind::Update);
        let id = r.host.check().unwrap().handle_id.unwrap();
        r.world.revision.fetch_add(1, Ordering::SeqCst);
        let result = r.host.download(&id, &no_progress()).unwrap();
        assert_eq!(result.state, DownloadState::Refused);
        assert_eq!(result.reason, Some(UpdateRefusal::NotLicensed));
    }

    // ---- redirects -------------------------------------------------------------------------------

    #[test]
    fn a_redirect_outside_the_compiled_allowlist_gets_no_headers_and_never_reaches_the_authority() {
        let r = rig(UpdateKind::Update);
        r.transport.follow_redirect.store(true, Ordering::SeqCst);
        downloaded(&r);
        assert!(r.transport.redirect_refused.load(Ordering::SeqCst));
        let urls = r.world.authorized_urls.lock().unwrap().clone();
        assert!(!urls.is_empty());
        assert!(
            urls.iter().all(|u| !u.contains("evil.example.net")),
            "the authority was asked about the foreign host: {urls:?}"
        );
    }

    #[test]
    fn the_host_allowlist_is_https_only_exact_and_free_of_credentials() {
        let p = hosts();
        let ok = |u: &str| p.allows(&Url::parse(u).unwrap());
        assert!(ok("https://updates.example.com/latest.json"));
        assert!(ok("https://dl.example.com/downloads/app/x.zip"));
        assert!(
            ok("https://DL.example.com/x"),
            "the URL parser folds the host case"
        );
        for bad in [
            "http://dl.example.com/x",
            "https://user@dl.example.com/x",
            "https://user:pw@dl.example.com/x",
            "https://dl.example.com:8443/x",
            "https://dl.example.com.evil.net/x",
            "https://evil.dl.example.com/x",
            "https://example.com/x",
            "ftp://dl.example.com/x",
        ] {
            assert!(!ok(bad), "{bad}");
        }
        for bad in [
            vec!["Updates.Example.com"],
            vec!["https://a.example.com"],
            vec![""],
            vec!["a b.com"],
        ] {
            assert!(UpdateHostPolicy::new(bad, ["dl.example.com"]).is_err());
        }
        assert!(UpdateHostPolicy::new(Vec::<String>::new(), ["dl.example.com"]).is_err());
        assert!(UpdateHostPolicy::new(["a.example.com"], Vec::<String>::new()).is_err());
    }

    // ---- handles ---------------------------------------------------------------------------------

    #[test]
    fn a_new_check_makes_every_older_handle_stale() {
        let r = rig(UpdateKind::Update);
        let old = r.host.check().unwrap().handle_id.unwrap();
        let new = r.host.check().unwrap().handle_id.unwrap();
        assert_ne!(old, new);
        let download = r.host.download(&old, &no_progress()).unwrap();
        assert_eq!(download.state, DownloadState::Failed);
        let install = r.host.install(&old).unwrap();
        assert_eq!(
            (install.state, install.reason),
            (InstallState::Refused, Some(InstallReason::Stale))
        );
        assert_eq!(
            r.host.download(&new, &no_progress()).unwrap().state,
            DownloadState::Downloaded
        );
        // A made-up handle is the same as a stale one.
        assert_eq!(
            r.host
                .install("0123456789abcdef0123456789abcdef")
                .unwrap()
                .reason,
            Some(InstallReason::Stale)
        );
    }

    #[test]
    fn a_handle_expires() {
        let r = rig_with(
            UpdatePolicy::new(hosts()).handle_ttl(Duration::from_millis(40)),
            Some(release(
                UpdateKind::Update,
                &current_platform(),
                Some("pro"),
            )),
        );
        let id = r.host.check().unwrap().handle_id.unwrap();
        std::thread::sleep(Duration::from_millis(90));
        assert_eq!(
            r.host.download(&id, &no_progress()).unwrap().state,
            DownloadState::Failed
        );
        assert_eq!(r.host.status().state, UpdateState::Idle);
    }

    #[test]
    fn handles_are_bounded() {
        let r = rig(UpdateKind::Update);
        // Each check clears the table and makes one handle, so the table never grows past the bound.
        for _ in 0..10 {
            r.host.check().unwrap();
        }
        assert!(UpdateHost::new(
            UpdatePolicy {
                max_handles: 0,
                ..UpdatePolicy::new(hosts())
            },
            FakeAuthority(World::new()),
            Shared(FakeTransport::new(None)),
        )
        .is_err());
    }

    // ---- staging identity and install ------------------------------------------------------------

    #[test]
    fn a_changed_staging_identity_refuses_the_install() {
        let r = rig(UpdateKind::Update);
        let id = downloaded(&r);
        // Someone replaced the staged file after it was verified.
        *r.transport.staged.lock().unwrap() = identity("bb");
        let install = r.host.install(&id).unwrap();
        assert_eq!(install.state, InstallState::Refused);
        assert_eq!(install.reason, Some(InstallReason::Stale));
        assert_eq!(install.message, UpdateMessage::VerifyFailed);
        assert_eq!(r.transport.installed.load(Ordering::SeqCst), 0);
        assert_eq!(r.host.status().state, UpdateState::Failed);
        // The tampered bytes are gone: restoring the old digest does not bring the handle back.
        *r.transport.staged.lock().unwrap() = identity("aa");
        assert_eq!(
            r.host.install(&id).unwrap().reason,
            Some(InstallReason::Stale)
        );
    }

    #[test]
    fn an_installer_that_is_interrupted_fails_and_the_handle_is_spent() {
        let r = rig(UpdateKind::Update);
        let id = downloaded(&r);
        *r.transport.install_result.lock().unwrap() = Err(TransportError::Interrupted);
        let install = r.host.install(&id).unwrap();
        assert_eq!(install.state, InstallState::Failed);
        assert_eq!(install.message, UpdateMessage::UpdateFailed);
        let status = r.host.status();
        assert_eq!(status.state, UpdateState::Failed);
        assert_eq!(status.message, UpdateMessage::UpdateFailed);
        // It cannot be retried blindly: the next try must be a fresh check.
        let again = r.host.install(&id).unwrap();
        assert_eq!(
            (again.state, again.reason),
            (InstallState::Refused, Some(InstallReason::Consumed))
        );
        assert_eq!(r.transport.installed.load(Ordering::SeqCst), 1);
        // And a fresh check starts clean.
        assert!(r.host.check().unwrap().eligible);
    }

    #[test]
    fn a_handle_installs_at_most_once() {
        let r = rig(UpdateKind::Update);
        let id = downloaded(&r);
        let first = r.host.install(&id).unwrap();
        assert_eq!(
            (first.state, first.reason),
            (InstallState::Installing, None)
        );
        assert!(r.host.install_completed());
        // The app keeps running: every operation says that a restart is required, also after the
        // handle's time is over.
        for h in &mut lock(&r.host.state).handles {
            h.created -= r.host.policy.handle_ttl;
        }
        let status = r.host.status();
        assert_eq!(status.state, UpdateState::Installed);
        assert_eq!(status.version.as_deref(), Some("2.0.0"));
        assert_eq!(status.kind, Some(UpdateKind::Update));
        assert_eq!(status.message, UpdateMessage::RestartRequired);
        for error in [
            r.host.check().unwrap_err(),
            r.host.download(&id, &|_| {}).unwrap_err(),
            r.host.install(&id).unwrap_err(),
        ] {
            assert_eq!(error.code, UpdateErrorCode::Busy);
            assert_eq!(error.message, UpdateMessage::RestartRequired);
        }
        assert_eq!(r.transport.installed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_install_that_panics_ends_as_failed_and_a_new_check_works() {
        let r = rig(UpdateKind::Update);
        let id = downloaded(&r);
        // A poisoned result makes the transport's own `unwrap` panic inside `install`.
        let poison = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _held = r.transport.install_result.lock().unwrap();
            panic!("poison");
        }));
        assert!(poison.is_err());
        let install =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| r.host.install(&id)));
        assert!(install.is_err());
        assert!(!r.host.install_completed());
        let status = r.host.status();
        assert_eq!(status.state, UpdateState::Failed);
        assert_eq!(status.message, UpdateMessage::UpdateFailed);
        assert!(r.host.check().unwrap().eligible);
    }

    #[test]
    fn install_before_download_is_refused() {
        let r = rig(UpdateKind::Update);
        let id = r.host.check().unwrap().handle_id.unwrap();
        let install = r.host.install(&id).unwrap();
        assert_eq!(
            (install.state, install.reason),
            (InstallState::Refused, Some(InstallReason::Stale))
        );
        assert_eq!(r.transport.installed.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn the_status_follows_the_flow() {
        let r = rig(UpdateKind::Update);
        assert_eq!(r.host.status().state, UpdateState::Idle);
        let view = r.host.check().unwrap();
        let id = view.handle_id.unwrap();
        let s = r.host.status();
        assert_eq!(
            (s.state, s.handle_id.as_deref(), s.version.as_deref()),
            (UpdateState::Available, Some(id.as_str()), Some("2.0.0"))
        );
        assert_eq!(s.kind, Some(UpdateKind::Update));
        r.host.download(&id, &no_progress()).unwrap();
        assert_eq!(r.host.status().state, UpdateState::Downloaded);
    }

    // ---- the caller -----------------------------------------------------------------------------

    fn facts<'a>(
        label: &'a str,
        content: &'a [String],
        url: &'a Url,
        nav: &'a NavPolicy,
    ) -> CallerFacts<'a> {
        CallerFacts {
            label,
            is_app_window: true,
            content_labels: content,
            url: Some(url),
            nav,
        }
    }

    #[test]
    fn only_a_trusted_app_window_reaches_the_update_host() {
        let r = rig(UpdateKind::Update);
        let services = HostServices::builder()
            .update(
                ServiceTrust::for_labels(["main"]),
                Arc::try_unwrap(r.host).ok().unwrap(),
            )
            .build()
            .unwrap();
        let nav = NavPolicy::default();
        let app = Url::parse("tauri://localhost/").unwrap();
        let foreign = Url::parse("https://evil.example.net/").unwrap();
        let content = ["viewer".to_owned()];
        for action in [
            "check",
            "status",
            "release_status",
            "download",
            "install",
            "cancel",
        ] {
            assert!(update_host_for(&services, action, &facts("main", &[], &app, &nav)).is_ok());
            for (label, url, content) in [
                ("settings", &app, &[][..]), // an app window the service does not trust
                ("main", &foreign, &[][..]), // a foreign page in the trusted window
                ("viewer", &app, &content[..]), // a registered content webview
            ] {
                let denied = update_host_for(&services, action, &facts(label, content, url, &nav))
                    .err()
                    .unwrap_or_else(|| panic!("{label} reached {action}"));
                assert_eq!(denied.code, "permission_denied");
                assert_eq!(
                    UpdateHostError::from(denied),
                    UpdateHostError::new(UpdateErrorCode::Forbidden, UpdateMessage::Forbidden)
                );
            }
        }
        // A caller that is not an app window at all.
        let mut not_window = facts("main", &[], &app, &nav);
        not_window.is_app_window = false;
        assert!(update_host_for(&services, "check", &not_window).is_err());
        // A host with no update service registered refuses everyone.
        let empty = HostServices::builder().build().unwrap();
        assert!(update_host_for(&empty, "check", &facts("main", &[], &app, &nav)).is_err());
    }

    #[test]
    fn only_the_enabled_actions_run() {
        let r = rig(UpdateKind::Update);
        let services = HostServices::builder()
            .update(
                ServiceTrust::for_labels(["main"]).with_actions(["status"]),
                Arc::try_unwrap(r.host).ok().unwrap(),
            )
            .build()
            .unwrap();
        let nav = NavPolicy::default();
        let app = Url::parse("tauri://localhost/").unwrap();
        assert!(update_host_for(&services, "status", &facts("main", &[], &app, &nav)).is_ok());
        assert!(update_host_for(&services, "install", &facts("main", &[], &app, &nav)).is_err());
    }
}

#[cfg(test)]
#[cfg(feature = "update-license")]
mod suite_tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use crate::update::TauriUpdateConfig;
    use tauri::Url;

    const GATED: &str = "rightapps-license-gate.adrdsouza.workers.dev";
    const PUBLIC: &str = "pub-6c73208d46c245a9b4881d5e02f6b618.r2.dev";

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[test]
    fn the_check_host_and_the_artifact_hosts_are_allowed_for_the_app() {
        let hosts = UpdateHostPolicy::right_suite("coderight").unwrap();
        for allowed in [
            "https://api.orthiclabs.com/v1/apps/coderight/releases/latest.json",
            "https://api.orthiclabs.com/v1/apps/coderight/releases/status.json",
            &format!("https://{GATED}/coderight/updates/windows/current/CodeRight_x64-setup.exe"),
            &format!(
                "https://{PUBLIC}/coderight/installers/windows/current/CodeRight_x64-setup.exe"
            ),
        ] {
            assert!(hosts.allows(&url(allowed)), "{allowed}");
        }
    }

    #[test]
    fn the_legacy_host_lookalikes_and_unsafe_urls_are_refused() {
        let hosts = UpdateHostPolicy::right_suite("coderight").unwrap();
        for refused in [
            "http://api.orthiclabs.com/latest.json",
            "https://api.orthiclabs.com:8443/latest.json",
            "https://user@api.orthiclabs.com/latest.json",
            // The retired host (sellright#331): its 301s are never followed, so it is not allowlisted.
            "https://api.spoares.com/v1/apps/coderight/releases/latest.json",
            "https://api.orthiclabs.com.evil.com/v1/apps/coderight/releases/latest.json",
            "https://evilapi.orthiclabs.com/v1/apps/coderight/releases/latest.json",
            "https://api.coderight.cc/releases/status.json",
            "https://evil.example/coderight/updates/windows/current/CodeRight_x64-setup.exe",
            &format!("https://{PUBLIC}.evil.com/coderight/x"),
        ] {
            assert!(!hosts.allows(&url(refused)), "{refused}");
        }
    }

    #[test]
    fn viewright_never_receives_the_gated_host() {
        let hosts = UpdateHostPolicy::right_suite("viewright").unwrap();
        assert!(!hosts.allows(&url(&format!("https://{GATED}/viewright/updates/x"))));
        assert!(hosts.allows(&url(&format!("https://{PUBLIC}/viewright/installers/x"))));
        let mail = UpdateHostPolicy::right_suite("mailright").unwrap();
        assert!(mail.allows(&url(&format!("https://{GATED}/mailright/updates/x"))));
    }

    // ---- the release-status command's host side ----------------------------------------------------

    struct Seen(Arc<Mutex<Vec<String>>>);

    impl UpdateTransport for Seen {
        fn check(&self, _: &RequestAuthorizer<'_>) -> Result<Option<ReleaseInfo>, TransportError> {
            Err(TransportError::Failed)
        }
        fn download(
            &self,
            _: &ReleaseInfo,
            _: &RequestAuthorizer<'_>,
            _: &mut dyn FnMut(u64, Option<u64>) -> bool,
        ) -> Result<StagedArtifact, TransportError> {
            Err(TransportError::Failed)
        }
        fn staged_identity(&self, _: &StagedArtifact) -> Result<StagedIdentity, TransportError> {
            Err(TransportError::Failed)
        }
        fn install(&self, _: StagedArtifact) -> Result<(), TransportError> {
            Err(TransportError::Failed)
        }
        fn release_status(&self, url: &Url) -> Result<ReleaseStatusView, TransportError> {
            self.0.lock().unwrap().push(url.to_string());
            Ok(ReleaseStatusView {
                schema: 1,
                app_key: "viewright".into(),
                platform: None,
                patch_version: Some("1.0.0".into()),
                update_version: None,
            })
        }
    }

    struct NoAuthority;

    impl UpdateAuthority for NoAuthority {
        fn begin(&self, _: UpdateRoute) -> Result<BindingToken, UpdateRefusal> {
            Err(UpdateRefusal::NotLicensed)
        }
        fn with_release(&self, binding: &BindingToken, _: &str) -> BindingToken {
            binding.clone()
        }
        fn validate(&self, _: &BindingToken) -> Result<(), UpdateRefusal> {
            Err(UpdateRefusal::NotLicensed)
        }
        fn authorize(&self, _: &BindingToken, _: &Url) -> Result<RequestHeaders, UpdateRefusal> {
            Err(UpdateRefusal::NotLicensed)
        }
    }

    fn host(policy: UpdatePolicy) -> (UpdateHost, Arc<Mutex<Vec<String>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let host = UpdateHost::new(policy, NoAuthority, Seen(Arc::clone(&seen))).unwrap();
        (host, seen)
    }

    #[test]
    fn release_status_reads_the_contracts_url_through_the_transport() {
        let (host, seen) = host(UpdatePolicy::right_suite("viewright").unwrap());
        let view = host.release_status().unwrap();
        assert_eq!(view.patch_version.as_deref(), Some("1.0.0"));
        // Without the platform the endpoint answers the latest release of any platform (#1069).
        let asked = if cfg!(windows) {
            "https://api.orthiclabs.com/v1/apps/viewright/releases/status.json?platform=windows"
        } else if cfg!(target_os = "macos") {
            "https://api.orthiclabs.com/v1/apps/viewright/releases/status.json?platform=darwin"
        } else {
            "https://api.orthiclabs.com/v1/apps/viewright/releases/status.json?platform=linux"
        };
        assert_eq!(seen.lock().unwrap().as_slice(), [asked]);
        // The answer is closed: exactly the fields `isReleaseStatus` accepts.
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            serde_json::json!({
                "schema": 1, "appKey": "viewright", "platform": null,
                "patchVersion": "1.0.0", "updateVersion": null
            })
        );
    }

    #[test]
    fn the_licensed_host_policy_reads_the_release_status_from_the_contract() {
        let (host, seen) = host(right_suite_update_policy("viewright").unwrap());
        host.release_status().unwrap();
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(
            seen[0].starts_with(
                "https://api.orthiclabs.com/v1/apps/viewright/releases/status.json?platform="
            ),
            "{}",
            seen[0]
        );
    }
    #[test]
    fn release_status_without_a_url_or_with_a_disallowed_host_is_unsupported_and_never_read() {
        let unsupported =
            UpdateHostError::new(UpdateErrorCode::Unsupported, UpdateMessage::Unsupported);
        let hosts = UpdateHostPolicy::right_suite("viewright").unwrap();
        let (none, seen) = host(UpdatePolicy::new(hosts.clone()));
        assert_eq!(none.release_status().unwrap_err(), unsupported);
        for refused in [
            "https://api.spoares.com/v1/apps/viewright/releases/status.json",
            "http://api.orthiclabs.com/v1/apps/viewright/releases/status.json",
            "https://evil.example/status.json",
        ] {
            let (h, seen2) =
                host(UpdatePolicy::new(hosts.clone()).release_status_url(url(refused)));
            assert_eq!(h.release_status().unwrap_err(), unsupported, "{refused}");
            assert!(seen2.lock().unwrap().is_empty(), "{refused} was read");
        }
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn a_transport_without_release_status_fails_closed() {
        struct Plain;
        impl UpdateTransport for Plain {
            fn check(
                &self,
                _: &RequestAuthorizer<'_>,
            ) -> Result<Option<ReleaseInfo>, TransportError> {
                Ok(None)
            }
            fn download(
                &self,
                _: &ReleaseInfo,
                _: &RequestAuthorizer<'_>,
                _: &mut dyn FnMut(u64, Option<u64>) -> bool,
            ) -> Result<StagedArtifact, TransportError> {
                Err(TransportError::Failed)
            }
            fn staged_identity(
                &self,
                _: &StagedArtifact,
            ) -> Result<StagedIdentity, TransportError> {
                Err(TransportError::Failed)
            }
            fn install(&self, _: StagedArtifact) -> Result<(), TransportError> {
                Ok(())
            }
        }
        let host = UpdateHost::new(
            UpdatePolicy::right_suite("viewright").unwrap(),
            NoAuthority,
            Plain,
        )
        .unwrap();
        assert_eq!(
            host.release_status().unwrap_err(),
            UpdateHostError::new(UpdateErrorCode::Unknown, UpdateMessage::UpdateFailed)
        );
    }

    #[test]
    fn the_release_status_shape_matches_the_typescript_guard() {
        let ok = |body: &str| parse_release_status(body.as_bytes());
        assert!(ok(r#"{"schema":1,"appKey":"a","platform":"darwin-aarch64","patchVersion":"1","updateVersion":null}"#).is_some());
        for bad in [
            r#"{"schema":1,"appKey":"a","platform":null,"patchVersion":null}"#,
            r#"{"schema":"1","appKey":"a","platform":null,"patchVersion":null,"updateVersion":null}"#,
            r#"{"schema":1,"appKey":7,"platform":null,"patchVersion":null,"updateVersion":null}"#,
            r#"{"schema":1,"appKey":"a","platform":null,"patchVersion":null,"updateVersion":null,"x":0}"#,
            r#"{"schema":1,"appKey":"a\u0000","platform":null,"patchVersion":null,"updateVersion":null}"#,
            "null",
            "",
        ] {
            assert!(ok(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn the_suite_config_takes_the_feed_and_the_key_from_the_contract_for_every_registered_app() {
        use rightkit_license::suite_api;
        for app in suite_api::registered_apps() {
            let config = TauriUpdateConfig::suite(app, Duration::from_secs(60))
                .unwrap_or_else(|e| panic!("{app}: {e:?}"));
            assert_eq!(
                config.endpoint.as_str(),
                suite_api::updater_endpoint(app).unwrap(),
                "{app}"
            );
            // The key is the contract's signing key, not something the app passed or a tauri.conf.json copy.
            assert_eq!(
                config.public_key,
                suite_api::UPDATER_SIGNING_KEY.public_key,
                "{app}"
            );
            assert_eq!(config.timeout, Duration::from_secs(60));
        }
        for bad in ["", "Mail", "a/b", "../x", "nosuchapp", "ember"] {
            assert!(
                TauriUpdateConfig::suite(bad, Duration::from_secs(1)).is_err(),
                "{bad:?}"
            );
        }
        assert!(TauriUpdateConfig::suite("mailright", Duration::ZERO).is_err());
    }
}
