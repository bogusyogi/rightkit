//! Assembles the native licence client from an app's product values: the licence directory, the
//! device identity and the licence record, each in its own credential-store namespace.

use std::path::Path;
use std::sync::Arc;

use rightkit_credentials::{Config, Interaction, Namespace, Store};
use rightkit_device::credentials::CredentialStore;
use rightkit_device::DeviceService;
use rightkit_license::{LicenseClient, LicenseClientConfig, LicenseSetup};
use tauri::{AppHandle, Manager, Wry};

/// The product values the licence client is built from.
pub struct LicenseClientSpec {
    /// The appKey the server matches.
    pub app_key: &'static str,
    /// The brand host, without scheme, port or path.
    pub host: &'static str,
    /// Credential-store namespace of the licence record.
    pub license_service: &'static str,
    /// Credential-store namespace of the device identity.
    pub device_service: &'static str,
    /// Credential-store account of the device identity.
    pub device_account: &'static str,
    /// The Ed25519 key compiled into the app.
    pub public_key: [u8; 32],
}

fn credential_store(service: &str) -> Result<Store, String> {
    let namespace = Namespace::new(service)
        .map_err(|error| format!("could not open secure storage: {error}"))?;
    Ok(Store::open(
        Config::new(namespace).interaction(Interaction::NonInteractive),
    ))
}

/// Creates the licence directory owner-only. An existing directory is hardened to owner-only too
/// (`rightkit_fs::private::ensure_private_dir` re-applies the mode to the leaf and refuses a symlink).
pub(super) fn ensure_license_dir(license_dir: &Path) -> Result<(), String> {
    rightkit_fs::private::ensure_private_dir(license_dir)
        .map_err(|error| format!("could not create the licence directory: {error}"))
}

/// Build the client over `<app local data>/license`, creating the directory. The credential store
/// is never prompted for.
pub fn build_license_client(
    app: &AppHandle<Wry>,
    spec: &LicenseClientSpec,
) -> Result<LicenseClient, String> {
    let license_dir = app
        .path()
        .app_local_data_dir()
        .map_err(|error| format!("could not resolve the app data directory: {error}"))?
        .join("license");
    ensure_license_dir(&license_dir)?;
    let device_store =
        CredentialStore::new(credential_store(spec.device_service)?, spec.device_account)
            .map_err(|error| format!("could not open the device identity: {error}"))?;
    let device = DeviceService::with_lock_file(device_store, license_dir.join("device.lock"));
    let config = LicenseClientConfig::new(
        spec.app_key,
        spec.host,
        app.package_info().version.to_string(),
        spec.public_key,
        credential_store(spec.license_service)?,
        &license_dir,
    )
    .map_err(|error| format!("licence client is not configured: {error}"))?;
    LicenseClient::new(LicenseSetup::configured(config), Arc::new(device))
        .map_err(|error| format!("licence client could not start: {error}"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn an_existing_licence_directory_is_made_owner_only() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("license");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        ensure_license_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }
}
