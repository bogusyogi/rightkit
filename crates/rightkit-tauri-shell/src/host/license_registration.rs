//! The licence client and first-party HTTP client of an app from its registration (feature `license`).
//!
//! An app that is not registered yet passes `None`: licensing is then [`LicenseSetup::Disabled`] (no network,
//! `mode: disabled`), nothing is created on disk and there is no HTTP client.

use std::path::Path;
use std::sync::Arc;

use rightkit_credentials::Store;
use rightkit_device::{credentials::CredentialStore, DeviceService};
use rightkit_license::{LicenseClient, LicenseClientConfig, LicenseSetup};

/// What an app needs to license: the appKey the licence service knows, its brand host and the Ed25519 key that
/// verifies its tokens.
#[derive(Debug, Clone, Copy)]
pub struct LicenseRegistration {
    pub app: &'static str,
    pub host: &'static str,
    pub public_key: [u8; 32],
}

/// The licence client over `store` (the app's credential store: the licence record, and the device identity under
/// `device_account`) and the private `<data root>/license` directory (operation lock, clock ledger, rotation locks).
pub fn registered_license_client(
    registration: Option<&LicenseRegistration>,
    app_version: &str,
    store: Store,
    device_account: &str,
    data_root: &Path,
) -> Result<LicenseClient, String> {
    let device = CredentialStore::new(store.clone(), device_account).map_err(|e| e.to_string())?;
    let device = Arc::new(DeviceService::new(device));
    let setup = setup(registration, app_version, store, data_root)?;
    LicenseClient::new(setup, device).map_err(|e| e.to_string())
}

/// The HTTP client of a registered app: first-party to the licence host, HTTPS only, with the shared timeouts,
/// bounded bodies and retry policy of `rightkit_http`. It sends `<product>/<app_version>` as its user agent.
pub fn registered_http_client(
    registration: Option<&LicenseRegistration>,
    product: &str,
    app_version: &str,
) -> Option<rightkit_http::Client> {
    let registration = registration?;
    let mut config =
        rightkit_http::ClientConfig::first_party(vec![registration.host.to_owned()]);
    config.user_agent = format!("{product}/{app_version}");
    Some(rightkit_http::Client::new(config))
}

fn setup(
    registration: Option<&LicenseRegistration>,
    app_version: &str,
    store: Store,
    data_root: &Path,
) -> Result<LicenseSetup, String> {
    let Some(registration) = registration else {
        return Ok(LicenseSetup::Disabled);
    };
    let dir = data_root.join("license");
    rightkit_fs::ensure_private_dir(&dir).map_err(|e| e.to_string())?;
    let config = LicenseClientConfig::new(
        registration.app,
        registration.host,
        app_version,
        registration.public_key,
        store,
        dir,
    )
    .map_err(|e| e.to_string())?;
    Ok(LicenseSetup::configured(config))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_credentials::{Config, Namespace};

    fn store() -> Result<Store, String> {
        let namespace = Namespace::new("org.rightkit.sample").map_err(|e| e.to_string())?;
        Ok(Store::open(Config::new(namespace)))
    }

    #[test]
    fn without_a_registration_licensing_is_disabled_and_nothing_is_made() -> Result<(), String> {
        let root = tempfile::tempdir().map_err(|e| e.to_string())?;
        let setup = setup(None, "1.0.0", store()?, root.path())?;
        assert!(matches!(setup, LicenseSetup::Disabled));
        assert!(!root.path().join("license").exists());
        assert!(registered_http_client(None, "Sample", "1.0.0").is_none());
        Ok(())
    }

    #[test]
    fn a_registration_configures_over_a_private_licence_directory() -> Result<(), String> {
        let root = tempfile::tempdir().map_err(|e| e.to_string())?;
        let registration = LicenseRegistration {
            app: "sample",
            host: "example.org",
            public_key: [7; 32],
        };
        let setup = setup(Some(&registration), "1.0.0", store()?, root.path())?;
        assert!(matches!(setup, LicenseSetup::Configured(_)));
        assert!(root.path().join("license").is_dir());
        assert!(registered_http_client(Some(&registration), "Sample", "1.0.0").is_some());
        Ok(())
    }
}
