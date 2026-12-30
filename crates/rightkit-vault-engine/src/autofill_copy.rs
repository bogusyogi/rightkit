//! The sealed copy of the vault that a macOS AutoFill extension reads from the app's App Group container,
//! plus optional synchronization of the vault root key into the shared Data Protection Keychain access group
//! (behind Touch ID, or the login password where there is no fingerprint) so the extension can open the copy without
//! asking for the master password. The key is written only while device unlock is turned on.
//!
//! The copy is the vault as it is stored, sealed: no key is written to the App Group file. The engine is the
//! copy's one writer. It looks every [`EVERY`] while it runs and writes only when the vault changed; a locked
//! vault leaves the last copy where it is, and a vault that is gone takes its copy and synced root key with it.
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use rightkit_password_vault::engine::{EngineUse, JobResult, VaultHandle};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::window::WindowModule;
use crate::{lock, refuse, vault_error, Slot};

/// How often the engine looks for a change.
pub const EVERY: Duration = Duration::from_secs(5);

/// Where a macOS App Group keeps `file` for the person whose home folder is `home`.
pub fn group_container_file(home: &Path, group: &str, file: &str) -> PathBuf {
    home.join("Library/Group Containers").join(group).join(file)
}

/// How the person asked for this device to open without the master password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Fingerprint,
    LoginPassword,
}

/// Synchronizes the vault root key into the shared Keychain access group read by the AutoFill extension.
pub trait AutofillKeySync: Send + Sync {
    /// Whether the person turned device unlock on for this vault, and how. `None`: the key is not written, and one
    /// written earlier is removed.
    fn enrolled(&self, _vault_file: &Path, _account: &str) -> Option<Presence> {
        Some(Presence::Fingerprint)
    }
    /// Stores the key behind `presence`.
    fn store_root_key_for(&self, key: &[u8; 32], _presence: Presence) -> Result<(), String> {
        self.store_root_key(key)
    }
    fn store_root_key(&self, key: &[u8; 32]) -> Result<(), String>;
    fn remove_root_key(&self) -> Result<(), String>;
}

pub struct AutofillCopy {
    target: PathBuf,
    /// The vault file: when it is gone, so is the copy.
    source: PathBuf,
    vault: Slot,
    written: std::sync::Mutex<Option<[u8; 32]>>,
    key_sync: Option<Arc<dyn AutofillKeySync>>,
    synced_key: std::sync::Mutex<Option<(Presence, [u8; 32])>>,
    /// The key was removed because device unlock is off, so it is not removed every few seconds.
    cleared: std::sync::atomic::AtomicBool,
    backed_up: std::sync::OnceLock<Arc<dyn Fn() -> bool + Send + Sync>>,
}

impl AutofillCopy {
    pub fn new(source: PathBuf, target: PathBuf) -> Arc<AutofillCopy> {
        Self::new_with_key_sync(source, target, None)
    }

    pub fn new_with_key_sync(
        source: PathBuf,
        target: PathBuf,
        key_sync: Option<Arc<dyn AutofillKeySync>>,
    ) -> Arc<AutofillCopy> {
        Arc::new(AutofillCopy {
            target,
            source,
            vault: Slot::default(),
            written: std::sync::Mutex::new(None),
            key_sync,
            synced_key: std::sync::Mutex::new(None),
            cleared: Default::default(),
            backed_up: std::sync::OnceLock::new(),
        })
    }

    /// Reports whether the vault is synced, so the copy carries it and the extension's passkeys report the same
    /// WebAuthn backup state as the app's.
    pub fn serve_backup_state(&self, is_backed_up: Arc<dyn Fn() -> bool + Send + Sync>) {
        self.backed_up.get_or_init(|| is_backed_up);
    }

    /// The empty file beside the copy that stands for the vault's own sync state (`<vault>.sync`).
    fn marker(&self) -> PathBuf {
        let mut name = self.target.as_os_str().to_os_string();
        name.push(".sync");
        name.into()
    }

    /// Brings the copy (and optional shared-Keychain root key) up to date. Returns whether anything changed.
    pub fn refresh(&self) -> JobResult<bool> {
        let mut written = lock(&self.written);
        if !self.source.exists() {
            *written = None;
            let mut synced_key = lock(&self.synced_key);
            let mut removed_key = false;
            if let Some(sync) = &self.key_sync {
                if synced_key.take().is_some() {
                    let _ = sync.remove_root_key();
                    removed_key = true;
                } else {
                    let _ = sync.remove_root_key();
                }
            }
            let removed_file = match std::fs::remove_file(&self.target) {
                Ok(()) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => return Err(refuse("autofill_copy", e.to_string())),
            };
            match std::fs::remove_file(self.marker()) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(refuse("autofill_copy", e.to_string()))
                }
                _ => {}
            }
            return Ok(removed_file || removed_key);
        }
        // The engine's own work: it goes on while either surface holds the keys.
        let handle = self.vault.get()?;
        let (account, snapshot) = handle.as_engine(EngineUse::AutofillCopy, || {
            handle.access().with(|vault| {
                let account = vault.account().to_string();
                if !vault.is_unlocked() {
                    return Ok((account, None));
                }
                let bytes = vault.to_bytes().map_err(vault_error)?;
                let root_key = if self.key_sync.is_some() {
                    Some(vault.export_root_key().map_err(vault_error)?)
                } else {
                    None
                };
                Ok((account, Some((bytes, root_key))))
            })
        })?;
        // Device unlock turned off takes the key with it at once, open vault or not.
        let mut changed = false;
        let mut presence = None;
        if let Some(sync) = &self.key_sync {
            presence = sync.enrolled(&self.source, &account);
            if presence.is_some() {
                self.cleared.store(false, Ordering::SeqCst);
            } else {
                *lock(&self.synced_key) = None;
                if !self.cleared.load(Ordering::SeqCst) {
                    sync.remove_root_key()
                        .map_err(|e| refuse("autofill_keychain", e))?;
                    self.cleared.store(true, Ordering::SeqCst);
                    changed = true;
                }
            }
        }
        let Some((bytes, root_key)) = snapshot else {
            return Ok(changed);
        };
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        if *written != Some(digest) || !self.target.exists() {
            if let Some(folder) = self.target.parent() {
                rightkit_fs::ensure_private_dir(folder)
                    .map_err(|e| refuse("autofill_copy", e.to_string()))?;
            }
            rightkit_fs::atomic_write_private(&self.target, &bytes)
                .map_err(|e| refuse("autofill_copy", e.to_string()))?;
            *written = Some(digest);
            changed = true;
        }
        // Written once and kept: a passkey's backup state is only ever raised.
        let marker = self.marker();
        if self.backed_up.get().is_some_and(|check| check()) && !marker.exists() {
            rightkit_fs::atomic_write_private(&marker, &[])
                .map_err(|e| refuse("autofill_copy", e.to_string()))?;
            changed = true;
        }
        if let (Some(sync), Some(key), Some(presence)) = (&self.key_sync, root_key, presence) {
            let key_bytes = key.expose();
            let key_digest: [u8; 32] = Sha256::digest(key_bytes).into();
            let mut synced_key = lock(&self.synced_key);
            if *synced_key != Some((presence, key_digest)) {
                sync.store_root_key_for(key_bytes, presence)
                    .map_err(|e| refuse("autofill_keychain", e))?;
                *synced_key = Some((presence, key_digest));
                changed = true;
            }
        }
        Ok(changed)
    }

    /// Keeps the copy current until the process ends. `notice` is told the first time it cannot.
    pub fn keep_current(self: &Arc<Self>, notice: fn(&str)) -> Result<(), String> {
        let copy = Arc::clone(self);
        std::thread::Builder::new()
            .name("rightkit-autofill-copy".into())
            .spawn(move || {
                let mut told = false;
                loop {
                    std::thread::sleep(EVERY);
                    match copy.refresh() {
                        Ok(_) => told = false,
                        Err(e) if e.code == "locked" => {}
                        Err(e) if !told => {
                            notice(&format!(
                                "the AutoFill copy could not be written: {}",
                                e.code
                            ));
                            told = true;
                        }
                        Err(_) => {}
                    }
                }
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// Only the vault is taken from the window's command set.
impl WindowModule for AutofillCopy {
    fn methods(&self) -> &'static [&'static str] {
        &[]
    }

    fn call(&self, _method: &str, _params: &Value) -> JobResult<Value> {
        Err(refuse("unknown_method", "unknown method"))
    }

    fn attach(&self, handle: VaultHandle) {
        self.vault.set(handle);
    }
}
