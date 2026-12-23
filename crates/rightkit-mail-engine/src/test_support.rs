//! Shared test harness. No real data folder and no OS credential store.
//!
//! Offers: [`install_host`] (a made-up app; its data folder is a temp folder and its database key
//! is held in memory), [`locked_label`], [`app_state`], [`open_db`] (a migrated, encrypted
//! temp database), [`plain_pool`] (a counted read pool over an empty temp file) and
//! [`engine_ctx`] (an engine context over one writer connection and an event sink that drops).
//!
//! Named credentials (`credential_store`, the licence record, the device id, the log salt) are
//! refused: [`install_host`] trips the credential guard before the host exists, and no path can
//! open a store without a host.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::Duration;

use rightkit_db::rusqlite::Connection;
use rightkit_db::ReadPool;
use rightkit_mail_store::host::{
    set_host, Channel, DirKind, Key, KeyStoreError, MailStoreHost, PendingKey, PendingRevision,
    ProtectedKeySession, ProtectedKeyStore,
};
use rightkit_roots::mode::AppId;

use crate::engine_api::{EngineCtx, StateProvider};
use crate::host::{
    AiConfig, CredentialNames, DataFiles, EventNames, GoogleClient, LicencePolicy, MailHostConfig,
    MailIdentity, MailLabels, Revocations, ServiceNames,
};
use crate::runtime::events::{EventSink, RuntimeEvent};
use crate::{AppState, DbInner};

const LOCKED: &str = "the app is locked";

fn data_root() -> &'static Path {
    static ROOT: OnceLock<tempfile::TempDir> = OnceLock::new();
    ROOT.get_or_init(|| tempfile::tempdir().expect("temp data folder"))
        .path()
}

#[derive(Default)]
struct Slots {
    primary: Option<Key>,
    pending: Option<PendingKey>,
    recovery: Option<Key>,
}

#[derive(Clone)]
struct MemoryKeys(Arc<Mutex<Slots>>);

impl MemoryKeys {
    fn slots(&self) -> std::sync::MutexGuard<'_, Slots> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl ProtectedKeyStore for MemoryKeys {
    fn lock_rotation(
        &self,
        _timeout: Duration,
    ) -> Result<Box<dyn ProtectedKeySession + Send + 'static>, KeyStoreError> {
        Ok(Box::new(self.clone()))
    }
}

impl ProtectedKeySession for MemoryKeys {
    fn read_primary(&mut self) -> Result<Option<Key>, KeyStoreError> {
        Ok(self.slots().primary.clone())
    }
    fn read_pending(&mut self) -> Result<Option<PendingKey>, KeyStoreError> {
        Ok(self.slots().pending.clone())
    }
    fn write_pending(&mut self, key: &Key) -> Result<PendingRevision, KeyStoreError> {
        let revision = PendingRevision("staged".to_string());
        self.slots().pending = Some(PendingKey {
            key: key.clone(),
            revision: revision.clone(),
        });
        Ok(revision)
    }
    fn promote_pending(&mut self, revision: &PendingRevision) -> Result<(), KeyStoreError> {
        let mut slots = self.slots();
        match slots.pending.take() {
            Some(pending) if &pending.revision == revision => {
                slots.primary = Some(pending.key);
                Ok(())
            }
            other => {
                slots.pending = other;
                Err(KeyStoreError::other("no such staged key"))
            }
        }
    }
    fn discard_pending(&mut self, _revision: &PendingRevision) -> Result<(), KeyStoreError> {
        self.slots().pending = None;
        Ok(())
    }
    fn read_legacy_staging(&mut self, _alias: &str) -> Result<Option<Key>, KeyStoreError> {
        Ok(None)
    }
    fn delete_legacy_staging(&mut self, _alias: &str) -> Result<(), KeyStoreError> {
        Ok(())
    }
    fn read_recovery(&mut self) -> Result<Option<Key>, KeyStoreError> {
        Ok(self.slots().recovery.clone())
    }
    fn write_recovery(&mut self, key: &Key) -> Result<(), KeyStoreError> {
        self.slots().recovery = Some(key.clone());
        Ok(())
    }
    fn clear_recovery(&mut self) -> Result<(), KeyStoreError> {
        self.slots().recovery = None;
        Ok(())
    }
}

struct TestStore(MemoryKeys);

impl MailStoreHost for TestStore {
    fn app_slug(&self) -> &str {
        "rkmailtest"
    }
    fn product_name(&self) -> &str {
        "Example Mail"
    }
    fn key_store(&self) -> Result<Arc<dyn ProtectedKeyStore>, KeyStoreError> {
        Ok(Arc::new(self.0.clone()))
    }
    fn cache_key(&self) -> Result<[u8; 32], String> {
        Ok([7; 32])
    }
    fn data_dir_checked(&self) -> Result<(PathBuf, DirKind), String> {
        Ok((data_root().to_path_buf(), DirKind::Override))
    }
    fn build(&self) -> (Channel, String) {
        (Channel::Release, "0000000".to_string())
    }
    fn append_rotating_log(&self, path: &Path, max: u64, line: &str) -> std::io::Result<()> {
        crate::append_rotating_log(path, max, line)
    }
}

fn build_info() -> crate::build_info::BuildInfo {
    crate::build_info::from_raw(crate::build_info::RawBuild {
        version: "0.0.0",
        requested: "release",
        overrides: "0",
        commit: "0000000",
        short: "0000000",
        dirty: "0",
        time: "",
        profile: "release",
    })
}

fn prompt(_action: crate::ai::AiAction) -> &'static str {
    "prompt"
}

fn config() -> MailHostConfig {
    MailHostConfig {
        identity: MailIdentity {
            app: AppId::new("rkmailtest"),
            product_name: "Example Mail",
            app_version: "0.0.0",
            bundle_id: "com.example.rkmailtest",
            mac_team_id: "EXAMPLE000",
            shell_exe_stem: "rkmailtest",
            core_exe_stem: "rkmailtest-core",
            log_prefix: "rkmailtest",
            previous_app: None,
            legacy_instance_id: None,
        },
        credentials: CredentialNames {
            keychain_service: "com.example.rkmailtest",
            name_prefix: "rkmailtest_",
            windows_prefix: "rkmailtest",
            db_key: "rkmailtest_db_key",
            db_key_recovery: "rkmailtest_db_key_recovery",
            db_key_legacy_pending: "rkmailtest_db_key_pending",
            app_lock_enabled: "rkmailtest_app_lock",
            device_id: "rkmailtest_device_id",
            oauth_prefix: "rkmailtest_oauth_",
            translate_prefix: "rkmailtest_translate_",
            ai_key: "rkmailtest_ai_key",
            agent_keychain_service: "com.example.rkmailtest.agent",
            agent_key: "rkmailtest_agent_key",
            agent_key_windows_account: "agent_key",
        },
        services: ServiceNames {
            ui_service: "rkmailtest-ui",
            shell_label: "shell",
            core_label: "core",
            agent_service: "rkmailtest-agent",
            agent_caller: "rkmailtest-cli",
            agent_owner: "rkmailtest",
        },
        files: DataFiles {
            database: "rkmailtest.sqlite",
            diagnostics_log: "diagnostics.log",
            startup_log: "startup.log",
            telemetry_log: "telemetry.log",
            crash_dir: "crashes",
            image_cache: "images",
            license_dir: "license",
            locks_dir: "locks",
            device_lock_file: "device.lock",
            image_placeholder_key: "placeholder",
        },
        events: EventNames {
            sync_started: "sync-started",
            sync_complete: "sync-complete",
            sync_failed: "sync-failed",
            threads_invalidated: "threads-invalidated",
            service_degraded: "service-degraded",
            approval_pending: "approval-pending",
            lock_changed: "lock-changed",
            model_install_progress: "model-install-progress",
        },
        licence: LicencePolicy {
            app_key: "rkmailtest",
            revocations: Revocations::NoneDeclared,
            // No limit: the Pro check behind a limit reads the OS credential store.
            free_accounts: None,
        },
        google: GoogleClient {
            id: None,
            secret: None,
        },
        ai: AiConfig {
            default_base_url: "http://127.0.0.1:9/v1",
            default_model: "test-model",
            prompt,
        },
        labels: MailLabels {
            locked: LOCKED,
            pro_required: "Pro is required",
            engine_restarting: "the mail engine is restarting",
            engine_stopped: "the mail engine stopped",
        },
        build: build_info,
        image_scheme: "rkmailtest-img",
        image_user_agent: "rkmailtest",
        embed_model_base_url: None,
        extra_redacted_keys: &[],
    }
}

/// Trip the credential guard, register the temp-folder store, then the host: the product's own
/// registration keeps the store already there.
pub(crate) fn install_host() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Every `Store` opened from here on denies each operation without touching the OS.
        std::env::set_var(rightkit_credentials::UNIVERSAL_GUARD_ENV, "1");
        let keys = MemoryKeys(Arc::new(Mutex::new(Slots {
            primary: Some(Key::new("dGVzdC1rZXktbm90LXNlY3JldA".to_string())),
            ..Slots::default()
        })));
        assert!(set_host(Box::new(TestStore(keys))), "test store registered");
        crate::host::install(config()).expect("test host");
        crate::agent::host_impl::install();
    });
}

pub(crate) fn locked_label() -> &'static str {
    install_host();
    LOCKED
}

pub(crate) fn app_state(
    lock: rightkit_app_lock::AppLockRuntime,
    conn: Option<Connection>,
    path: &str,
) -> AppState {
    install_host();
    AppState {
        transitions: Default::default(),
        db_path: std::sync::RwLock::new(path.to_string()),
        inner: Mutex::new(DbInner {
            conn,
            path: path.to_string(),
            error: None,
        }),
        reader: Mutex::new(None),
        app_lock: Mutex::new(lock),
    }
}

/// A migrated, encrypted database in its own temp folder. Keep the folder while the database is
/// in use.
pub(crate) fn open_db() -> (tempfile::TempDir, Connection, String) {
    install_host();
    let dir = tempfile::tempdir().expect("temp folder");
    let opened = crate::db::open_at(dir.path().join("rkmailtest.sqlite")).expect("test database");
    (dir, opened.conn, opened.path)
}

/// A read pool over an empty, unencrypted temp database. `opens` counts the connections made.
pub(crate) fn plain_pool(cap: usize, opens: Arc<AtomicUsize>) -> (tempfile::TempDir, ReadPool) {
    let dir = tempfile::tempdir().expect("temp folder");
    let path = dir.path().join("pool.sqlite");
    let pool = ReadPool::from_opener(cap, move || {
        opens.fetch_add(1, Ordering::SeqCst);
        Ok(Connection::open(&path)?)
    })
    .expect("test read pool");
    (dir, pool)
}

struct TestState(AppState);

impl StateProvider for TestState {
    fn app_state(&self) -> &AppState {
        &self.0
    }
}

struct DropSink;

impl EventSink for DropSink {
    fn emit(&self, _event: RuntimeEvent) {}
}

/// No read pool is open, so reads run on the writer. The resource and data folders do not exist.
pub(crate) fn engine_ctx(
    lock: rightkit_app_lock::AppLockRuntime,
    conn: Option<Connection>,
) -> EngineCtx {
    let state = app_state(lock, conn, "");
    EngineCtx::new(
        Arc::new(TestState(state)),
        Arc::new(DropSink),
        PathBuf::from("/nonexistent/test-resources"),
        PathBuf::from("/nonexistent/test-data"),
    )
}
