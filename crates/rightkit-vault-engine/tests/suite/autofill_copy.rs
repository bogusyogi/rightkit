//! The AutoFill copy over a real vault.
use std::sync::Arc;

use rightkit_password_vault::engine::{
    AgentHook, Caller, CommandSet, DeviceKeyStore, JobError, JobResult, Sink, VaultAccess,
    VaultCommands,
};
use rightkit_password_vault::{KdfParams, Vault};
use rightkit_vault_engine::autofill_copy::{
    group_container_file, AutofillCopy, AutofillKeySync, Presence,
};
use rightkit_vault_engine::hook;
use serde_json::{json, Value};
use zeroize::Zeroizing;

#[derive(Default)]
struct Keys(std::sync::Mutex<Option<Vec<u8>>>);

impl DeviceKeyStore for Keys {
    fn load(&self) -> Result<Option<Zeroizing<Vec<u8>>>, String> {
        Ok(self
            .0
            .lock()
            .map_err(|e| e.to_string())?
            .clone()
            .map(Zeroizing::new))
    }

    fn save(&self, key: &[u8]) -> Result<(), String> {
        *self.0.lock().map_err(|e| e.to_string())? = Some(key.to_vec());
        Ok(())
    }
}

struct NoAgent;

impl AgentHook for NoAgent {
    fn call(&self, _: &Caller<'_>, _: &str, _: &Value, _: &VaultAccess<'_>) -> JobResult<Value> {
        Err(JobError::new("unknown_method", "no agent"))
    }
}

#[test]
fn the_copy_follows_the_vault_holds_no_plain_text_and_goes_with_it() {
    let dir = std::env::temp_dir().join(format!("rk-autofill-{}", std::process::id()));
    let _removed = std::fs::remove_dir_all(&dir).is_ok();
    assert!(std::fs::create_dir_all(&dir).is_ok());
    let source = dir.join("vault");
    let target = group_container_file(&dir, "TEAM.group.example", "autofill-vault.rkpv");
    assert!(target.ends_with("Library/Group Containers/TEAM.group.example/autofill-vault.rkpv"));
    let copy = AutofillCopy::new(source.clone(), target.clone());
    let vault = VaultCommands::new(
        source.clone(),
        KdfParams::minimum(),
        Box::new(Keys::default()),
    )
    .with_agent(hook(copy.clone(), Arc::new(NoAgent)));
    let sink: Sink = Arc::new(|_| {});
    let run = |method: &str, params: Value| vault.call(method, &params, false, &sink).ok();

    assert_eq!(copy.refresh().ok(), Some(false), "no vault, no copy");
    assert!(run(
        "vault.create",
        json!({ "account_id": "made-up-account", "password": "made-up test passphrase 41" })
    )
    .is_some());
    assert_eq!(copy.refresh().ok(), Some(true));
    assert_eq!(copy.refresh().ok(), Some(false), "nothing changed");

    let id = run("vault.collections", json!({}))
        .map(|v| v["collections"][0]["id"].clone())
        .unwrap_or_default();
    let saved = run(
        "vault.save",
        json!({ "collection": id, "kind": "login", "title": "Made up title", "username": "u",
            "origins": ["https://shop.example"], "secrets": { "password": "made-up-secret-9" } }),
    );
    assert!(saved.is_some());
    assert_eq!(copy.refresh().ok(), Some(true));
    let bytes = std::fs::read(&target).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("made-up-secret-9") && !text.contains("Made up title"));
    let opened = Vault::open(&target).and_then(|mut v| {
        v.unlock("made-up test passphrase 41")?;
        Ok(v.list()?.len())
    });
    assert_eq!(opened.ok(), Some(1));

    let marker = target.with_extension("rkpv.sync");
    assert!(!marker.exists(), "an unsynced vault says nothing");
    copy.serve_backup_state(Arc::new(|| true));
    assert_eq!(copy.refresh().ok(), Some(true));
    assert!(marker.is_file(), "the copy of a synced vault says so");
    assert_eq!(copy.refresh().ok(), Some(false));

    assert!(run("vault.lock", json!({})).is_some());
    assert_eq!(
        copy.refresh().ok(),
        Some(false),
        "a locked vault keeps its copy"
    );
    assert!(target.exists());
    assert!(std::fs::remove_file(&source).is_ok());
    assert_eq!(copy.refresh().ok(), Some(true));
    assert!(!target.exists());
    assert!(!marker.exists());
    let _removed = std::fs::remove_dir_all(&dir).is_ok();
}

#[derive(Default)]
struct MemoryKeySync {
    key: std::sync::Mutex<Option<[u8; 32]>>,
    stores: std::sync::atomic::AtomicUsize,
    removals: std::sync::atomic::AtomicUsize,
}

/// The same stand-in, with device unlock turned on or off.
#[derive(Default)]
struct Switched {
    inner: MemoryKeySync,
    on: std::sync::atomic::AtomicBool,
}

impl AutofillKeySync for Switched {
    fn enrolled(&self, _vault_file: &std::path::Path, _account: &str) -> Option<Presence> {
        self.on
            .load(std::sync::atomic::Ordering::SeqCst)
            .then_some(Presence::Fingerprint)
    }

    fn store_root_key(&self, key: &[u8; 32]) -> Result<(), String> {
        self.inner.store_root_key(key)
    }

    fn remove_root_key(&self) -> Result<(), String> {
        self.inner.remove_root_key()
    }
}

#[test]
fn turning_device_unlock_off_removes_the_key_while_the_window_is_locked() {
    let dir = std::env::temp_dir().join(format!("rk-autofill-off-{}", std::process::id()));
    let _removed = std::fs::remove_dir_all(&dir).is_ok();
    assert!(std::fs::create_dir_all(&dir).is_ok());
    let source = dir.join("vault");
    let target = group_container_file(&dir, "TEAM.group.example", "autofill-vault.rkpv");
    let key_sync = Arc::new(Switched::default());
    key_sync.on.store(true, std::sync::atomic::Ordering::SeqCst);
    let copy = AutofillCopy::new_with_key_sync(
        source.clone(),
        target,
        Some(Arc::clone(&key_sync) as Arc<dyn AutofillKeySync>),
    );
    let vault = VaultCommands::new(source, KdfParams::minimum(), Box::new(Keys::default()))
        .with_agent(hook(copy.clone(), Arc::new(NoAgent)));
    let sink: Sink = Arc::new(|_| {});
    let run = |method: &str, params: Value| vault.call(method, &params, false, &sink).ok();
    assert!(run(
        "vault.create",
        json!({ "account_id": "made-up-account", "password": "made-up test passphrase 41" })
    )
    .is_some());
    assert_eq!(copy.refresh().ok(), Some(true));
    let held = || key_sync.inner.key.lock().ok().is_some_and(|k| k.is_some());
    assert!(held());
    assert!(run("vault.lock", json!({})).is_some());
    key_sync
        .on
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(copy.refresh().ok(), Some(true));
    assert!(!held());
    let _removed = std::fs::remove_dir_all(&dir).is_ok();
}

impl AutofillKeySync for MemoryKeySync {
    fn store_root_key(&self, key: &[u8; 32]) -> Result<(), String> {
        self.stores
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self.key.lock().map_err(|e| e.to_string())? = Some(*key);
        Ok(())
    }

    fn remove_root_key(&self) -> Result<(), String> {
        self.removals
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        *self.key.lock().map_err(|e| e.to_string())? = None;
        Ok(())
    }
}

#[test]
fn autofill_copy_syncs_root_key_for_extension_unlock_and_removes_it_with_vault() {
    let dir = std::env::temp_dir().join(format!("rk-autofill-key-{}", std::process::id()));
    let _removed = std::fs::remove_dir_all(&dir).is_ok();
    assert!(std::fs::create_dir_all(&dir).is_ok());
    let source = dir.join("vault");
    let target = group_container_file(&dir, "TEAM.group.example", "autofill-vault.rkpv");
    let key_sync = Arc::new(MemoryKeySync::default());
    let copy = AutofillCopy::new_with_key_sync(
        source.clone(),
        target.clone(),
        Some(Arc::clone(&key_sync) as Arc<dyn AutofillKeySync>),
    );
    let vault = VaultCommands::new(
        source.clone(),
        KdfParams::minimum(),
        Box::new(Keys::default()),
    )
    .with_agent(hook(copy.clone(), Arc::new(NoAgent)));
    let sink: Sink = Arc::new(|_| {});
    let run = |method: &str, params: Value| vault.call(method, &params, false, &sink).ok();

    assert!(run(
        "vault.create",
        json!({ "account_id": "made-up-account", "password": "made-up test passphrase 41" })
    )
    .is_some());
    assert_eq!(copy.refresh().ok(), Some(true));
    assert_eq!(key_sync.stores.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(copy.refresh().ok(), Some(false));
    assert_eq!(
        key_sync.stores.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "unchanged root key is not rewritten"
    );

    let synced = key_sync
        .key
        .lock()
        .ok()
        .and_then(|g| *g)
        .unwrap_or([0u8; 32]);
    let unlocked = Vault::open(&target).and_then(|mut v| {
        v.unlock_with_root_key(rightkit_password_vault::RootKey::from_bytes(&synced))?;
        Ok(v.is_unlocked())
    });
    assert_eq!(unlocked.ok(), Some(true));

    assert!(std::fs::remove_file(&source).is_ok());
    assert_eq!(copy.refresh().ok(), Some(true));
    assert!(key_sync.key.lock().ok().and_then(|g| *g).is_none());
    assert!(key_sync.removals.load(std::sync::atomic::Ordering::SeqCst) >= 1);
    let _removed = std::fs::remove_dir_all(&dir).is_ok();
}
