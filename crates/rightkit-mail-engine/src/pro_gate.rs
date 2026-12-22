// The Pro entitlement check and the stores it reads (the native licence record, the durable device
// id), kept free of the window so the shell's licence wiring (commands/license.rs) and the core's
// background jobs (the semantic index, engine-split Move 7) decide Pro from one place. Secrets stay
// in the OS credential store via crate::credential_store; nothing here is reachable from a renderer.
//
// The licence record is owned by `rightkit-license`'s native client (M12): one revisioned envelope
// in the OS credential store, written only by `LicenseClient` ([`license_client`]). The Pro decision
// reads it through that client's native entitlement source, which takes the operation lock and the
// rotation fence, so a read never sees a write in flight and a renewal on the network never reads as
// "no licence".
//
// Credential names (`host::CredentialNames`):
//   `keychain_service` / account `license-record`  -- the client's envelope (LICENSE_RECORD_ACCOUNT)
//   `device_id`                                    -- `{"id":".."}` (rightkit-device, IdCodec::JsonIdField)

use rightkit_device::credentials::{CredentialStore, IdCodec};
use rightkit_device::DeviceService;
use rightkit_license::{
    ClientClockStore, ClientNativeEntitlementSource, LicenseClient, LicenseClientConfig,
    LicenseError, LicenseSetup, LifecyclePolicy, NativeEngineEntitlements, ProcessAnchor,
    RevokedIds,
};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use crate::host::{host, Revocations};

/// The credential account of the native client's licence envelope.
pub(crate) const LICENSE_RECORD_ACCOUNT: &str = rightkit_license::DEFAULT_RECORD_ACCOUNT;

/// The entitlement ids this build refuses.
fn revoked_ids() -> RevokedIds {
    match host().licence.revocations {
        Revocations::NoneDeclared => RevokedIds::new(),
        Revocations::Listed(ids) => ids.iter().fold(RevokedIds::new(), |set, id| set.with(*id)),
    }
}

/// The licence directory (`<data>/license`): the client's operation lock, clock ledger and the
/// credential rotation locks. Every process of the app derives the same path.
pub(crate) fn license_dir() -> PathBuf {
    let dir = crate::db::data_dir().join(host().files.license_dir);
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
    };
    #[cfg(not(unix))]
    let created = std::fs::create_dir_all(&dir);
    if let Err(e) = created {
        eprintln!("license directory create failed: {e}");
    }
    dir
}

/// The client over the OS credential store (`keychain_service`, account `license-record`), the suite
/// public key and the contract's licence host for the app key. The shell runs the licence commands
/// over it; the Pro decision only reads through it.
pub fn license_client() -> Result<LicenseClient, LicenseError> {
    let config = LicenseClientConfig::suite(
        host().licence.app_key,
        host().identity.app_version,
        crate::credential_store::open_store(host().credentials.keychain_service)
            .map_err(|_| LicenseError::Store)?,
        license_dir(),
    )?
    .with_account(LICENSE_RECORD_ACCOUNT);
    // The device identity the client binds activations to: `rightkit-device`'s service over the
    // frozen `device_id` item, created once and atomically across the shell and the core.
    let device = device_service().map_err(|_| LicenseError::Store)?;
    LicenseClient::new(LicenseSetup::configured(config), device)
}

type ProCheck = NativeEngineEntitlements<ClientNativeEntitlementSource, ClientClockStore>;

/// `rightkit-license`'s native check over this client's record, device binding and clock ledger.
/// Built once per process, so a clock moved back is refused; retried while the store cannot open.
fn pro_check() -> Result<&'static ProCheck, LicenseError> {
    static CHECK: OnceLock<ProCheck> = OnceLock::new();
    if let Some(check) = CHECK.get() {
        return Ok(check);
    }
    let client = license_client()?;
    let now = rightkit_license::system_now_unix().map_err(|_| LicenseError::Store)?;
    let check = NativeEngineEntitlements::new(
        client.native_entitlement_source()?,
        client.native_clock_store()?,
        ProcessAnchor::process(now),
        rightkit_license::suite_api::LICENSE_PUBLIC_KEY,
        host().licence.app_key,
        LifecyclePolicy::default(),
    )
    .with_revoked_ids(revoked_ids())
    .with_transient_clock_errors(|error| error.is_transient());
    Ok(CHECK.get_or_init(|| check))
}

/// Whether this device holds Pro now, with a check that could not finish kept apart from "no Pro",
/// so a paying user is not told they are on the free plan.
pub(crate) fn holds_pro() -> Result<bool, String> {
    use rightkit_license::NativeEntitlementError as Refusal;
    let unknown = "Could not check your Pro licence. Try again.";
    match pro_check().map_err(|_| unknown)?.require_pro() {
        Ok(_) => Ok(true),
        Err(Refusal::NotEntitled | Refusal::InvalidInput) => Ok(false),
        Err(Refusal::Source(_) | Refusal::Clock(_) | Refusal::Poisoned) => Err(unknown.to_string()),
    }
}

/// Whether this device holds Pro now. Gates the semantic index and the engine's Pro status.
/// Nothing a renderer can write is an input, and every failure is `false`.
pub fn is_pro() -> bool {
    pro_check().is_ok_and(|check| check.require_pro().is_ok())
}

// ─── Durable device ID ────────────────────────────────────────────────────────
// Kept in the OS credential store so it survives an app-data / browser-storage
// clear. App-owned: `rightkit-license`'s client takes it through a `DeviceIdSource`
// (commands/license.rs) and never returns it; no renderer command exposes it.

/// The one per-install device service: `rightkit-device`'s credential-backed store over the item
/// `device_id`, whose secret keeps its frozen `{"id":".."}` layout (`IdCodec::JsonIdField`).
/// Built on first use and retried while the OS store cannot be bound (a failure is never a panic and
/// never a fresh id).
pub(crate) fn device_service() -> Result<Arc<DeviceService<CredentialStore>>, String> {
    static SERVICE: OnceLock<Arc<DeviceService<CredentialStore>>> = OnceLock::new();
    if let Some(service) = SERVICE.get() {
        return Ok(Arc::clone(service));
    }
    let account = crate::credential_store::account(host().credentials.device_id)?;
    let store = CredentialStore::new(
        crate::credential_store::open_store(host().credentials.keychain_service)?,
        account,
    )
    .map_err(|error| format!("could not open device id storage: {error}"))?
    .with_codec(IdCodec::JsonIdField);
    // The shell and the core both run this service: serialize creation across processes
    // with an advisory lock file next to the credential rotation locks.
    let dir = crate::db::data_dir().join(host().files.locks_dir);
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("could not create the device lock directory: {error}"))?;
    let service = Arc::new(DeviceService::with_lock_file(
        store,
        dir.join(host().files.device_lock_file),
    ));
    Ok(Arc::clone(SERVICE.get_or_init(|| service)))
}
