//! The host's sharing identity in the OS credential store: created once, never replaced when the
//! stored item is damaged, and its certificate published to a file. The host names the item and
//! words the failures.

use std::io;
use std::path::Path;

use rightkit_credentials::{Config, Namespace, Secret, Store, WriteIntent};
use zeroize::Zeroizing;

use crate::net::ZeroizingIdentity;

/// Where the identity is kept and what a new certificate is called.
#[derive(Clone, Copy, Debug)]
pub struct Item<'a> {
    pub service: &'a str,
    pub account: &'a str,
    pub common_name: &'a str,
}

/// Why there is no identity.
#[derive(Debug)]
pub enum IdentityFailure {
    /// The OS credential store is guarded or unavailable.
    NotDurable,
    /// The stored item does not have the two-part layout.
    BadLayout,
    /// The stored certificate and key do not load.
    Damaged(io::Error),
    NotStored,
    /// The item read back is not the one just written.
    Differs,
    Credentials(rightkit_credentials::Error),
    Io(io::Error),
}

impl From<rightkit_credentials::Error> for IdentityFailure {
    fn from(error: rightkit_credentials::Error) -> Self {
        Self::Credentials(error)
    }
}

impl From<io::Error> for IdentityFailure {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// The stored identity, or a new one stored create-only; the certificate is written to `cert_path`.
pub fn load_or_create(
    item: &Item<'_>,
    cert_path: &Path,
) -> Result<ZeroizingIdentity, IdentityFailure> {
    let namespace = Namespace::new(item.service.to_string())?;
    let store = Store::open(Config::new(namespace));
    load_or_create_in(&store, item, cert_path)
}

/// [`load_or_create`] over a store the caller opened.
pub fn load_or_create_in(
    store: &Store,
    item: &Item<'_>,
    cert_path: &Path,
) -> Result<ZeroizingIdentity, IdentityFailure> {
    if !store.is_durable() {
        return Err(IdentityFailure::NotDurable);
    }
    if let Some(stored) = store.get(item.account)? {
        let (cert_der, key_der) = decode_pair(&stored)?;
        let identity =
            ZeroizingIdentity::load(cert_der, key_der).map_err(IdentityFailure::Damaged)?;
        publish_cert(cert_path, identity.cert_der())?;
        return Ok(identity);
    }
    let identity = ZeroizingIdentity::generate(item.common_name)?;
    let pair = encode_pair(identity.cert_der(), identity.key_der());
    let written = store.put(item.account, &pair, WriteIntent::CreateOnly)?;
    let stored = store.get(item.account)?.ok_or(IdentityFailure::NotStored)?;
    if written {
        if !stored.ct_eq(&pair) {
            return Err(IdentityFailure::Differs);
        }
        publish_cert(cert_path, identity.cert_der())?;
        return Ok(identity);
    }
    let (cert_der, key_der) = decode_pair(&stored)?;
    let winner = ZeroizingIdentity::load(cert_der, key_der).map_err(IdentityFailure::Damaged)?;
    publish_cert(cert_path, winner.cert_der())?;
    Ok(winner)
}

fn encode_pair(cert_der: &[u8], key_der: &[u8]) -> Secret {
    let mut bytes = Vec::with_capacity(8 + cert_der.len() + key_der.len());
    for part in [cert_der, key_der] {
        bytes.extend_from_slice(&(part.len() as u32).to_be_bytes());
        bytes.extend_from_slice(part);
    }
    Secret::from_bytes(bytes)
}

fn decode_pair(secret: &Secret) -> Result<(Vec<u8>, Zeroizing<Vec<u8>>), IdentityFailure> {
    let damaged = || IdentityFailure::BadLayout;
    let mut rest = secret.expose_bytes();
    let mut parts: [&[u8]; 2] = [&[], &[]];
    for part in &mut parts {
        let (length, tail) = rest.split_first_chunk::<4>().ok_or_else(damaged)?;
        let length = u32::from_be_bytes(*length) as usize;
        if tail.len() < length {
            return Err(damaged());
        }
        (*part, rest) = tail.split_at(length);
    }
    if !rest.is_empty() {
        return Err(damaged());
    }
    let [cert_der, key_der] = parts;
    Ok((cert_der.to_vec(), Zeroizing::new(key_der.to_vec())))
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn publish_cert(path: &Path, cert_der: &[u8]) -> io::Result<()> {
    if read_optional(path)?.is_some_and(|existing| existing == cert_der) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    rightkit_fs::atomic_write(path, cert_der).map_err(|e| io::Error::other(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rightkit_credentials::{
        Backend, Config, Interaction, Namespace, Result as StoreResult, Secret, Store,
    };
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

    const ITEM: Item<'_> = Item {
        service: "test.send-identity",
        account: "identity-v1",
        common_name: "Test",
    };

    /// An in-process credential store; the real one is never opened.
    #[derive(Default)]
    struct MemoryBackend {
        items: Mutex<HashMap<(String, String), Secret>>,
        durable: bool,
    }

    impl MemoryBackend {
        fn simulating_durable() -> Self {
            Self {
                durable: true,
                ..Self::default()
            }
        }

        fn items(&self) -> MutexGuard<'_, HashMap<(String, String), Secret>> {
            self.items.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    fn key(ns: &Namespace, account: &str) -> (String, String) {
        (format!("{ns:?}"), account.to_string())
    }

    impl Backend for MemoryBackend {
        fn name(&self) -> &'static str {
            "test-memory"
        }
        fn durable(&self) -> bool {
            self.durable
        }
        fn get(
            &self,
            ns: &Namespace,
            account: &str,
            _: Interaction,
        ) -> StoreResult<Option<Secret>> {
            Ok(self.items().get(&key(ns, account)).cloned())
        }
        fn exists(&self, ns: &Namespace, account: &str, _: Interaction) -> StoreResult<bool> {
            Ok(self.items().contains_key(&key(ns, account)))
        }
        fn set(
            &self,
            ns: &Namespace,
            account: &str,
            secret: &Secret,
            _: Interaction,
        ) -> StoreResult<()> {
            self.items().insert(key(ns, account), secret.clone());
            Ok(())
        }
        fn add_if_absent(
            &self,
            ns: &Namespace,
            account: &str,
            secret: &Secret,
            _: Interaction,
        ) -> StoreResult<bool> {
            let mut items = self.items();
            let id = key(ns, account);
            if items.contains_key(&id) {
                return Ok(false);
            }
            items.insert(id, secret.clone());
            Ok(true)
        }
        fn delete(&self, ns: &Namespace, account: &str, _: Interaction) -> StoreResult<bool> {
            Ok(self.items().remove(&key(ns, account)).is_some())
        }
    }

    /// A private scratch folder under the temp dir, removed on drop.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("send-identity-{name}-{}", std::process::id()));
            std::fs::remove_dir_all(&dir).unwrap_or_default();
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap_or_default();
        }
    }

    fn store(backend: &Arc<MemoryBackend>) -> Store {
        let namespace = Namespace::new(ITEM.service.to_string()).unwrap();
        let backend: Arc<dyn Backend> = backend.clone();
        Store::open(Config::new(namespace).backend(backend))
    }

    #[test]
    fn a_damaged_stored_identity_is_an_error_never_replaced() {
        let dir = Scratch::new("damaged");
        // A damaged stored item is an error, never a new identity.
        let broken = Arc::new(MemoryBackend::simulating_durable());
        store(&broken).set_str(ITEM.account, "not a pair").unwrap();
        assert!(load_or_create_in(&store(&broken), &ITEM, &dir.path().join("cert.der")).is_err());
        assert_eq!(
            store(&broken)
                .get(ITEM.account)
                .unwrap()
                .unwrap()
                .expose_bytes(),
            b"not a pair"
        );
    }

    #[test]
    fn a_store_that_is_not_durable_is_an_error_and_racing_callers_share_one_identity() {
        let volatile = Arc::new(MemoryBackend::default());
        let dir = Scratch::new("race");
        assert!(load_or_create_in(&store(&volatile), &ITEM, &dir.path().join("cert.der")).is_err());
        assert!(!dir.path().join("cert.der").exists());

        let backend = Arc::new(MemoryBackend::simulating_durable());
        let path = dir.path().to_path_buf();
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let (backend, path) = (backend.clone(), path.clone());
                std::thread::spawn(move || {
                    load_or_create_in(&store(&backend), &ITEM, &path.join("cert.der"))
                        .unwrap()
                        .fingerprint()
                        .to_string()
                })
            })
            .collect();
        let prints: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(prints.windows(2).all(|pair| pair[0] == pair[1]));
        assert!(dir.path().join("cert.der").exists());
        assert!(!dir.path().join("key.der").exists());
    }
}
