//! An in-memory credential store for tests: a `Store` over a map in this process. It never
//! reaches the OS keychain, a file or the network.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rightkit_credentials::{
    Backend, Config, Interaction, Namespace, Result as CredResult, Secret, Store,
};

use crate::credentials::CredentialSource;

/// The temp dir with links resolved off Windows: on macOS `/var` is a link, which
/// `StateDir::open_shared` refuses.
pub fn test_temp_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir();
    if cfg!(windows) {
        dir
    } else {
        dir.canonicalize().unwrap_or(dir)
    }
}

/// `request` with a token that this program's consent check accepts.
pub fn approved(mut request: serde_json::Value) -> serde_json::Value {
    let _ = crate::host::approval::set_consent_check(|_, _, _, _, request| {
        if request["approval_token"] == "good" {
            return Ok(());
        }
        Err(crate::GenError::new(
            "approval_invalid",
            "not the app's token",
        ))
    });
    request["approval_token"] = "good".into();
    request["approval_nonce"] = "n".into();
    request
}

#[derive(Default)]
pub(crate) struct MemBackend {
    items: Mutex<HashMap<String, Vec<u8>>>,
}

impl Backend for MemBackend {
    fn name(&self) -> &'static str {
        "test-memory"
    }
    fn get(&self, _: &Namespace, account: &str, _: Interaction) -> CredResult<Option<Secret>> {
        let items = self.items.lock().unwrap();
        Ok(items.get(account).map(|b| Secret::from_bytes(b.clone())))
    }
    fn exists(&self, _: &Namespace, account: &str, _: Interaction) -> CredResult<bool> {
        Ok(self.items.lock().unwrap().contains_key(account))
    }
    fn set(&self, _: &Namespace, account: &str, secret: &Secret, _: Interaction) -> CredResult<()> {
        self.items
            .lock()
            .unwrap()
            .insert(account.to_string(), secret.expose_bytes().to_vec());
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
        items.insert(account.to_string(), secret.expose_bytes().to_vec());
        Ok(true)
    }
    fn delete(&self, _: &Namespace, account: &str, _: Interaction) -> CredResult<bool> {
        Ok(self.items.lock().unwrap().remove(account).is_some())
    }
}

/// A credential source over one in-memory store (service: the host app identifier).
pub struct MemCreds {
    store: Store,
}

impl std::fmt::Debug for MemCreds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemCreds(in-memory store)")
    }
}

impl Default for MemCreds {
    fn default() -> Self {
        Self::new()
    }
}

impl MemCreds {
    pub fn new() -> Self {
        let ns = Namespace::new(crate::credentials::service()).expect("fixed service");
        Self {
            store: Store::open(Config::new(ns).backend(Arc::new(MemBackend::default()))),
        }
    }
}

impl CredentialSource for MemCreds {
    fn store(&self) -> &Store {
        &self.store
    }
}
