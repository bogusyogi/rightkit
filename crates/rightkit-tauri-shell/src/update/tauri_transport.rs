//! Concrete PK13 transport over tauri-plugin-updater's signature verifier & installer.
//! Construct after installing the app's existing updater plugin. Endpoints, signing key &
//! timeout are native configuration; no updater plugin IPC permission is needed by a renderer.
//! All redirects fail closed, including redirects between allowed hosts; only `update::github` has a client that
//! follows some. Headers are authorized separately for check & download, then removed from the cached native update object.

use std::cell::{Cell, RefCell};
use std::sync::Mutex;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Url, Wry};
use tauri_plugin_updater::{Update, UpdaterExt};

use super::{
    current_platform, lock, parse_release_status, ReleaseInfo, ReleaseStatusView,
    RequestAuthorizer, RequestHeaders, StagedArtifact, StagedIdentity, TransportError, UpdateKind,
    UpdateTransport,
};

/// Native application configuration. `endpoint` is the existing Tauri updater feed, including
/// Tauri's optional version/target/architecture placeholders. `public_key` is the app's pinned
/// updater verification key. Never obtain either value from IPC.
pub struct TauriUpdateConfig {
    pub endpoint: Url,
    pub public_key: String,
    /// The download (and install-artifact) deadline.
    pub timeout: Duration,
    /// The manifest check deadline (#1132). A hung manifest server fails within this, not within the
    /// download deadline.
    pub check_timeout: Duration,
}

impl TauriUpdateConfig {
    /// The Right Suite configuration for `app_key`: the contract's updater feed
    /// (`rightkit_license::suite_api::updater_endpoint`, `{{target}}` left for the updater to
    /// fill), the contract's signing key (`suite_api::UPDATER_SIGNING_KEY`) and one timeout. The
    /// app provisions no key and reads none from `tauri.conf.json`; no `endpoints` entry there is
    /// needed or read. An app the registry does not list has no feed, so it is refused.
    ///
    /// This configures the key the transport asks with first. To accept every other key the contract
    /// lists (a rotation) build the transport with [`TauriUpdateTransport::suite`] or call
    /// [`TauriUpdateTransport::with_suite_keys`].
    #[cfg(feature = "update-license")]
    pub fn suite(app_key: &str, timeout: Duration) -> Result<Self, crate::error::ShellError> {
        Self::suite_timeouts(app_key, timeout, timeout)
    }

    /// [`TauriUpdateConfig::suite`] with separate deadlines (#1132): `check_timeout` for the manifest
    /// request, `download_timeout` for the artifact.
    #[cfg(feature = "update-license")]
    pub fn suite_timeouts(
        app_key: &str,
        check_timeout: Duration,
        download_timeout: Duration,
    ) -> Result<Self, crate::error::ShellError> {
        use rightkit_license::suite_api;
        let invalid = |e: suite_api::SuiteApiError| {
            crate::error::ShellError::Invalid(format!("Right Suite updater: {e}"))
        };
        suite_api::app_registered(app_key).map_err(invalid)?;
        let endpoint = suite_api::updater_endpoint(app_key).map_err(invalid)?;
        let endpoint = Url::parse(&endpoint).map_err(|_| {
            crate::error::ShellError::Invalid("Right Suite updater endpoint".into())
        })?;
        if check_timeout.is_zero() || download_timeout.is_zero() {
            return Err(crate::error::ShellError::Invalid(
                "Right Suite updater needs a non-zero timeout".into(),
            ));
        }
        Ok(Self {
            endpoint,
            public_key: suite_api::UPDATER_SIGNING_KEY.public_key.to_owned(),
            timeout: download_timeout,
            check_timeout,
        })
    }

    /// The Right Suite configuration for `app_key` with a public key the app supplies.
    #[cfg(feature = "update-license")]
    #[deprecated(
        note = "use TauriUpdateConfig::suite: the updater key comes from the Right Suite contract, not from the app"
    )]
    pub fn right_suite(
        app_key: &str,
        public_key: &str,
        timeout: Duration,
    ) -> Result<Self, crate::error::ShellError> {
        // An app the contract does not list has no artifact hosts, so it has no feed either.
        rightkit_license::suite_api::artifact_hosts(app_key)
            .map_err(|e| crate::error::ShellError::Invalid(format!("Right Suite updater: {e}")))?;
        let endpoint = rightkit_license::suite_api::updater_endpoint(app_key)
            .map_err(|e| crate::error::ShellError::Invalid(format!("Right Suite updater: {e}")))?;
        let endpoint = Url::parse(&endpoint).map_err(|_| {
            crate::error::ShellError::Invalid("Right Suite updater endpoint".into())
        })?;
        if timeout.is_zero() || public_key.trim().is_empty() {
            return Err(crate::error::ShellError::Invalid(
                "Right Suite updater needs a public key and a non-zero timeout".into(),
            ));
        }
        Ok(Self {
            endpoint,
            public_key: public_key.to_owned(),
            timeout,
            check_timeout: timeout,
        })
    }
}

/// Shared updater implementation; apps configure it instead of implementing UpdateTransport.
pub struct TauriUpdateTransport {
    app: AppHandle<Wry>,
    config: TauriUpdateConfig,
    /// Every updater key a release may be signed with; empty means the one key of `config`.
    #[cfg(feature = "update-license")]
    keys: Vec<rightkit_license::suite_api::UpdaterKey>,
    /// The HTTP policy of check and download: [`client_policy`], except for a source with one of its own.
    client: fn(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
    // One check generation only. UpdateHost invalidates older handles on its next check.
    checked: Mutex<Option<(ReleaseInfo, Update)>>,
}

/// What a suite transport is built from: the contract's configuration and every updater key it lists.
#[cfg(feature = "update-license")]
pub(super) type SuiteParts = (
    TauriUpdateConfig,
    Vec<rightkit_license::suite_api::UpdaterKey>,
);

#[cfg(feature = "update-license")]
pub(super) fn suite_parts(app_key: &str, timeout: Duration) -> Result<SuiteParts, TransportError> {
    let config = TauriUpdateConfig::suite(app_key, timeout).map_err(|_| TransportError::Failed)?;
    Ok((config, rightkit_license::suite_api::updater_keys()))
}

struct VerifiedBytes {
    update: Update,
    bytes: Vec<u8>,
}

impl TauriUpdateTransport {
    pub fn new(app: AppHandle<Wry>, config: TauriUpdateConfig) -> Result<Self, TransportError> {
        if config.timeout.is_zero()
            || config.check_timeout.is_zero()
            || config.public_key.trim().is_empty()
        {
            return Err(TransportError::Failed);
        }
        Ok(Self {
            app,
            config,
            #[cfg(feature = "update-license")]
            keys: Vec::new(),
            client: client_policy,
            checked: Mutex::new(None),
        })
    }

    /// The Right Suite transport of `app_key`: [`TauriUpdateConfig::suite`] and every updater key
    /// the contract lists, so a release signed by a rotated-in key (or by the old key during a
    /// rotation) verifies. Refuses an app the registry does not list.
    #[cfg(feature = "update-license")]
    pub fn suite(
        app: AppHandle<Wry>,
        app_key: &str,
        timeout: Duration,
    ) -> Result<Self, TransportError> {
        Self::from_parts(app, suite_parts(app_key, timeout)?)
    }

    /// The transport of [`suite_parts`].
    #[cfg(feature = "update-license")]
    pub(super) fn from_parts(
        app: AppHandle<Wry>,
        (config, keys): SuiteParts,
    ) -> Result<Self, TransportError> {
        let mut transport = Self::new(app, config)?;
        transport.keys = keys;
        Ok(transport)
    }

    /// The client of the GitHub source (`update::github`). The release-status read keeps [`client_policy`].
    #[cfg(feature = "update-free")]
    pub(super) fn with_client(
        mut self,
        client: fn(reqwest::ClientBuilder) -> reqwest::ClientBuilder,
    ) -> Self {
        self.client = client;
        self
    }

    /// Accept every updater key the Right Suite contract lists, in addition to the key of the
    /// config. The release's signature names its key, and a release signed by a listed key that has
    /// not ended is checked with that key (see the `accepted_keys` module); a key that is not listed,
    /// or has ended, is refused before anything is downloaded. Without this the transport accepts
    /// only the key of its config, as before.
    #[cfg(feature = "update-license")]
    #[must_use]
    pub fn with_suite_keys(mut self) -> Self {
        self.keys = rightkit_license::suite_api::updater_keys();
        self
    }

    /// One manifest request with `public_key` as the key the plugin will verify a download with.
    fn updater_check(
        &self,
        auth: &RequestAuthorizer<'_>,
        public_key: &str,
    ) -> Result<Option<Update>, TransportError> {
        let headers = auth
            .authorize(&self.config.endpoint)
            .map_err(TransportError::Refused)?;
        let updater = self
            .app
            .updater_builder()
            .clear_headers()
            .headers(request_headers(&headers)?)
            .endpoints(vec![self.config.endpoint.clone()])
            .map_err(map_plugin_error)?
            .pubkey(public_key)
            .timeout(self.config.check_timeout)
            .configure_client(self.client)
            .version_comparator(|current, release| release.version > current)
            .build()
            .map_err(map_plugin_error)?;
        tauri::async_runtime::block_on(updater.check()).map_err(map_plugin_error)
    }
}

fn request_headers(headers: &RequestHeaders) -> Result<HeaderMap, TransportError> {
    let mut result = HeaderMap::new();
    let mut invalid = false;
    headers.each(|name, value| {
        match (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            (Ok(name), Ok(mut value)) => {
                // Prevent HTTP debug output from exposing credentials.
                value.set_sensitive(true);
                result.insert(name, value);
            }
            _ => invalid = true,
        }
    });
    if invalid {
        Err(TransportError::Failed)
    } else {
        Ok(result)
    }
}

/// The HTTP policy of every update request: https only, no redirect, no referer, valid
/// certificates. For a host that drives the updater plugin itself
/// (`UpdaterBuilder::configure_client`).
pub fn client_policy(client: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    client
        .https_only(true)
        .tls_danger_accept_invalid_certs(false)
        .tls_danger_accept_invalid_hostnames(false)
        .referer(false)
        .redirect(redirect_policy())
}

fn redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::none()
}

/// Largest release-status body read; the real answer is a few hundred bytes.
const MAX_STATUS_BYTES: usize = 16 * 1024;
/// Longest a release-status read may take, whatever the transfer timeout is.
const STATUS_TIMEOUT: Duration = Duration::from_secs(30);

fn ensure_tls_provider() {
    // Same as tauri-plugin-updater does before it builds its client; it only fails when a default
    // provider exists already.
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

/// One unauthenticated GET of `url`. Success is exactly `200` (a redirect is a failure, never
/// followed); the body is size-capped and must match the `isReleaseStatus` shape.
async fn read_release_status(
    client: &reqwest::Client,
    url: &Url,
) -> Result<ReleaseStatusView, TransportError> {
    let mut response = client
        .get(url.clone())
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|_| TransportError::Network)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(TransportError::Network);
    }
    if response
        .content_length()
        .is_some_and(|length| length > MAX_STATUS_BYTES as u64)
    {
        return Err(TransportError::Verify);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| TransportError::Network)?
    {
        if body.len() + chunk.len() > MAX_STATUS_BYTES {
            return Err(TransportError::Verify);
        }
        body.extend_from_slice(&chunk);
    }
    parse_release_status(&body).ok_or(TransportError::Verify)
}

fn identity(bytes: &[u8]) -> StagedIdentity {
    StagedIdentity {
        sha256: lower_hex(&Sha256::digest(bytes)),
        length: bytes.len() as u64,
    }
}

/// digest 0.11 outputs no longer implement `LowerHex`; format the bytes directly.
fn lower_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn map_plugin_error(error: tauri_plugin_updater::Error) -> TransportError {
    use tauri_plugin_updater::Error;
    match error {
        Error::Reqwest(_) | Error::Network(_) | Error::ReleaseNotFound => TransportError::Network,
        Error::Minisign(_) | Error::Base64(_) | Error::SignatureUtf8(_) => TransportError::Verify,
        _ => TransportError::Failed,
    }
}

fn release_info(update: &Update) -> Result<ReleaseInfo, TransportError> {
    // Existing @rightkit/app-update manifest contract: src/index.ts readTier().
    // An absent/unknown tier must never silently become a public patch.
    let (kind, tier) = match update.raw_json.get("tier").and_then(|v| v.as_str()) {
        Some("patch") => (UpdateKind::Patch, "patch"),
        Some("update") => (UpdateKind::Update, "update"),
        _ => return Err(TransportError::Verify),
    };
    Ok(ReleaseInfo {
        release_id: update.version.clone(),
        version: update.version.clone(),
        kind,
        date: update.date.map(|date| date.to_string()),
        // Raw feed text may contain URLs or sensitive metadata; it never crosses this adapter.
        notes_summary: None,
        tier: Some(tier.into()),
        platform: current_platform(),
        artifact_url: update.download_url.clone(),
    })
}

fn same_release(left: &ReleaseInfo, right: &ReleaseInfo) -> bool {
    left.release_id == right.release_id
        && left.version == right.version
        && left.kind == right.kind
        && left.tier == right.tier
        && left.platform == right.platform
        && left.artifact_url == right.artifact_url
}

impl UpdateTransport for TauriUpdateTransport {
    fn check(&self, auth: &RequestAuthorizer<'_>) -> Result<Option<ReleaseInfo>, TransportError> {
        // Retire any previous native installer object even if authorization now refuses.
        *lock(&self.checked) = None;
        // Each request asks the authorizer for its own headers (a second request, made when the release
        // is signed by another accepted key, is not covered by the first one's authorization).
        #[cfg(feature = "update-license")]
        let found = super::accepted_keys::check_across_keys(
            &self.config.public_key,
            &self.keys,
            rightkit_license::system_now_unix().ok(),
            |public_key| self.updater_check(auth, public_key),
            |update: &Update| update.signature.as_str(),
        )?;
        #[cfg(not(feature = "update-license"))]
        let found = self.updater_check(auth, &self.config.public_key)?;
        let Some(mut update) = found else {
            return Ok(None);
        };
        // Update::check copies check headers into Update. They must not become download headers.
        update.headers.clear();
        update.timeout = Some(self.config.timeout);
        let release = release_info(&update)?;
        // Verify artifact host eligibility before retaining its installer object.
        // Header authorization is repeated with release-bound credentials when downloading.
        if !auth.hosts.allows(&release.artifact_url) {
            return Err(TransportError::Refused(super::UpdateRefusal::NotLicensed));
        }
        *lock(&self.checked) = Some((release.clone(), update));
        Ok(Some(release))
    }

    fn download(
        &self,
        release: &ReleaseInfo,
        auth: &RequestAuthorizer<'_>,
        progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
    ) -> Result<StagedArtifact, TransportError> {
        let mut update = {
            let checked = lock(&self.checked);
            let (found, update) = checked.as_ref().ok_or(TransportError::Failed)?;
            if !same_release(found, release) {
                return Err(TransportError::Verify);
            }
            update.clone()
        };
        let headers = auth
            .authorize(&release.artifact_url)
            .map_err(TransportError::Refused)?;
        update.headers = request_headers(&headers)?;
        let bytes = tauri::async_runtime::block_on(download_verified(
            &update,
            self.config.timeout,
            progress,
        ))?;
        update.headers.clear();
        let staged_identity = identity(&bytes);
        Ok(StagedArtifact {
            identity: staged_identity,
            token: Box::new(VerifiedBytes { update, bytes }),
        })
    }

    fn staged_identity(&self, staged: &StagedArtifact) -> Result<StagedIdentity, TransportError> {
        let staged = staged
            .token
            .downcast_ref::<VerifiedBytes>()
            .ok_or(TransportError::Verify)?;
        Ok(identity(&staged.bytes))
    }

    fn release_status(&self, url: &Url) -> Result<ReleaseStatusView, TransportError> {
        ensure_tls_provider();
        // The updater's own policy: https only, no redirect, no referer, valid certificates.
        let client = client_policy(reqwest::Client::builder())
            .timeout(self.config.timeout.min(STATUS_TIMEOUT))
            .build()
            .map_err(|_| TransportError::Failed)?;
        tauri::async_runtime::block_on(read_release_status(&client, url))
    }

    fn install(&self, staged: StagedArtifact) -> Result<(), TransportError> {
        // UpdateHost already checks the original licence revision & recorded digest immediately
        // before this call. Recheck identity here too; public callers cannot substitute a token.
        let expected = staged.identity;
        let staged = staged
            .token
            .downcast::<VerifiedBytes>()
            .map_err(|_| TransportError::Verify)?;
        if identity(&staged.bytes) != expected {
            return Err(TransportError::Verify);
        }
        // On Windows the installer ends this process and starts the app again with its first arguments.
        #[cfg(windows)]
        crate::lifecycle::note_open_window(&self.app);
        staged.update.install(&staged.bytes).map_err(|_| {
            #[cfg(windows)]
            crate::lifecycle::forget_open_window(&self.app);
            TransportError::Interrupted
        })
    }
}

async fn download_verified(
    update: &Update,
    timeout: Duration,
    progress: &mut dyn FnMut(u64, Option<u64>) -> bool,
) -> Result<Vec<u8>, TransportError> {
    let received = Cell::new(0u64);
    let total = Cell::new(None);
    let cancelled = Cell::new(false);
    let progress = RefCell::new(progress);
    if !(progress.borrow_mut())(0, None) {
        return Err(TransportError::Cancelled);
    }
    // Official plugin download performs minisign verification before returning bytes.
    let download = update.download(
        |chunk, expected| {
            received.set(received.get().saturating_add(chunk as u64));
            total.set(expected);
            if !(progress.borrow_mut())(received.get(), expected) {
                cancelled.set(true);
            }
        },
        || {},
    );
    tokio::pin!(download);
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);
    loop {
        // Dropping download cancels reqwest's request/body future; no detached download task.
        if cancelled.get() {
            return Err(TransportError::Cancelled);
        }
        tokio::select! {
            biased;
            _ = &mut deadline => return Err(TransportError::Network),
            _ = tokio::time::sleep(Duration::from_millis(100)) => {
                if !(progress.borrow_mut())(received.get(), total.get()) {
                    return Err(TransportError::Cancelled);
                }
            }
            result = &mut download => {
                if cancelled.get() { return Err(TransportError::Cancelled) }
                return result.map_err(map_plugin_error);
            }
        }
    }
}

#[cfg(test)]
#[path = "transport_socket_tests.rs"]
mod socket_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirect_never_reaches_second_host_or_forwards_authorization() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let source = TcpListener::bind("127.0.0.1:0").unwrap();
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let source_address = source.local_addr().unwrap();
        let target_address = target.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = source.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = [0u8; 4096];
            // The mock answers any request with a redirect: whatever part of the request line arrived is enough.
            let _request_len = stream.read(&mut request).unwrap();
            write!(stream, "HTTP/1.1 302 Found\r\nLocation: http://{target_address}/private\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        });
        // reqwest is built with rustls-no-provider; tauri-plugin-updater installs the ring provider before it
        // builds its client, so do the same here or Client::build panics.
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        // HTTP is limited to this in-process fixture. Production client_policy requires HTTPS.
        let result = tauri::async_runtime::block_on(async {
            reqwest::Client::builder()
                .no_proxy()
                .redirect(redirect_policy())
                .timeout(Duration::from_secs(2))
                .build()
                .unwrap()
                .get(format!("http://{source_address}/check"))
                .header("Authorization", "Bearer fixture-only")
                .send()
                .await
        });
        server.join().unwrap();
        assert_eq!(result.unwrap().status(), reqwest::StatusCode::FOUND);
        assert_eq!(
            target.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    /// Serve each canned response once on a loopback port; returns the URL and the join handle.
    fn serve(responses: Vec<String>) -> (Url, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request).unwrap();
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        (
            Url::parse(&format!("http://{address}/status.json")).unwrap(),
            handle,
        )
    }

    fn ok_response(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    /// The production policy minus `https_only` (the fixture is plain loopback HTTP).
    fn fixture_client() -> reqwest::Client {
        ensure_tls_provider();
        reqwest::Client::builder()
            .no_proxy()
            .referer(false)
            .redirect(redirect_policy())
            .timeout(Duration::from_secs(2))
            .build()
            .unwrap()
    }

    fn read(url: &Url) -> Result<ReleaseStatusView, TransportError> {
        tauri::async_runtime::block_on(read_release_status(&fixture_client(), url))
    }

    #[test]
    fn release_status_reads_the_closed_shape() {
        let (url, server) = serve(vec![ok_response(
            r#"{"schema":1,"appKey":"mailright","platform":null,"patchVersion":"0.1.2","updateVersion":null}"#,
        )]);
        let view = read(&url).unwrap();
        server.join().unwrap();
        assert_eq!(view.app_key, "mailright");
        assert_eq!(view.patch_version.as_deref(), Some("0.1.2"));
        assert_eq!(view.update_version, None);
        assert_eq!(view.platform, None);
    }

    #[test]
    fn release_status_refuses_a_redirect_without_following_it() {
        use std::net::TcpListener;
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        target.set_nonblocking(true).unwrap();
        let target_address = target.local_addr().unwrap();
        let (url, server) = serve(vec![format!(
            "HTTP/1.1 301 Moved Permanently\r\nLocation: http://{target_address}/status.json\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )]);
        assert_eq!(read(&url), Err(TransportError::Network));
        server.join().unwrap();
        assert_eq!(
            target.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock,
            "the redirect target was contacted"
        );
    }

    #[test]
    fn release_status_refuses_an_off_schema_or_oversized_body_and_a_non_200() {
        let valid =
            r#"{"schema":1,"appKey":"a","platform":null,"patchVersion":null,"updateVersion":null}"#;
        let bad_bodies = [
            "not json".to_owned(),
            "[]".to_owned(),
            r#"{"schema":2,"appKey":"a","platform":null,"patchVersion":null,"updateVersion":null}"#.to_owned(),
            r#"{"schema":1,"appKey":"","platform":null,"patchVersion":null,"updateVersion":null}"#.to_owned(),
            r#"{"schema":1,"appKey":"a","platform":null,"patchVersion":null}"#.to_owned(),
            r#"{"schema":1,"appKey":"a","platform":null,"patchVersion":null,"updateVersion":null,"extra":1}"#.to_owned(),
            r#"{"schema":1,"appKey":"a","platform":1,"patchVersion":null,"updateVersion":null}"#.to_owned(),
            format!("{valid}{}", " ".repeat(MAX_STATUS_BYTES + 1)),
        ];
        let mut responses: Vec<String> = bad_bodies.iter().map(|b| ok_response(b)).collect();
        responses.push(
            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .into(),
        );
        let count = responses.len();
        let (url, server) = serve(responses);
        for index in 0..count {
            let result = read(&url);
            assert!(result.is_err(), "response {index} was accepted: {result:?}");
        }
        server.join().unwrap();
    }

    #[test]
    fn invalid_header_cannot_reach_http_and_debug_is_redacted() {
        assert!(request_headers(&RequestHeaders::new(vec![(
            "authorization".into(),
            "bad\r\nheader".into()
        )]))
        .is_err());
        let headers = request_headers(&RequestHeaders::new(vec![(
            "authorization".into(),
            "Bearer hidden-secret".into(),
        )]))
        .unwrap();
        assert!(headers["authorization"].is_sensitive());
        assert!(!format!("{headers:?}").contains("hidden-secret"));
    }

    #[test]
    fn altered_bytes_fail_identity_before_install() {
        let before = identity(b"signed bytes");
        let after = identity(b"swapped bytes");
        assert_ne!(before, after);
        assert_eq!(before.sha256.len(), 64);
        assert_ne!(before, identity(b"signed bytes\0"));
    }

    #[test]
    fn forged_release_cannot_select_checked_installer() {
        let release = ReleaseInfo {
            release_id: "1.2.3".into(),
            version: "1.2.3".into(),
            kind: UpdateKind::Update,
            date: None,
            notes_summary: None,
            tier: Some("update".into()),
            platform: current_platform(),
            artifact_url: Url::parse("https://allowed.example/build").unwrap(),
        };
        let mut forged = release.clone();
        forged.artifact_url = Url::parse("https://evil.example/build").unwrap();
        assert!(!same_release(&release, &forged));
        forged = release.clone();
        forged.kind = UpdateKind::Patch;
        assert!(!same_release(&release, &forged));
    }
}
