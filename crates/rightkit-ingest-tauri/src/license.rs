//! The app's configuration of the published licence owners.
//!
//! `rightkit-license` owns the licence lifecycle (activate, refresh, deactivate, the revisioned
//! record in the OS credential store, the anti-rollback clock, signature, app, device and expiry
//! verification) and `rightkit-tauri-shell`'s `license` feature owns the five `rightkit_license_*`
//! commands, their caller gate and the `rightkit://license-changed` event. Its `pro-bridge` feature
//! owns Pro continuity across a person's Apple devices. This module supplies only what those
//! packages cannot know:
//!
//! * the app key, host, public key, credential namespace and licence directory (shared with the
//!   headless engine in `rightkit_ingest_protocol::license`),
//! * the device identity source over the app's credential slot,
//! * the paid gates of the Rust boundary (`require_pro`, the entitlement snapshot the engine gates
//!   on), read from the owner's fenced source on every call,
//! * the names, state file and Pro verdict of the Apple-device bridge (macOS),
//! * the licence-authorised update check and install.
//!
//! No token, key or device id reaches the webview.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use rightkit_device::{credentials::CredentialStore, DeviceService};
use rightkit_ingest_protocol::host::{host, IngestText};
use rightkit_ingest_protocol::license as shared;
use rightkit_ingest_protocol::{
    entitlements_snapshot_for_tier, EntitlementsSnapshot, LicenseTier, SecretValue,
};
use rightkit_license::{
    ClientClockStore, ClientNativeEntitlementSource, DeviceIdError, DeviceIdSource, LicenseClient,
    LicenseClientConfig, LicenseRequirement, LicenseSetup, LifecyclePolicy, NativeCredential,
    NativeEngineEntitlements, NativeEntitlementSource, ProcessAnchor, UpdateAuthConfig,
    UpdateAuthError, UpdateAuthProvider, UpdateBinding, UpdateRoute,
};
use rightkit_tauri_shell::host::{HostServices, ServiceTrust};

/// The only window that manages the licence. A content webview is refused whatever its label
/// (the shell enforces that).
const HOST_WINDOWS: [&str; 1] = ["main"];

/// The licence directory: the client's operation lock, rotation locks and clock ledger.
fn license_dir() -> std::path::PathBuf {
    shared::license_dir()
}

/// The device identity of this install: a random id created once, atomically, in the OS
/// credential store behind RightKit's `DeviceService`. It is not derived from a hardware or
/// machine secret, so offline licensing is bound to the credential store, not the machine; the
/// server-side seat limit and token expiry are the real bound (docs/SECURITY.md).
struct InstallDevice {
    service: DeviceService<CredentialStore>,
}

impl InstallDevice {
    fn open(dir: &std::path::Path) -> Result<Self, String> {
        let store = shared::credential_store()?;
        let credential = CredentialStore::new(store, host().licence.device_account)
            .map_err(|error| format!("could not open the device identity: {error}"))?;
        Ok(Self {
            // The lock also serialises creation against the headless engine's reads.
            service: DeviceService::with_lock_file(credential, dir.join("device.lock")),
        })
    }
}

impl DeviceIdSource for InstallDevice {
    fn device_id(&self) -> Result<String, DeviceIdError> {
        self.service.get_or_create().map_err(|_| DeviceIdError)
    }

    fn device_id_hash(&self) -> Result<String, DeviceIdError> {
        self.device_id()
            .map(|raw| rightkit_device::device_id_hash(&raw))
    }
}

/// The owner's verifier over the client's fenced record source and clock ledger: no verdict cache,
/// the stored record is re-read and re-verified on every call.
type Verifier = NativeEngineEntitlements<ClientNativeEntitlementSource, ClientClockStore>;

struct Licensing {
    client: LicenseClient,
    device: Arc<InstallDevice>,
    verifier: Mutex<Verifier>,
}

static LICENSING: OnceLock<Option<Licensing>> = OnceLock::new();

/// The process-wide licensing state, built on first use. A failure to configure is logged once and
/// leaves the app a Free install: no paid gate opens.
fn licensing() -> Option<&'static Licensing> {
    LICENSING
        .get_or_init(|| match build() {
            Ok(licensing) => Some(licensing),
            Err(error) => {
                tracing::error!(target: "rightkit_ingest_tauri::license", %error, "licensing unavailable");
                None
            }
        })
        .as_ref()
}

/// Owner-only, also when it already exists. A folder that cannot be made so (a link, an ACL, a
/// refused mode change) is still used: tightening it must never lock a paying customer out.
fn ensure_license_dir(dir: &std::path::Path) -> Result<(), String> {
    let Err(error) = rightkit_fs::private::ensure_private_dir(dir) else {
        return Ok(());
    };
    tracing::warn!(target: "rightkit_ingest_tauri", error = %error, "license_dir_not_private");
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("could not create the licence directory: {error}"))
}

fn build() -> Result<Licensing, String> {
    let dir = license_dir();
    ensure_license_dir(&dir)?;
    let device = Arc::new(InstallDevice::open(&dir)?);
    let config = LicenseClientConfig::new(
        host().licence.app_key,
        host().licence.host,
        host().app_version,
        rightkit_license::suite_api::LICENSE_PUBLIC_KEY,
        shared::credential_store()?,
        &dir,
    )
    .map_err(|error| format!("licence client is not configured: {error}"))?;
    let client = LicenseClient::new(LicenseSetup::configured(config), device.clone())
        .map_err(|error| format!("licence client could not start: {error}"))?;
    let verifier = Mutex::new(verifier_for(&client)?);
    Ok(Licensing {
        client,
        device,
        verifier,
    })
}

fn verifier_for(client: &LicenseClient) -> Result<Verifier, String> {
    let source = client
        .native_entitlement_source()
        .map_err(|error| error.to_string())?;
    let clock = client
        .native_clock_store()
        .map_err(|error| error.to_string())?;
    let now = rightkit_license::system_now_unix()?;
    Ok(NativeEngineEntitlements::new(
        source,
        clock,
        ProcessAnchor::new(now),
        rightkit_license::suite_api::LICENSE_PUBLIC_KEY,
        host().licence.app_key,
        LifecyclePolicy::default(),
    ))
}

/// Register the agreement receipt and the licence client as the shell's host services, and push
/// every licence change to the engine. Called once from `setup`, after the shell plugin is
/// installed. Without licensing the licence commands answer `unsupported` and the app is a Free
/// install; without the agreement receipt the app cannot start.
pub fn install_host_services(app: &tauri::AppHandle) -> Result<(), String> {
    let trust = || ServiceTrust::for_labels(HOST_WINDOWS);
    let mut services = HostServices::builder().legal(trust(), crate::legal_host::service()?);
    let licensing = licensing();
    if let Some(licensing) = licensing {
        services = services.license_client(trust(), licensing.client.clone());
    }
    #[cfg(target_os = "macos")]
    {
        services = services.pro_bridge(trust(), pro_bridge().clone());
    }
    services
        .build()
        .and_then(|services| services.install(app))
        .map_err(|error| format!("host services could not install: {error:?}"))?;
    if let Some(licensing) = licensing {
        push_changes_to_engine(app.clone(), &licensing.client);
    }
    Ok(())
}

/// Serialises "read the entitlements, then send them" so the engine's last snapshot is always the
/// newest read, however the change signals interleave.
static PUSH_TURN: Mutex<()> = Mutex::new(());

/// After every licence change the client signals (activation, refresh, deactivation, a bridge
/// exchange), recompute the entitlement snapshot and hand it to the engine. The signal runs on the
/// thread that finished the licence operation, so the work moves off it at once.
fn push_changes_to_engine(app: tauri::AppHandle, client: &LicenseClient) {
    client.invalidation().subscribe(move |_generation| {
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            use tauri::Manager as _;
            let _turn = PUSH_TURN.lock().unwrap_or_else(PoisonError::into_inner);
            let snapshot = entitlements_snapshot();
            if let Some(queue) = app.try_state::<crate::queue::Queue>() {
                if let Err(error) = queue.replace_entitlements(snapshot) {
                    tracing::warn!(
                        target: "rightkit_ingest_tauri::license",
                        %error,
                        "entitlements fan-out to engine failed; engine replay covers it"
                    );
                }
            }
        });
    });
}

/// What the shell's Pro bridge asks the app for.
#[cfg(target_os = "macos")]
struct BridgeHost;

#[cfg(target_os = "macos")]
impl rightkit_tauri_shell::host::ProBridgeHost for BridgeHost {
    fn license_client(&self) -> Option<LicenseClient> {
        licensing().map(|licensing| licensing.client.clone())
    }

    fn has_pro(&self) -> bool {
        pro_granted()
    }

    fn log(&self, event: &str, detail: &str) {
        tracing::warn!(target: "rightkit_ingest_tauri::pro_bridge", error = %detail, "{event}");
    }
}

/// The app's one Pro bridge. The helper must carry the team's signature in every build.
#[cfg(target_os = "macos")]
fn pro_bridge() -> &'static Arc<rightkit_tauri_shell::host::ProBridge> {
    use rightkit_tauri_shell::host::{ProBridge, ProBridgeConfig};
    static BRIDGE: OnceLock<Arc<ProBridge>> = OnceLock::new();
    BRIDGE.get_or_init(|| {
        let shell = crate::shell_config::config();
        let config = ProBridgeConfig::new(
            shell.apple_credential_helper,
            shell.sync_consent_marker,
            rightkit_ingest_protocol::app_data_root().join("pro-bridge-state.json"),
        )
        .with_helper_team_id(shell.apple_team_id);
        Arc::new(ProBridge::new(config, Arc::new(BridgeHost)))
    })
}

/// Publish or consume the Apple-device bridge once, off the main thread. The engine learns of an
/// activation through the licence client's change signal ([`install_host_services`]).
#[cfg(target_os = "macos")]
pub(crate) fn start_pro_bridge() {
    tauri::async_runtime::spawn_blocking(|| pro_bridge().run_launch());
}

/// True when the stored licence verifies right now at the Pro tier: signature, app, device
/// binding, expiry, lifecycle and the anti-rollback clock, evaluated fresh from the stored record.
/// Fails closed on any storage, clock, signature, device or tier problem.
pub(crate) fn pro_granted() -> bool {
    let Some(verifier) = licensing().map(|licensing| &licensing.verifier) else {
        return false;
    };
    let verifier = verifier.lock().unwrap_or_else(PoisonError::into_inner);
    match verifier.current() {
        Ok(report) => {
            report.grants_access()
                && report
                    .entitlement
                    .as_ref()
                    .is_some_and(|entitlement| entitlement.satisfies(&LicenseRequirement::pro()))
        }
        Err(error) => {
            tracing::debug!(error = ?error, "licence not verifiable; paid command refused");
            false
        }
    }
}

/// Native paid-command gate: a fresh, fully verified entitlement per call, never a cached tier.
pub fn require_pro(denied: fn(&IngestText) -> &'static str) -> Result<(), String> {
    if pro_granted() {
        Ok(())
    } else {
        Err(denied(&host().text).to_string())
    }
}

/// The capabilities the licence grants right now, as the engine gates on them: Pro while a
/// verified Pro entitlement stands, Free otherwise (including after it lapses mid-session).
pub fn entitlements_snapshot() -> EntitlementsSnapshot {
    entitlements_snapshot_for_tier(if pro_granted() {
        LicenseTier::Pro
    } else {
        LicenseTier::Free
    })
}

/// The device id of this install.
pub fn device_id() -> Result<String, String> {
    let licensing =
        licensing().ok_or_else(|| crate::text().licence.device_unavailable.to_string())?;
    licensing
        .device
        .device_id()
        .map_err(|error| error.to_string())
}

/// The device's signed Pro entitlement token, for ONE use: the `Authorization` header of a Pro
/// update artifact. Callers must not log, persist,
/// cache, emit, or return it. `Ok(None)` when the user is not Pro right now or there is no signed
/// token; `Err` only when the stored record cannot be read.
///
/// The token is returned as a `SecretValue` so it is redacted in `Debug` and zeroized on drop.
pub(crate) fn signed_entitlement_token() -> Result<Option<SecretValue>, String> {
    if !pro_granted() {
        return Ok(None);
    }
    let licensing = licensing().ok_or_else(|| crate::text().licence.unavailable.to_string())?;
    let source = licensing
        .client
        .native_entitlement_source()
        .map_err(|error| error.to_string())?;
    match source.read() {
        Ok(NativeCredential::Signed(credential)) => Ok(Some(SecretValue::new(credential.token))),
        Ok(_) => Ok(None),
        Err(_) => Err(crate::text().licence.unreadable.to_string()),
    }
}

// ---- licence-authorised update ----------------------------

/// The update authorizer over the client, on the hosts of the suite contract. Its manifest route
/// carries the activation token; the artifact request takes `signed_entitlement_token` instead.
fn update_auth_config() -> Result<UpdateAuthConfig, UpdateAuthError> {
    UpdateAuthConfig::right_suite(host().licence.app_key)
        // Pro is enforced here on every private check.
        .map(|config| config.with_requirement(LicenseRequirement::pro()))
}

/// Headers for the update manifest check, built natively from the stored licence so the webview
/// never holds a Bearer token. Empty (a public check) when no Pro licence stands right now.
fn manifest_headers() -> Vec<(String, String)> {
    let Some(licensing) = licensing() else {
        return Vec::new();
    };
    let Ok(config) = update_auth_config() else {
        return Vec::new();
    };
    let provider = UpdateAuthProvider::new(&licensing.client, config);
    let Ok(revision) = provider.revision() else {
        return Vec::new();
    };
    let binding = UpdateBinding {
        revision,
        route: UpdateRoute::Private,
        release_id: String::new(),
        staged: None,
    };
    let Some(url) = rightkit_license::suite_api::updater_endpoint(host().licence.app_key)
        .ok()
        .and_then(|endpoint| tauri::Url::parse(&endpoint).ok())
    else {
        return Vec::new();
    };
    let Ok(authorized) = provider.authorize(&binding, &url) else {
        return Vec::new();
    };
    let mut headers = Vec::new();
    if authorized
        .each(|name, value| headers.push((name.to_string(), value.to_string())))
        .is_err()
    {
        return Vec::new();
    }
    let Ok(device_id) = licensing.device.device_id() else {
        return Vec::new();
    };
    headers.push((
        crate::shell_config::config().update_app_header.to_string(),
        host().licence.app_key.to_string(),
    ));
    // The server matches the activation to this device only when it gets one of the names it reads.
    headers.push(("X-Device-Id".to_string(), device_id));
    headers
}

/// The refusal for any update tier other than the two known ones.
const TIER_REFUSAL: &str = "update manifest tier must be \"patch\" or \"update\"";

/// Update tier from the signed manifest. Anything but the two known tiers is refused.
fn manifest_tier(raw_json: &serde_json::Value) -> Result<&str, String> {
    match raw_json.get("tier").and_then(|tier| tier.as_str()) {
        Some(tier @ ("patch" | "update")) => Ok(tier),
        _ => Err(TIER_REFUSAL.to_string()),
    }
}

/// `Authorization` value for the artifact download. Public patches never carry
/// credentials; a Pro update needs the verified signed entitlement token.
/// Whether `url` lies in the domain of the update service, whose artifacts may have a server of their own.
fn from_update_service(url: &tauri::Url) -> bool {
    rightkit_license::suite_api::updater_endpoint(host().licence.app_key)
        .ok()
        .and_then(|endpoint| tauri::Url::parse(&endpoint).ok())
        .is_some_and(|endpoint| same_service(&endpoint, url))
}

fn same_service(endpoint: &tauri::Url, url: &tauri::Url) -> bool {
    let Some((_, domain)) = endpoint.host_str().and_then(|host| host.split_once('.')) else {
        return false;
    };
    url.scheme() == "https"
        && url.host_str().is_some_and(|host| {
            host == domain
                || host
                    .strip_suffix(domain)
                    .is_some_and(|rest| rest.ends_with('.'))
        })
}

fn artifact_authorization(
    tier: &str,
    signed: Option<SecretValue>,
) -> Result<Option<String>, String> {
    match tier {
        "patch" => Ok(None),
        "update" => signed
            .map(|token| Some(format!("Bearer {}", token.expose())))
            .ok_or_else(|| host().text.update_needs_pro.to_string()),
        _ => Err(TIER_REFUSAL.to_string()),
    }
}

/// The update a check found, tagged with the opaque identity that check returned to the renderer:
/// an install must present it, so a later check cannot swap the update under an earlier install.
/// The slot is generic over the held value so the binding rule is testable without a real updater `Update`.
struct Pending<T> {
    slot: std::sync::Mutex<Option<(String, T)>>,
}

impl<T> Pending<T> {
    const fn new() -> Self {
        Self {
            slot: std::sync::Mutex::new(None),
        }
    }

    /// Replace whatever is pending with the result of a check (`None` clears it).
    fn store(&self, check_id: String, value: Option<T>) -> Result<(), String> {
        *self
            .slot
            .lock()
            .map_err(|_| "update state poisoned".to_string())? =
            value.map(|value| (check_id, value));
        Ok(())
    }

    /// The pending value, only when `check_id` is the identity of the check that found it. A stale or swapped id
    /// is refused and leaves the pending value in place.
    fn take_matching(&self, check_id: &str) -> Result<T, String> {
        let mut pending = self
            .slot
            .lock()
            .map_err(|_| "update state poisoned".to_string())?;
        match pending.take() {
            None => Err(host().text.update_not_checked.to_string()),
            Some((found, value)) if found == check_id => Ok(value),
            other => {
                *pending = other;
                Err(host().text.update_check_stale.to_string())
            }
        }
    }
}

static PENDING_UPDATE: Pending<tauri_plugin_updater::Update> = Pending::new();

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeUpdateInfo {
    pub version: String,
    pub raw_json: serde_json::Value,
    /// Opaque identity of this check; `update_native_install` must present it.
    pub check_id: String,
}

/// The manifest request, under the client policy of the shell's updater (https only, no
/// redirect). The download keeps the policy through the `Update` this returns.
async fn check_for_update<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    headers: Vec<(String, String)>,
) -> Result<Option<tauri_plugin_updater::Update>, String> {
    use tauri_plugin_updater::UpdaterExt;
    let mut builder = app
        .updater_builder()
        .configure_client(rightkit_tauri_shell::update::client_policy);
    for (name, value) in headers {
        builder = builder
            .header(name, value)
            .map_err(|error| error.to_string())?;
    }
    builder
        .build()
        .map_err(|error| error.to_string())?
        .check()
        .await
        .map_err(|error| error.to_string())
}

/// Check for an update with the manifest Bearer headers attached natively.
#[tauri::command]
pub async fn update_native_check(
    app: tauri::AppHandle,
) -> Result<Option<NativeUpdateInfo>, String> {
    // The licence reads block on the credential store and the licence lock: off the async thread.
    let headers = tauri::async_runtime::spawn_blocking(manifest_headers)
        .await
        .map_err(|error| format!("update authorization task failed: {error}"))?;
    let update = check_for_update(&app, headers).await?;
    let check_id = rightkit_logs::identity::random_uuid();
    let info = update.as_ref().map(|update| NativeUpdateInfo {
        version: update.version.clone(),
        raw_json: update.raw_json.clone(),
        check_id: check_id.clone(),
    });
    PENDING_UPDATE.store(check_id, update)?;
    Ok(info)
}

/// The pending update for `check_id` (see [`Pending::take_matching`]).
fn take_pending_update(check_id: &str) -> Result<tauri_plugin_updater::Update, String> {
    PENDING_UPDATE.take_matching(check_id)
}

/// Download and install the update found by `update_native_check`. A Pro update's
/// artifact request carries the signed entitlement token, read here and never returned.
#[tauri::command]
pub async fn update_native_install(
    check_id: String,
    on_event: tauri::ipc::Channel<serde_json::Value>,
) -> Result<(), String> {
    let mut update = take_pending_update(&check_id)?;
    let tier = manifest_tier(&update.raw_json)?.to_string();
    let signed = if tier == "update" {
        tauri::async_runtime::spawn_blocking(signed_entitlement_token)
            .await
            .map_err(|error| format!("update authorization task failed: {error}"))??
    } else {
        None
    };
    let authorization = artifact_authorization(&tier, signed)?;
    // The manifest names the address and is not signed: the token goes to the update service only.
    if authorization.is_some() && !from_update_service(&update.download_url) {
        return Err("the update is not offered by the update service".to_string());
    }
    // The check's activation headers must not follow the download to the artifact host.
    update.headers.clear();
    if let Some(value) = authorization {
        update.headers.insert(
            "authorization",
            value
                .parse()
                .map_err(|_| "invalid update header".to_string())?,
        );
    }
    let started = std::sync::atomic::AtomicBool::new(false);
    let progress = on_event.clone();
    update
        .download_and_install(
            move |chunk, total| {
                if !started.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    let _ = progress.send(
                        serde_json::json!({ "event": "Started", "data": { "contentLength": total } }),
                    );
                }
                let _ = progress.send(
                    serde_json::json!({ "event": "Progress", "data": { "chunkLength": chunk } }),
                );
            },
            move || {
                let _ = on_event.send(serde_json::json!({ "event": "Finished" }));
            },
        )
        .await
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::install_for_tests;

    #[test]
    fn an_empty_slot_asks_for_a_check_first() {
        install_for_tests();
        let slot: Pending<&str> = Pending::new();
        assert_eq!(slot.take_matching("a").unwrap_err(), "update_not_checked");
    }

    #[test]
    fn the_matching_id_takes_the_update_once() {
        install_for_tests();
        let slot = Pending::new();
        slot.store("check-1".into(), Some("update-1")).unwrap();
        assert_eq!(slot.take_matching("check-1").unwrap(), "update-1");
        // Taken: a second install of the same id has nothing to install.
        assert_eq!(
            slot.take_matching("check-1").unwrap_err(),
            "update_not_checked"
        );
    }

    #[test]
    fn a_stale_id_is_refused_and_leaves_the_newer_update_in_place() {
        install_for_tests();
        let slot = Pending::new();
        slot.store("check-1".into(), Some("update-1")).unwrap();
        slot.store("check-2".into(), Some("update-2")).unwrap();
        let error = slot.take_matching("check-1").unwrap_err();
        assert_eq!(error, "update_check_stale");
        assert_eq!(slot.take_matching("check-2").unwrap(), "update-2");
    }

    #[test]
    fn a_swapped_id_never_yields_another_checks_update() {
        install_for_tests();
        let slot = Pending::new();
        slot.store("check-1".into(), Some("update-1")).unwrap();
        assert!(slot.take_matching("check-9").is_err());
        assert!(slot.take_matching("").is_err());
        // The refusals did not consume it.
        assert_eq!(slot.take_matching("check-1").unwrap(), "update-1");
    }

    #[test]
    fn a_check_that_finds_nothing_clears_the_pending_update() {
        install_for_tests();
        let slot = Pending::new();
        slot.store("check-1".into(), Some("update-1")).unwrap();
        slot.store("check-2".into(), None).unwrap();
        assert_eq!(
            slot.take_matching("check-1").unwrap_err(),
            "update_not_checked"
        );
    }

    #[test]
    fn a_refused_store_refuses_the_paid_gate_with_the_upgrade_message() {
        install_for_tests();
        assert_eq!(
            require_pro(|text| text.sign_in_needs_pro).unwrap_err(),
            "sign_in_needs_pro"
        );
        assert!(!pro_granted());
    }

    #[test]
    fn a_refused_store_gives_the_free_snapshot_and_no_signed_token() {
        // Isolation denies the credential store, so the licence read is refused;
        // the test proves only that refusal leads to the free tier and no token.
        install_for_tests();
        assert_eq!(entitlements_snapshot().tier, LicenseTier::Free);
        assert!(signed_entitlement_token().unwrap().is_none());
    }

    #[test]
    fn the_token_goes_to_the_domain_of_the_update_service_only() {
        let url = |text: &str| tauri::Url::parse(text).unwrap();
        let endpoint = url("https://api.example.com/v1/latest.json");
        for own in ["https://api.example.com/a", "https://files.example.com/a"] {
            assert!(same_service(&endpoint, &url(own)), "{own}");
        }
        for other in [
            "http://api.example.com/a",
            "https://notexample.com/a",
            "https://example.com.evil.test/a",
            "https://evil.test/example.com",
        ] {
            assert!(!same_service(&endpoint, &url(other)), "{other}");
        }
    }

    #[test]
    fn artifact_authorization_follows_the_tier() {
        install_for_tests();
        let secret = || Some(SecretValue::new("tok".to_string()));
        assert_eq!(artifact_authorization("patch", secret()).unwrap(), None);
        assert_eq!(
            artifact_authorization("update", secret())
                .unwrap()
                .as_deref(),
            Some("Bearer tok")
        );
        assert!(artifact_authorization("update", None).is_err());
        assert!(artifact_authorization("other", secret()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn an_existing_licence_directory_is_made_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("license");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure_license_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    /// The updater plugin alone would ask this feed and take its "no update".
    #[test]
    fn the_update_check_refuses_a_plain_http_feed() {
        use std::io::{Read, Write};
        use tauri_plugin_updater::UpdaterExt;
        let feed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = feed.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = feed.accept() {
                let _ = stream.read(&mut [0u8; 4096]);
                let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
            }
        });
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.config_mut().plugins.0.insert(
            "updater".to_string(),
            serde_json::json!({
                "pubkey": "test",
                "dangerousInsecureTransportProtocol": true,
                "endpoints": [format!("http://{address}/latest.json")],
            }),
        );
        let app = tauri::test::mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap();
        // So that a refusal below is not just an updater that could not be built.
        assert!(app.handle().updater_builder().build().is_ok());
        let headers = vec![("x-device-id".to_string(), "device".to_string())];
        let checked = tauri::async_runtime::block_on(check_for_update(app.handle(), headers));
        assert!(checked.is_err(), "the plain HTTP feed was asked");
    }

    #[test]
    fn manifest_tier_accepts_only_patch_and_update() {
        assert_eq!(
            manifest_tier(&serde_json::json!({"tier": "patch"})).unwrap(),
            "patch"
        );
        assert_eq!(
            manifest_tier(&serde_json::json!({"tier": "update"})).unwrap(),
            "update"
        );
        assert!(manifest_tier(&serde_json::json!({"tier": "pro"})).is_err());
        assert!(manifest_tier(&serde_json::json!({})).is_err());
    }
}
