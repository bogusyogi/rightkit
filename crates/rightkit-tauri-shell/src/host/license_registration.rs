//! The licence client and first-party HTTP client of an app from its registration (feature `license`).
//!
//! An app that is not registered yet passes `None`: licensing is then [`LicenseSetup::Disabled`] (no network,
//! `mode: disabled`), nothing is created on disk and there is no HTTP client.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use rightkit_credentials::Store;
use rightkit_device::{credentials::CredentialStore, DeviceService};
use rightkit_license::{
    DeviceIdError, DeviceIdSource, LicenseClient, LicenseClientConfig, LicenseSetup,
};

/// What an app needs to license: the appKey the licence service knows, its brand host and the Ed25519 key that
/// verifies its tokens.
#[derive(Debug, Clone, Copy)]
pub struct LicenseRegistration {
    pub app: &'static str,
    pub host: &'static str,
    pub public_key: [u8; 32],
}

impl LicenseRegistration {
    /// The registration of a build that is given its brand host and signer key at compile time
    /// (`option_env!` values, never IPC or the launch environment). `None`, so licensing stays
    /// disabled, when the host is missing or blank, or the key is not 64 hex digits or is all
    /// zeroes. The host is a bare name: no scheme, port or path.
    pub fn from_build_values(
        app: &'static str,
        host: Option<&'static str>,
        public_key_hex: Option<&str>,
    ) -> Option<Self> {
        let host = host.map(str::trim).filter(|host| !host.is_empty())?;
        let public_key = <[u8; 32]>::try_from(rightkit_fs::digest::unhex(public_key_hex?)?).ok()?;
        (public_key != [0; 32]).then_some(Self {
            app,
            host,
            public_key,
        })
    }
}

/// The per-install device identity, opened on first use. A credential store that cannot be opened
/// fails the licence calls that need the id, never the host's start; the next call tries again.
struct DeviceOnFirstUse {
    store: Store,
    account: String,
    service: Mutex<Option<DeviceService<CredentialStore>>>,
}

impl DeviceOnFirstUse {
    fn new(store: Store, account: &str) -> Self {
        Self {
            store,
            account: account.to_owned(),
            service: Mutex::new(None),
        }
    }

    fn with_service<T>(
        &self,
        read: impl FnOnce(&DeviceService<CredentialStore>) -> Result<T, DeviceIdError>,
    ) -> Result<T, DeviceIdError> {
        let mut slot = self.service.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            *slot = CredentialStore::new(self.store.clone(), self.account.as_str())
                .ok()
                .map(DeviceService::new);
        }
        let service = slot.as_ref().ok_or(DeviceIdError)?;
        read(service)
    }
}

impl DeviceIdSource for DeviceOnFirstUse {
    fn device_id(&self) -> Result<String, DeviceIdError> {
        self.with_service(|service| service.device_id())
    }

    fn device_id_hash(&self) -> Result<String, DeviceIdError> {
        self.with_service(|service| service.device_id_hash())
    }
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
    let device = Arc::new(DeviceOnFirstUse::new(store.clone(), device_account));
    let setup = setup(registration, app_version, store, data_root)?;
    LicenseClient::new(setup, device).map_err(|e| e.to_string())
}

/// [`registered_license_client`], except that a `store` under the credential guard is treated as
/// unregistered: licensing is [`LicenseSetup::Disabled`] instead of configured over a store that
/// refuses the client's reads and writes.
pub fn registered_license_client_unless_guarded(
    registration: Option<&LicenseRegistration>,
    app_version: &str,
    store: Store,
    device_account: &str,
    data_root: &Path,
) -> Result<LicenseClient, String> {
    let registration = registration.filter(|_| !store.guard_active());
    registered_license_client(registration, app_version, store, device_account, data_root)
}

/// The HTTP client of a registered app: first-party to the licence host, HTTPS only, with the shared timeouts,
/// bounded bodies and retry policy of `rightkit_http`. It sends `<product>/<app_version>` as its user agent.
pub fn registered_http_client(
    registration: Option<&LicenseRegistration>,
    product: &str,
    app_version: &str,
) -> Option<rightkit_http::Client> {
    let registration = registration?;
    let mut config = rightkit_http::ClientConfig::first_party(vec![registration.host.to_owned()]);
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
    fn build_values_register_only_with_a_host_and_a_real_key() {
        let key = "0A".repeat(32);
        let made = LicenseRegistration::from_build_values("sample", Some(" a.org "), Some(&key));
        assert_eq!(
            made.map(|made| (made.host, made.public_key)),
            Some(("a.org", [10; 32]))
        );
        let zeroes = "0".repeat(64);
        for (host, key) in [
            (None, Some(key.as_str())),
            (Some("  "), Some(key.as_str())),
            (Some("a.org"), None),
            (Some("a.org"), Some("0a0a")),
            (Some("a.org"), Some(zeroes.as_str())),
        ] {
            assert!(LicenseRegistration::from_build_values("sample", host, key).is_none());
        }
    }

    #[test]
    fn a_device_store_that_cannot_be_opened_fails_the_call_not_the_start() -> Result<(), String> {
        let root = tempfile::tempdir().map_err(|e| e.to_string())?;
        // An empty account is refused when the device store is opened.
        registered_license_client(None, "1.0.0", store()?, "", root.path())?;
        assert!(DeviceOnFirstUse::new(store()?, "").device_id().is_err());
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
