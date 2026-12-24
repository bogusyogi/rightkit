//! The licence client and update host of a licensed suite app from its product values (features
//! `license` and `update-license`): the interactive credential stores, the device identity, the
//! owner-only licence directory, the anti-rollback clock, the update requirement and the update
//! host, registered on one [`HostServicesBuilder`].
//!
//! The update hosts, the artifact path, the updater feed and the release-status URL are not values
//! of the app: `rightkit_license::suite_api` owns them and they are read for
//! [`SuiteLicense::app_key`].

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rightkit_credentials::{Config, Namespace, Store};
use rightkit_device::{credentials::CredentialStore, DeviceService};
use rightkit_license::{
    LicenseClient, LicenseClientConfig, LicenseRequirement, LicenseSetup, UpdateAuthConfig,
    UpdateAuthProvider,
};
use tauri::{AppHandle, Wry};

use super::license_client_setup::ensure_license_dir;
use super::{HostServicesBuilder, ServiceTrust};
use crate::update::{
    LicenseAuthority, TauriUpdateConfig, TauriUpdateTransport, UpdateHost, UpdatePolicy,
};

/// The product values the licence and update services are built from.
pub struct SuiteLicense {
    /// The appKey the server and the suite contract match.
    pub app_key: &'static str,
    /// Credential-store namespace of the licence record.
    pub record_service: &'static str,
    /// Credential-store account of the licence record.
    pub record_account: &'static str,
    /// Credential-store namespace of the device identity.
    pub device_service: &'static str,
    /// Credential-store account of the device identity.
    pub device_account: &'static str,
    /// Credential-store namespace of the anti-rollback clock.
    pub clock_service: &'static str,
    /// Credential-store account of the anti-rollback clock.
    pub clock_account: &'static str,
    /// One timeout for the update transport.
    pub update_timeout: Duration,
    /// What a private update asks of the entitlement, on every private check, download and install
    /// admission. Activation and refresh accept any signed token.
    pub requirement: LicenseRequirement,
}

/// The licence directory `<data_root>/license`: the client's operation lock, clock lock files and
/// rotation lock directories live there. Created, or tightened to, owner-only.
fn suite_license_dir(data_root: &Path) -> Result<PathBuf, String> {
    let dir = data_root.join("license");
    if let Err(error) = ensure_license_dir(&dir) {
        // A directory that is there but cannot be tightened (a link, an extra access rule, another
        // owner) keeps working: refusing it would show a paying user the free tier.
        if !dir.is_dir() {
            return Err(error);
        }
        eprintln!("rightkit licence: the directory is not owner-only: {error}");
    }
    Ok(dir)
}

/// The store is interactive: the licence client reads under its own lock, so a macOS Keychain
/// prompt is answered there.
fn interactive_store(service: &str) -> Result<Store, String> {
    let namespace = Namespace::new(service)
        .map_err(|error| format!("could not open secure storage for {service}: {error}"))?;
    Ok(Store::open(Config::new(namespace)).interactive())
}

impl SuiteLicense {
    /// The update policy: the contract's hosts for the app and its release-status URL.
    pub fn update_policy(&self) -> Result<UpdatePolicy, String> {
        UpdatePolicy::right_suite(self.app_key)
            .map_err(|error| format!("update policy refused: {error}"))
    }

    /// The update authorizer's configuration, with [`SuiteLicense::requirement`] on it.
    pub fn update_auth(&self) -> Result<UpdateAuthConfig, String> {
        UpdateAuthConfig::right_suite(self.app_key)
            .map(|config| config.with_requirement(self.requirement.clone()))
            .map_err(|error| format!("update authorizer configuration refused: {error}"))
    }

    /// The update transport's configuration. It verifies with the contract's current key only.
    pub fn transport_config(&self) -> Result<TauriUpdateConfig, String> {
        TauriUpdateConfig::suite(self.app_key, self.update_timeout)
            .map_err(|error| format!("update transport configuration refused: {error}"))
    }

    fn client_config(
        &self,
        app_version: String,
        data_root: Result<PathBuf, String>,
    ) -> Result<LicenseClientConfig, String> {
        let record_store = interactive_store(self.record_service)?;
        let clock_store = interactive_store(self.clock_service)?;
        let license_dir = suite_license_dir(&data_root?)?;
        LicenseClientConfig::suite(self.app_key, app_version, record_store, license_dir)
            .map(|config| {
                config
                    .with_account(self.record_account)
                    // Keep the existing ledger item and codec across upgrades and rollbacks.
                    .with_credential_clock(clock_store, self.clock_account)
            })
            .map_err(|error| format!("licence client configuration refused: {error:?}"))
    }

    /// The device identity of this install: the bare id in the app's slot, created once.
    fn device(&self) -> Result<DeviceService<CredentialStore>, String> {
        CredentialStore::new(interactive_store(self.device_service)?, self.device_account)
            .map(DeviceService::new)
            .map_err(|error| error.to_string())
    }

    /// Build the licence client and the update host. Nothing here touches the network or the store.
    fn build(
        &self,
        app: &AppHandle<Wry>,
        data_root: Result<PathBuf, String>,
    ) -> Result<(LicenseClient, UpdateHost), String> {
        let version = app.package_info().version.to_string();
        let client = LicenseClient::new(
            LicenseSetup::configured(self.client_config(version, data_root)?),
            Arc::new(self.device()?),
        )
        .map_err(|error| format!("licence client could not start: {error:?}"))?;
        let policy = self.update_policy()?;
        let authority =
            LicenseAuthority::new(UpdateAuthProvider::new(&client, self.update_auth()?));
        // `tauri_plugin_updater` must be registered before `setup` runs, as the transport needs.
        let transport = TauriUpdateTransport::new(app.clone(), self.transport_config()?)
            .map_err(|error| format!("update transport could not start: {error:?}"))?;
        let update = UpdateHost::new(policy, authority, transport)
            .map_err(|error| format!("update host refused: {error:?}"))?;
        Ok((client, update))
    }

    /// Register the licence and update services, trusting only `windows`. `data_root` is the app's
    /// data folder, or why it has none. A failure to configure goes to `unavailable` and leaves both
    /// services unregistered, so their commands answer the typed `unsupported` error and the app
    /// still runs as a free install.
    pub fn register(
        &self,
        builder: HostServicesBuilder,
        app: &AppHandle<Wry>,
        data_root: Result<PathBuf, String>,
        windows: &[&str],
        unavailable: impl FnOnce(String),
    ) -> HostServicesBuilder {
        match self.build(app, data_root) {
            Ok((client, update)) => builder
                .license_client(ServiceTrust::for_labels(windows.iter().copied()), client)
                .update(ServiceTrust::for_labels(windows.iter().copied()), update),
            Err(error) => {
                unavailable(error);
                builder
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn mode(dir: &Path) -> u32 {
        std::fs::metadata(dir).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn the_suite_licence_directory_is_owner_only_new_or_existing() {
        let root = tempfile::tempdir().unwrap();
        let dir = suite_license_dir(root.path()).unwrap();
        assert_eq!(dir, root.path().join("license"));
        assert_eq!(mode(&dir), 0o700);

        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        suite_license_dir(root.path()).unwrap();
        assert_eq!(mode(&dir), 0o700);
    }

    #[test]
    fn a_licence_directory_that_cannot_be_tightened_is_still_used() {
        let root = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), root.path().join("license")).unwrap();
        let dir = suite_license_dir(root.path()).unwrap();
        assert_eq!(dir, root.path().join("license"));
    }
}
