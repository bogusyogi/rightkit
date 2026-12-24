//! The native licence client of an app that is given its product values through the credential store
//! instead of at build time. A value that is missing or malformed leaves the client disabled.

use std::path::PathBuf;
use std::sync::Arc;

use rightkit_credentials::{Config, Namespace, Secret, Store};
use rightkit_license::{DeviceIdSource, LicenseClient, LicenseClientConfig, LicenseSetup};

pub struct StoredLicenseSpec {
    /// Credential-store namespace of the values and of the licence record.
    pub service: &'static str,
    /// Account of the Ed25519 signer key: 32 raw bytes or 64 hex digits.
    pub key_account: &'static str,
    pub app_account: &'static str,
    pub host_account: &'static str,
    /// Account of the licence record.
    pub record_account: &'static str,
    pub version: &'static str,
    pub license_dir: PathBuf,
}

fn read(store: &Store, account: &str) -> Result<Secret, &'static str> {
    match store.get(account) {
        Ok(Some(secret)) if !secret.is_empty() => Ok(secret),
        Ok(_) => Err("absent"),
        Err(_) => Err("unreadable"),
    }
}

fn public_key(bytes: &[u8]) -> Option<[u8; 32]> {
    if let Ok(raw) = <[u8; 32]>::try_from(bytes) {
        return Some(raw);
    }
    rightkit_fs::digest::unhex(std::str::from_utf8(bytes).ok()?.trim())?
        .try_into()
        .ok()
}

fn text(secret: &Secret) -> Option<String> {
    Some(secret.expose_str().ok()?.trim().to_owned())
}

impl StoredLicenseSpec {
    fn setup(self) -> Result<LicenseSetup, &'static str> {
        let namespace = Namespace::new(self.service).map_err(|_| "namespace")?;
        let store = Store::open(Config::new(namespace));
        let key = public_key(read(&store, self.key_account)?.expose_bytes())
            .ok_or("signer_key_malformed")?;
        let app = text(&read(&store, self.app_account)?).ok_or("app_id_malformed")?;
        let host = text(&read(&store, self.host_account)?)
            .ok_or("host_malformed")?
            .to_ascii_lowercase();
        let config =
            LicenseClientConfig::new(app, host, self.version, key, store, self.license_dir)
                .map_err(|_| "inputs_rejected")?
                .with_account(self.record_account);
        Ok(LicenseSetup::configured(config))
    }

    /// `not_configured` hears why the client is disabled, as a short code.
    pub fn client(
        self,
        device: Arc<dyn DeviceIdSource>,
        not_configured: impl FnOnce(&'static str),
    ) -> Result<LicenseClient, String> {
        let setup = self.setup().unwrap_or_else(|reason| {
            not_configured(reason);
            LicenseSetup::Disabled
        });
        LicenseClient::new(setup, device).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_signer_key_is_raw_bytes_or_hex() {
        assert_eq!(public_key(&[7; 32]), Some([7; 32]));
        assert_eq!(
            public_key(format!(" {}\n", "0A".repeat(32)).as_bytes()),
            Some([10; 32])
        );
        assert_eq!(public_key(b"0a0a"), None);
        assert_eq!(public_key("zz".repeat(32).as_bytes()), None);
    }
}
