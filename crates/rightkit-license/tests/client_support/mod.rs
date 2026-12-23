#![allow(dead_code)]
//! Shared fixtures of the native-client tests that need no server: a fault-injecting credential
//! backend, and a wired `LicenseClient` whose licence comes from a stored record instead of an
//! activation. No test may reach the network: a removal is only run on a record that holds
//! neither an activation token nor a lease, because freeing a seat is a server call.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rightkit_credentials::{
    Backend, ConditionalDelete, Config, Error, Interaction, Namespace, Result as CredResult,
    Secret, Store,
};
use rightkit_license::{
    AccountClientConfig, AccountSessionClient, DeviceIdError, DeviceIdSource, LicenseClient,
    LicenseClientConfig, LicenseSetup, SecretString,
};
use serde_json::Value;
use tempfile::TempDir;

#[path = "../common/mod.rs"]
pub mod common;

pub const APP: &str = common::APP;
pub const DEVICE: &str = common::DEVICE;
pub const DEVICE_HASH: &str = "hash-of-dev-1";
/// Reserved for examples (RFC 2606): it resolves nowhere.
pub const HOST: &str = "licence-test.example";
pub const ACCOUNT: &str = "license-record";
pub const MARKER: &str = "license-record.rotation-pending";
pub const ACTIVATION: &str = "SENTINEL_ACTIVATION_TOKEN";
/// The licence id inside every token.
pub const LICENSE_ID: &str = "lic_9f8e7d6c";
pub const OWNER_EMAIL: &str = "owner@example.com";
/// The credential account of the account session item.
pub const SESSION_ACCOUNT: &str = "account-session";

pub fn now() -> i64 {
    rightkit_license::system_now_unix().unwrap()
}

/// A term token valid now, for the fixture device.
pub fn good_claims() -> common::Claims {
    let mut claims = common::Claims::term(now() - 100, now() + 3600);
    claims.id = LICENSE_ID;
    claims
}

/// The record an older `@rightkit/license` client stored: no `rkv`, no revision.
pub fn bare_text(token: &str) -> String {
    format!(
        r#"{{"status":"active","deviceId":"{DEVICE}","activationToken":"{ACTIVATION}","signedToken":"{token}","licenseId":"{LICENSE_ID}"}}"#
    )
}

/// [`bare_text`] with nothing to give back to the server.
pub fn bare_text_without_activation(token: &str) -> String {
    format!(
        r#"{{"status":"active","deviceId":"{DEVICE}","signedToken":"{token}","licenseId":"{LICENSE_ID}"}}"#
    )
}

/// An in-memory credential backend with injectable delay and failure.
#[derive(Default)]
pub struct TestBackend {
    items: Mutex<HashMap<String, Secret>>,
    /// Sleep this long inside the NEXT write of a PRIMARY item (not the marker), once.
    pub primary_set_delay_ms: AtomicU64,
    /// Fail every write of a primary item with a backend error (nothing is written).
    pub fail_primary_set: AtomicBool,
    /// Fail every conditional delete (marker removal) with nothing changed.
    pub fail_marker_delete: AtomicBool,
    pub primary_sets: AtomicUsize,
    /// Every read answers "access denied" (a locked or refused credential store).
    pub deny_get: AtomicBool,
    /// Every write of a primary item answers "access denied" (nothing is written).
    pub deny_set: AtomicBool,
}

fn is_marker(account: &str) -> bool {
    account.ends_with(".rotation-pending")
}

impl TestBackend {
    pub fn text(&self, account: &str) -> Option<String> {
        self.items
            .lock()
            .unwrap()
            .get(account)
            .map(|s| s.expose_str().unwrap().to_string())
    }

    pub fn put_text(&self, account: &str, text: &str) {
        self.items
            .lock()
            .unwrap()
            .insert(account.to_string(), Secret::from_string(text));
    }

    pub fn remove(&self, account: &str) {
        self.items.lock().unwrap().remove(account);
    }

    /// The parsed envelope of the licence item.
    pub fn envelope(&self) -> Option<Value> {
        self.text(ACCOUNT)
            .map(|t| serde_json::from_str(&t).unwrap())
    }
}

impl Backend for TestBackend {
    fn name(&self) -> &'static str {
        "licence-test"
    }
    fn get(&self, _: &Namespace, account: &str, _: Interaction) -> CredResult<Option<Secret>> {
        if self.deny_get.load(SeqCst) {
            return Err(Error::Denied);
        }
        Ok(self.items.lock().unwrap().get(account).cloned())
    }
    fn exists(&self, _: &Namespace, account: &str, _: Interaction) -> CredResult<bool> {
        Ok(self.items.lock().unwrap().contains_key(account))
    }
    fn set(&self, _: &Namespace, account: &str, secret: &Secret, _: Interaction) -> CredResult<()> {
        if !is_marker(account) {
            self.primary_sets.fetch_add(1, SeqCst);
            let delay = self.primary_set_delay_ms.swap(0, SeqCst);
            if delay > 0 {
                std::thread::sleep(Duration::from_millis(delay));
            }
            if self.fail_primary_set.load(SeqCst) {
                return Err(Error::Backend { op: "set", code: 5 });
            }
            if self.deny_set.load(SeqCst) {
                return Err(Error::Denied);
            }
        }
        self.items
            .lock()
            .unwrap()
            .insert(account.to_string(), secret.clone());
        Ok(())
    }
    fn add_if_absent(
        &self,
        _: &Namespace,
        account: &str,
        secret: &Secret,
        _: Interaction,
    ) -> CredResult<bool> {
        let mut items = self.items.lock().unwrap();
        if items.contains_key(account) {
            return Ok(false);
        }
        items.insert(account.to_string(), secret.clone());
        Ok(true)
    }
    fn delete(&self, _: &Namespace, account: &str, _: Interaction) -> CredResult<bool> {
        Ok(self.items.lock().unwrap().remove(account).is_some())
    }
    fn delete_if_equals(
        &self,
        _: &Namespace,
        account: &str,
        expected: &Secret,
        _: Interaction,
    ) -> CredResult<ConditionalDelete> {
        if self.fail_marker_delete.load(SeqCst) {
            return Err(Error::Backend {
                op: "delete",
                code: 5,
            });
        }
        let mut items = self.items.lock().unwrap();
        match items.get(account) {
            None => Ok(ConditionalDelete::Absent),
            Some(current) if current.ct_eq(expected) => {
                items.remove(account);
                Ok(ConditionalDelete::Deleted)
            }
            Some(_) => Ok(ConditionalDelete::Changed),
        }
    }
}

pub struct FixedDevice;

impl DeviceIdSource for FixedDevice {
    fn device_id(&self) -> Result<String, DeviceIdError> {
        Ok(DEVICE.to_string())
    }
    fn device_id_hash(&self) -> Result<String, DeviceIdError> {
        Ok(DEVICE_HASH.to_string())
    }
}

pub struct Fixture {
    pub dir: TempDir,
    pub backend: Arc<TestBackend>,
    pub store: Store,
    pub config: LicenseClientConfig,
}

impl Fixture {
    pub fn license_dir(&self) -> PathBuf {
        self.dir.path().join("license")
    }

    pub fn clock_path(&self) -> PathBuf {
        self.license_dir().join("clock.json")
    }

    /// A new client over the same directory and store (another "process").
    pub fn client(&self) -> LicenseClient {
        self.client_with(|config| config)
    }

    /// A client built from a modified copy of the configuration.
    pub fn client_with(
        &self,
        change: impl FnOnce(LicenseClientConfig) -> LicenseClientConfig,
    ) -> LicenseClient {
        LicenseClient::new(
            LicenseSetup::configured(change(self.config.clone())),
            Arc::new(FixedDevice),
        )
        .unwrap()
    }

    /// An account client built from a modified copy of its configuration.
    pub fn account_client_with(
        &self,
        change: impl FnOnce(AccountClientConfig) -> AccountClientConfig,
    ) -> AccountSessionClient {
        AccountSessionClient::new(
            change(AccountClientConfig::new(&self.config, self.store.clone())),
            self.client(),
        )
        .unwrap()
    }

    pub fn account_lock_path(&self) -> PathBuf {
        self.license_dir().join("account").join("account.lock")
    }

    /// Makes `client` hold an active licence, and returns its signed token.
    pub fn license(&self, client: &LicenseClient) -> String {
        let token = good_claims().token();
        client
            .import_legacy_json(SecretString::new(bare_text(&token)))
            .unwrap();
        token
    }

    /// [`license`](Self::license), but one that can be removed without a server call.
    pub fn removable_license(&self, client: &LicenseClient) -> String {
        let token = good_claims().token();
        client
            .import_legacy_json(SecretString::new(bare_text_without_activation(&token)))
            .unwrap();
        token
    }

    /// A marker as a crashed writer would leave it.
    pub fn leave_marker(&self, text: &str) {
        let store = self
            .store
            .with_rotation_lock_dir(self.license_dir().join("rotation"));
        assert!(store
            .begin_rotation(ACCOUNT, &Secret::from_string(text))
            .unwrap());
    }
}

pub fn fixture() -> Fixture {
    fixture_with(Duration::from_secs(5))
}

/// `store_timeout` is the credential store's per-call timeout.
pub fn fixture_with(store_timeout: Duration) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let backend = Arc::new(TestBackend::default());
    let store = Store::open(
        Config::new(Namespace::new("rk-license-test").unwrap())
            .backend(backend.clone())
            .timeout(store_timeout),
    );
    assert!(
        !store.guard_active(),
        "a credential guard variable replaced the test store"
    );
    let config = LicenseClientConfig::new(
        APP,
        HOST,
        "1.0.0",
        common::pubkey(),
        store.clone(),
        dir.path().join("license"),
    )
    .unwrap();
    Fixture {
        dir,
        backend,
        store,
        config,
    }
}
