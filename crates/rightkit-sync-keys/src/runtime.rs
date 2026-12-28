//! A desktop sync host over the owner's Drive app folder or a hosted sync server (feature `runtime`): the pass thread, the sealed
//! engines, the journal
//! carrier slot, the deadman and revocation wipes, and the owner's and a peer's `sync.*` calls.
//!
//! The host implements [`SyncHost`]: its switches, token, stores, local copies, peer link and wording. Pairing, revoke and wipe
//! checks are made here, in one order, for every host.
//!
//! Nothing here logs a record's content, a key, a token or a code.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rightkit_sync::adapter::Rows;
use rightkit_sync::cipher::{
    sealed_version, CipherKey, EncryptingBackend, RecordCipher, VersionedKeyProvider,
};
use rightkit_sync::drive::{DriveAuth, DriveBackend, DriveConfig, DriveTokenSource};
use rightkit_sync::families::{sync_config, Family, FamilyItem, FamilyMapper};
use rightkit_sync::http::{HttpAuth, HttpBackend, HttpBackendConfig, TokenSource};
use rightkit_sync::runtime::{
    family_word, outcome_word, spawn_pass_thread, ConsentError, KeyedAuth, SharedStatus,
};
use rightkit_sync::{
    field, AuthProvider, Backend, ChangePage, ConsentChoice, FileStorage, LocalStore, PassOutcome,
    RawRecord, SavePolicy, SyncConfig, SyncEngine, SyncEngineBuilder, SyncError, SyncResult,
};
use serde_json::{json, Value};

use crate::manager::Reseal;
use crate::{
    Deadman, Delivery, HostKeys, KeyId, KeyManager, KeyProvider, LocalCopy, NoticeOutcome,
    Revocation, RevokeWipe, SyncKeys, ZoneKey, ZoneKeys, REVOKED_ZONE,
};

/// A refused call: an error code and its message.
pub type Failure = (&'static str, String);

const TOKEN_KEEP: Duration = Duration::from_secs(45 * 60);
/// How long an approved computer may take to be put on the server's list. The owner can revoke it from another computer, which
/// this one may not hear of.
pub const APPROVED_FOR: Duration = Duration::from_secs(15 * 60);
const RESEAL_TRIES: u32 = 3;
const SIGN_IN_AGAIN: &str = "google_sign_in_again";
const NO_ACCOUNT: &str = "the sync server did not say which account this computer is signed in to";
const DIRECT_REQUIRED: &str = "direct_required";
const DIRECT_REQUIRED_TEXT: &str = "the sync key is handed over only while both computers are on the same network; connect them to the same Wi-Fi or wired network and try again";

/// The owner's switches, read together.
#[derive(Debug, Clone, Copy)]
pub struct Switches {
    pub sync: bool,
    pub deadman: bool,
    /// The owner's profile data; its family is left out of a round while off.
    pub profile: bool,
}

impl Switches {
    /// Whether a round runs `family`'s pass.
    fn includes(self, family: Family) -> bool {
        self.profile || !matches!(family, Family::Profile)
    }
}

/// The names and wording that are the host's.
pub struct HostWords {
    /// The zone the journal carrier writes to.
    pub journal_zone: &'static str,
    /// Days without reaching the account after which the deadman wipes.
    pub deadman_days: i64,
    /// Shown when the Google sign-in does not reach the Drive app folder.
    pub drive_scope_needed: &'static str,
    /// Shown to a peer when sync is turned off here.
    pub sync_off: &'static str,
}

/// What one journal carrier round did.
#[derive(Debug, Clone, Copy)]
pub struct JournalRound {
    pub pushed: u32,
    pub applied: u32,
    pub skipped: u32,
    pub reached: bool,
}

/// The host's journal carrier, run once after the families of a round.
pub trait JournalCarrier: Send {
    fn round(&mut self) -> Result<JournalRound, SyncError>;
}

/// A `rightkit-sync-http/1` server. It is sent sealed records only.
#[derive(Clone)]
pub struct HostedStore {
    /// A client that may reach the server and nothing else.
    pub client: rightkit_http::Client,
    /// The server's origin, without a path.
    pub base_url: String,
    /// The app's session with the server. Its `account_scope` names the account and must be there while signed in.
    pub tokens: Arc<dyn TokenSource>,
}

/// Sends one message of a [`SyncHost::join`] to the approving computer.
pub type Ask<'a> = dyn Fn(Value) -> Result<Value, Failure> + 'a;

/// What only the application can answer.
pub trait SyncHost: Send + Sync {
    fn switches(&self) -> Switches;
    fn words(&self) -> HostWords;
    fn keys(&self) -> &'static HostKeys;
    /// A fresh Google access token and the account it is for, when the store is Drive. The error code `google_sign_in_again` means
    /// signed out.
    fn access_token(&self) -> Result<(String, String), Failure>;
    /// The sync server that keeps the sealed records. `None`, the default, keeps them in the Drive app folder. A host that uses a
    /// server answers an error while it cannot name one, never `None`: records would then go to Drive.
    fn hosted(&self) -> Result<Option<HostedStore>, Failure> {
        Ok(None)
    }
    /// A server that admits computers by its own list has this one put on it, after the owner approved it and it took the key.
    /// `ask` sends one message to the approving computer, whose [`SyncHost::enrol`] answers it. A computer already on the list
    /// answers `Ok`.
    fn join(&self, _ask: &Ask<'_>) -> Result<(), Failure> {
        Ok(())
    }
    /// The approving side of [`SyncHost::join`]. Not called later than [`APPROVED_FOR`] after that approval. Called only for the computer whose key the owner last approved and which took it.
    /// `message` is that computer's own word: check that what it asks to list is `device`. The answer has no field `ready`. A
    /// revoke waits for this call, so it must end by itself and not call the runtime.
    fn enrol(&self, _device: &str, _message: &Value) -> Result<Value, Failure> {
        Err(fail(
            "sync_no_list",
            "this computer keeps no list of computers",
        ))
    }
    /// Zones the host seals itself with this application's [`ZoneKeys`], in the store of [`SyncHost::hosted`]. After a change of
    /// the key they are sealed again with the others.
    fn own_zones(&self) -> &'static [&'static str] {
        &[]
    }
    fn device_id(&self) -> Option<String>;
    /// Where ledgers, cursors and the deadman record live.
    fn state_dir(&self) -> PathBuf;
    /// The deadman's durable pending mark, kept outside everything it erases.
    fn wipe_marker(&self) -> PathBuf;
    /// Every local copy of synced data, in the order a wipe erases them.
    fn copies(&self) -> Vec<Box<dyn LocalCopy>>;
    /// The families that sync, in pass order.
    fn families(&self) -> &'static [Family];
    fn store(&self, family: Family, device: &str) -> Arc<dyn LocalStore<FamilyItem>>;
    /// A family's pass reached `Synced`. By default a memory pass is told to
    /// [`SyncHost::memory_synced`].
    fn family_synced(&self, family: Family) {
        if matches!(family, Family::Memory) {
            self.memory_synced();
        }
    }
    /// The memory family's pass reached `Synced`: the host confirms the rows it offered.
    fn memory_synced(&self) {}
    /// The journal carrier over `zone`, once the journal is open.
    fn journal_carrier(
        &self,
        zone: Arc<dyn Backend>,
        device: &str,
        cursor: PathBuf,
    ) -> Option<Box<dyn JournalCarrier>>;
    /// The list of families this build carries, as the status shows it.
    fn built(&self) -> Value;
    /// What is kept from travelling, as the status shows it.
    fn held_back(&self) -> Value;
    /// Whether `device` is reached over the same local network.
    fn on_direct_local_path(&self, device: &str) -> bool;
    fn peer_json(
        &self,
        device: &str,
        method: &str,
        params: &Value,
    ) -> Result<Value, (String, String)>;
    fn step_failed(&self, step: &str, error: &str);
}

/// A directory or a file that a wipe erases.
pub struct DirCopy {
    name: &'static str,
    path: PathBuf,
}

impl DirCopy {
    pub fn new(name: &'static str, path: PathBuf) -> Self {
        DirCopy { name, path }
    }
}

impl LocalCopy for DirCopy {
    fn name(&self) -> &str {
        self.name
    }

    fn erase(&self) -> std::io::Result<()> {
        match std::fs::metadata(&self.path) {
            Ok(meta) if meta.is_dir() => rightkit_fs::remove_tree_fully(&self.path),
            Ok(_) => std::fs::remove_file(&self.path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

/// A store the host opens some time after it starts, erased in place. `erase` answers `None` until
/// then, and the erase fails, so a wipe stays pending and is tried again.
pub struct LateCopy<E> {
    name: &'static str,
    not_open: &'static str,
    erase: E,
}

impl<E: Fn() -> Option<std::io::Result<()>> + Send + Sync> LateCopy<E> {
    /// `not_open` is the host's error while the store is not open.
    pub fn new(name: &'static str, not_open: &'static str, erase: E) -> Self {
        LateCopy {
            name,
            not_open,
            erase,
        }
    }
}

impl<E: Fn() -> Option<std::io::Result<()>> + Send + Sync> LocalCopy for LateCopy<E> {
    fn name(&self) -> &str {
        self.name
    }

    fn erase(&self) -> std::io::Result<()> {
        (self.erase)().unwrap_or_else(|| Err(std::io::Error::other(self.not_open)))
    }
}

/// A store's rows, which a wipe removes one by one. `open` builds the store when the wipe runs.
pub struct RowsCopy<R: Rows> {
    name: &'static str,
    open: fn() -> R,
}

impl<R: Rows> RowsCopy<R> {
    /// The erase fails while the store may not be read. Use a copy that removes the files for a store
    /// the owner can switch off.
    pub fn new(name: &'static str, open: fn() -> R) -> Self {
        RowsCopy { name, open }
    }
}

impl<R: Rows> LocalCopy for RowsCopy<R> {
    fn name(&self) -> &str {
        self.name
    }

    fn erase(&self) -> std::io::Result<()> {
        let store = (self.open)();
        let rows = store.all().map_err(std::io::Error::other)?;
        for row in rows {
            store.remove(&row.id).map_err(std::io::Error::other)?;
        }
        Ok(())
    }
}

struct CachedTokens {
    host: &'static dyn SyncHost,
    cached: Mutex<Option<(String, String, Instant)>>,
}

impl CachedTokens {
    fn new(host: &'static dyn SyncHost) -> Self {
        CachedTokens {
            host,
            cached: Mutex::new(None),
        }
    }

    fn fresh(&self) -> Result<(String, String), Failure> {
        let mut cached = self.cached.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((token, account, at)) = cached.as_ref() {
            if at.elapsed() < TOKEN_KEEP {
                return Ok((token.clone(), account.clone()));
            }
        }
        let (token, account) = self.host.access_token()?;
        *cached = Some((token.clone(), account.clone(), Instant::now()));
        Ok((token, account))
    }

    fn account(&self) -> Option<String> {
        self.fresh().ok().map(|(_, account)| account)
    }
}

impl DriveTokenSource for CachedTokens {
    fn access_token(&self) -> SyncResult<Option<String>> {
        match self.fresh() {
            Ok((token, _)) => Ok(Some(token)),
            Err((SIGN_IN_AGAIN, _)) => Ok(None),
            Err((code, _)) => Err(SyncError::Transient(code.to_string())),
        }
    }

    fn rejected(&self, _token: &str) {
        *self.cached.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Where the sealed records are kept.
#[derive(Clone)]
enum Remote {
    Drive(rightkit_http::Client, Arc<CachedTokens>),
    Hosted(HostedStore),
}

impl Remote {
    fn of(host: &'static dyn SyncHost) -> Result<Remote, Failure> {
        Ok(match host.hosted()? {
            Some(store) => Remote::Hosted(store),
            None => Remote::Drive(drive_client(), Arc::new(CachedTokens::new(host))),
        })
    }

    /// The zone's records as they are stored: sealed.
    fn zone(&self, zone: &'static str) -> Arc<dyn Backend> {
        match self {
            Remote::Drive(client, tokens) => Arc::new(DriveBackend::new(
                client.clone(),
                tokens.clone(),
                DriveConfig::new(zone),
            )),
            Remote::Hosted(store) => Arc::new(HttpBackend::new(
                store.client.clone(),
                store.tokens.clone(),
                HttpBackendConfig::new(&store.base_url, zone),
            )),
        }
    }

    fn sealed(&self, zone: &'static str, keys: Arc<dyn VersionedKeyProvider>) -> Arc<dyn Backend> {
        Arc::new(EncryptingBackend::new_versioned(
            self.zone(zone),
            zone,
            keys,
        ))
    }

    fn account(&self) -> Option<String> {
        match self {
            Remote::Drive(_, tokens) => tokens.account(),
            // Named apart from a Google account: a computer that changes store asks for consent and sends everything again, and never
            // reads the new store with the old one's cursor.
            Remote::Hosted(store) => store
                .tokens
                .account_scope()
                .map(|account| format!("hosted|{account}")),
        }
    }

    /// The journal's cursor file. It says what was sent and read, so each hosted account has its own. `None` while the server has
    /// not named the account.
    fn journal_cursor(&self) -> Option<String> {
        match self {
            Remote::Drive(..) => Some("journal.carrier.json".into()),
            Remote::Hosted(_) => self.account().map(|account| {
                let name = rightkit_fs::digest::sha256_bytes(account.as_bytes());
                format!("journal.carrier.{name}.json")
            }),
        }
    }

    fn auth(
        &self,
        key_scope: impl Fn() -> Option<String> + Send + Sync + 'static,
        switch: impl Fn() -> bool + Send + Sync + 'static,
    ) -> KeyedAuth {
        let remote = self.clone();
        let account = move || remote.account();
        match self {
            Remote::Drive(_, tokens) => {
                KeyedAuth::new(DriveAuth::new(tokens.clone()), key_scope, account, switch)
            }
            Remote::Hosted(store) => KeyedAuth::new(
                NamedAccount(HttpAuth::new(store.tokens.clone())),
                key_scope,
                account,
                switch,
            ),
        }
    }

    /// Says why when this computer is not signed in.
    fn signed_in(&self, host: &'static dyn SyncHost) -> Result<(), Failure> {
        match self {
            Remote::Drive(..) => host.access_token().map(|_| ()),
            Remote::Hosted(store) => match store.tokens.bearer() {
                Ok(Some(token)) if !token.is_empty() => match store.tokens.account_scope() {
                    Some(_) => Ok(()),
                    None => Err(fail("sync_account_unknown", NO_ACCOUNT)),
                },
                Ok(_) => Err(fail(
                    "sync_sign_in_again",
                    "this computer is not signed in to the sync server",
                )),
                Err(error) => Err(self.unread(&error)),
            },
        }
    }

    fn unread(&self, error: &SyncError) -> Failure {
        match self {
            Remote::Drive(..) => fail("drive_unreachable", error.to_string()),
            Remote::Hosted(_) => fail("sync_server_unreachable", error.to_string()),
        }
    }
}

/// The sign-in of a hosted store, which is no sign-in until it names its account: the engine binds a ledger to the account, and
/// without a name it would use the last store's cursor on this one.
struct NamedAccount(HttpAuth);

impl AuthProvider for NamedAccount {
    fn enabled(&self) -> bool {
        self.0.enabled()
    }

    fn availability(&self) -> SyncResult<()> {
        self.0.availability()?;
        match self.0.account_scope() {
            Some(_) => Ok(()),
            None => Err(SyncError::Unavailable(NO_ACCOUNT.into())),
        }
    }

    fn generation(&self) -> u64 {
        self.0.generation()
    }

    fn account_scope(&self) -> Option<String> {
        self.0.account_scope()
    }

    fn bearer(&self) -> SyncResult<Option<String>> {
        self.0.bearer()
    }
}

struct Running {
    remote: Remote,
    engines: Vec<(Family, SyncEngine<FamilyMapper>)>,
    device: String,
    revoked: Arc<dyn Backend>,
    journal_zone: Arc<dyn Backend>,
    /// The carrier and the cursor file it was made with.
    carrier: Option<(PathBuf, Box<dyn JournalCarrier>)>,
}

/// Zone keys that seal under one held version instead of the current one: a revoked computer can read only what is sealed with the
/// key it was given.
struct KeysAt {
    manager: KeyManager,
    app: &'static str,
    zone: &'static str,
    version: u32,
}

impl KeyProvider for KeysAt {
    fn current_key(&self) -> crate::Result<ZoneKey> {
        self.key_by_version(self.version)?
            .ok_or(crate::Error::UnknownKey)
    }

    fn key_by_id(&self, key_id: &KeyId) -> crate::Result<Option<ZoneKey>> {
        let key = self.manager.find_by_id(key_id)?;
        key.map(|key| key.zone_key(self.app, self.zone)).transpose()
    }

    fn key_by_version(&self, version: u32) -> crate::Result<Option<ZoneKey>> {
        let key = self.manager.get_version(version)?;
        key.map(|key| key.zone_key(self.app, self.zone)).transpose()
    }
}

/// The keys of one zone, noting a record sealed with a version newer than any held here: another computer
/// changed the key, and this one has to ask for it again.
struct NewerKeys {
    keys: SyncKeys,
    seen: Arc<AtomicBool>,
}

impl NewerKeys {
    fn note(
        &self,
        version: u32,
        found: SyncResult<Option<CipherKey>>,
    ) -> SyncResult<Option<CipherKey>> {
        if matches!(found, Ok(None))
            && self
                .keys
                .current_versioned()
                .is_ok_and(|(current, _)| version > current)
        {
            self.seen.store(true, Ordering::SeqCst);
        }
        found
    }
}

impl VersionedKeyProvider for NewerKeys {
    fn current_versioned(&self) -> SyncResult<(u32, CipherKey)> {
        self.keys.current_versioned()
    }

    fn key_for_version(&self, version: u32) -> SyncResult<Option<CipherKey>> {
        self.note(version, self.keys.key_for_version(version))
    }

    fn current_identified(&self) -> SyncResult<(u32, Option<String>, CipherKey)> {
        self.keys.current_identified()
    }

    fn key_for_identified(
        &self,
        version: u32,
        key_id: Option<&str>,
    ) -> SyncResult<Option<CipherKey>> {
        self.note(version, self.keys.key_for_identified(version, key_id))
    }
}

/// The sync of one application, kept in a `static`.
pub struct SyncRuntime {
    host: &'static dyn SyncHost,
    running: Mutex<Option<Running>>,
    status: SharedStatus,
    stop: AtomicBool,
    /// A wipe was started and has not finished. A pass in progress stops at its next step, and no round runs.
    wiping: OnceLock<Arc<AtomicBool>>,
    carried: Mutex<Option<JournalRound>>,
    /// The computer asked for the key, and its answer once fetched. It gives the answer once, so it is kept until a code matches.
    requested: Mutex<Option<(String, Option<Vec<u8>>)>>,
    /// The computer whose key this one took, until the server's list has this one.
    joining: Mutex<Option<String>>,
    /// The computer that last took a key the owner approved here.
    approved: Mutex<Option<(String, Instant)>>,
    /// Records sealed with a newer key than this computer holds were met.
    newer_key: OnceLock<Arc<AtomicBool>>,
}

fn fail(code: &'static str, message: impl Into<String>) -> Failure {
    (code, message.into())
}

fn peer_fail((code, message): (String, String)) -> Failure {
    fail("sync_peer_refused", format!("{code}: {message}"))
}

fn drive_client() -> rightkit_http::Client {
    rightkit_http::Client::new(rightkit_http::ClientConfig::first_party(vec![
        "www.googleapis.com".to_string(),
    ]))
}

fn carrier_word(error: &SyncError) -> &'static str {
    match error {
        SyncError::Unavailable(_) => "unavailable",
        SyncError::RetryAfter { .. } | SyncError::Transient(_) => "waiting",
        SyncError::Cancelled => "cancelled",
        _ => "failed",
    }
}

fn text<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn need<'a>(params: &'a Value, key: &str) -> Result<&'a str, Failure> {
    text(params, key).ok_or_else(|| fail("invalid_request", format!("{key} is required")))
}

fn b64(bytes: &[u8]) -> String {
    rightkit_crypto::base64_encode(bytes)
}

fn unb64(text: &str) -> Result<Vec<u8>, Failure> {
    rightkit_crypto::base64_decode(text)
        .map_err(|_| fail("invalid_request", "a message is not valid base64"))
}

impl SyncRuntime {
    pub const fn new(host: &'static dyn SyncHost) -> Self {
        SyncRuntime {
            host,
            running: Mutex::new(None),
            status: SharedStatus::new(),
            stop: AtomicBool::new(false),
            wiping: OnceLock::new(),
            carried: Mutex::new(None),
            requested: Mutex::new(None),
            joining: Mutex::new(None),
            approved: Mutex::new(None),
            newer_key: OnceLock::new(),
        }
    }

    pub fn start(&'static self) {
        if !spawn_pass_thread(
            &self.stop,
            move || {
                self.finish_wipe();
            },
            move || self.run_once(),
            move || self.status.set_error("pass_panicked"),
        ) {
            self.status.set_error("thread_not_started");
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    fn keys(&self) -> &'static HostKeys {
        self.host.keys()
    }

    fn wiping(&self) -> &Arc<AtomicBool> {
        self.wiping.get_or_init(Arc::default)
    }

    fn newer_key(&self) -> &Arc<AtomicBool> {
        self.newer_key.get_or_init(Arc::default)
    }

    fn sealed_zone(
        &self,
        remote: &Remote,
        manager: &KeyManager,
        zone: &'static str,
    ) -> Result<(Arc<dyn Backend>, ZoneKeys), String> {
        let zone_keys =
            ZoneKeys::new(manager.clone(), self.keys().app(), zone).map_err(|e| e.to_string())?;
        let keys = NewerKeys {
            keys: SyncKeys::new(Arc::new(zone_keys.clone())),
            seen: self.newer_key().clone(),
        };
        let backend = remote.sealed(zone, Arc::new(keys));
        Ok((backend, zone_keys))
    }

    fn build(&self) -> Result<Running, Failure> {
        let host = self.host;
        let device = host
            .device_id()
            .ok_or_else(|| fail("sync_no_device", "this computer has no device id yet"))?;
        let manager = self
            .keys()
            .manager()
            .map_err(|e| fail("sync_key_unavailable", e))?;
        if !manager.is_enrolled().unwrap_or(false) {
            return Err(fail(
                "sync_no_key",
                "this computer does not hold the sync key yet (ask another of your computers to approve it)",
            ));
        }
        let remote = Remote::of(host)?;
        let config = SyncConfig {
            infer_local_deletions: true,
            ..sync_config()
        };
        let mut engines = Vec::new();
        for &family in host.families() {
            let (backend, zone_keys) = self
                .sealed_zone(&remote, &manager, family.zone())
                .map_err(|e| fail("sync_setup_failed", e))?;
            let wiping = self.wiping().clone();
            let auth = Arc::new(remote.auth(
                move || zone_keys.account_scope().ok(),
                move || host.switches().sync && !wiping.load(Ordering::SeqCst),
            ));
            let ledger = FileStorage::new(
                host.state_dir()
                    .join(format!("{}.ledger.json", family.zone())),
            );
            let engine = SyncEngineBuilder::new(
                Arc::new(FamilyMapper::new(family)),
                backend,
                host.store(family, &device),
                Box::new(ledger),
            )
            .auth(auth)
            .config(config.clone())
            .build()
            .map_err(|e| fail("sync_setup_failed", e.to_string()))?;
            engines.push((family, engine));
        }
        let (journal_zone, _) = self
            .sealed_zone(&remote, &manager, host.words().journal_zone)
            .map_err(|e| fail("sync_setup_failed", e))?;
        let (revoked, _) = self
            .sealed_zone(&remote, &manager, REVOKED_ZONE)
            .map_err(|e| fail("sync_setup_failed", e))?;
        Ok(Running {
            remote,
            engines,
            device,
            revoked,
            journal_zone,
            carrier: None,
        })
    }

    fn round(&self, run: &mut Running, now_ms: i64) -> bool {
        let mut families = Vec::new();
        let mut consent = Vec::new();
        let mut last_error = None;
        let mut reached = false;
        for (family, engine) in run.engines.iter_mut() {
            if !self.host.switches().includes(*family) {
                continue;
            }
            // A row that exists again before its deletion was written is an update, as a pass reads it: the queued deletion is
            // withdrawn. A store that cannot be listed gets no pass, so nothing queued is written over a row not looked for.
            if engine.metrics().pending_tombstones > 0 {
                let store = self.host.store(*family, &run.device);
                let withdrawn = store.all().and_then(|rows| {
                    let ids: Vec<String> = rows.iter().map(|row| row.id().to_owned()).collect();
                    engine.withdraw_pending_tombstones(&ids, &[])
                });
                if let Err(error) = withdrawn {
                    self.host
                        .step_failed("sync.delete_not_withdrawn", &error.to_string());
                    last_error = Some(format!("{}_failed", family_word(*family)));
                    families.push((family_word(*family), "failed".to_string()));
                    continue;
                }
            }
            let report = engine.run_pass();
            reached |= matches!(
                report.outcome,
                PassOutcome::Synced | PassOutcome::Pending(_)
            );
            if let PassOutcome::ConsentRequired(request) = &report.outcome {
                consent.push((
                    family_word(*family),
                    request.from.clone(),
                    request.to.clone(),
                ));
            }
            if matches!(report.outcome, PassOutcome::Synced) {
                self.host.family_synced(*family);
            }
            if matches!(
                report.outcome,
                PassOutcome::Failed(_) | PassOutcome::Unavailable(_)
            ) {
                last_error = Some(format!(
                    "{}_{}",
                    family_word(*family),
                    outcome_word(&report.outcome)
                ));
            }
            families.push((family_word(*family), outcome_word(&report.outcome)));
        }
        // Under a new account the journal waits for the owner's consent, as the families do.
        let held = !consent.is_empty() && matches!(run.remote, Remote::Hosted(_));
        match run.remote.journal_cursor() {
            _ if held => {}
            None => {
                run.carrier = None;
                last_error = Some("journal_unavailable".into());
            }
            Some(name) => {
                let cursor = self.host.state_dir().join(name);
                if run.carrier.as_ref().is_none_or(|(made, _)| *made != cursor) {
                    let zone = run.journal_zone.clone();
                    run.carrier = self
                        .host
                        .journal_carrier(zone, &run.device, cursor.clone())
                        .map(|carrier| (cursor, carrier));
                }
            }
        }
        let carrier = run.carrier.as_mut().filter(|_| !held);
        if let Some((_, carrier)) = carrier {
            match carrier.round() {
                Ok(report) => {
                    reached |= report.reached;
                    *self.carried.lock().unwrap_or_else(|e| e.into_inner()) = Some(report);
                }
                Err(error) => {
                    last_error = Some(format!("journal_{}", carrier_word(&error)));
                }
            }
        }
        let mut status = self.status.lock();
        status.last_pass_ms = now_ms;
        status.families = families;
        status.consent = consent;
        status.last_error = last_error;
        reached
    }

    fn forget_running(&self) {
        *self.running.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn run_once(&self) {
        self.tell_revoked();
        let switches = self.host.switches();
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let mut wiping = self.wiping().load(Ordering::SeqCst);
        // With sync off the mark is read too: the read at start fails while the credential store is locked.
        if !wiping && (!switches.sync || running.is_none()) {
            match self.wipe_marked() {
                Ok(marked) => wiping = marked,
                Err(_) if switches.sync => {
                    self.status.set_error("sync_key_unavailable");
                    return;
                }
                // Nothing to report with sync off; the next pass reads again.
                Err(_) => {}
            }
        }
        if wiping {
            *running = None;
            self.status.reset();
            if !self.finish_wipe() {
                self.status.set_error("wipe_unfinished");
            }
            return;
        }
        if !switches.sync {
            *running = None;
            self.deadman().restart();
            self.status.reset();
            return;
        }
        if running.is_none() {
            match self.build() {
                Ok(built) => *running = Some(built),
                Err((code, _)) => {
                    self.status.set_error(code);
                    return;
                }
            }
        }
        let Some(run) = running.as_mut() else {
            return;
        };
        let now_ms = rightkit_time::unix_millis_now();
        let revocation = self.learned_of_revocation(run);
        match &revocation {
            Revocation::Wiped => {
                *running = None;
                self.wipe_done();
                return;
            }
            Revocation::Unfinished(error) => {
                self.wiping().store(true, Ordering::SeqCst);
                self.host
                    .step_failed("sync.wipe_failed", &error.to_string());
                *running = None;
                self.status.reset();
                self.status.set_error("wipe_unfinished");
                return;
            }
            Revocation::NotRevoked | Revocation::Unreached => {}
        }
        // A family can fail in every round (it waits for the owner's consent or for a new key) while the account is reached. That is not
        // the silence the owner chose the wipe for, and entries that were never uploaded would go with it.
        let reached = (self.key_settled(run) && self.round(run, now_ms))
            || revocation == Revocation::NotRevoked;
        if reached {
            self.deadman().record_heard(now_ms);
        } else if switches.deadman && self.deadman().count_failed_round(now_ms) {
            self.wiping().store(true, Ordering::SeqCst);
            *running = None;
            self.status.reset();
            match self.self_wipe() {
                Ok(()) => self.wipe_done(),
                Err(error) => {
                    self.host.step_failed("sync.wipe_failed", &error);
                    self.status.set_error("wipe_unfinished");
                }
            }
        }
    }

    /// Whether a round may run: this computer holds the newest key it can know of, and what it has to seal again is sealed.
    fn key_settled(&self, run: &Running) -> bool {
        match self.key_replaced(run) {
            // Of an error the round says more, as it asks the store itself.
            Ok(false) | Err(_) => {}
            Ok(true) => {
                self.newer_key().store(true, Ordering::SeqCst);
                *self.approved.lock().unwrap_or_else(|e| e.into_inner()) = None;
                self.status.set_error("sync_key_out_of_date");
                return false;
            }
        }
        match self.reseal(run) {
            Ok(()) => true,
            Err(error) => {
                self.host.step_failed("sync.reseal", &error);
                self.status.set_error("sync_reseal_unfinished");
                false
            }
        }
    }

    /// A revoke publishes its notices under the keys it then replaces. So one under this computer's key, for whichever
    /// computer, says that another has a newer one: what this one wrote now, the removed computer could read and no other would take.
    fn key_replaced(&self, run: &Running) -> SyncResult<bool> {
        if run.remote.account().is_none() {
            return Ok(false);
        }
        let current = self.keys().manager().map_err(SyncError::Unavailable)?;
        let current = current
            .require_current()
            .map_err(|e| SyncError::Unavailable(e.to_string()))?
            .version();
        any_record(std::iter::once(run.remote.zone(REVOKED_ZONE)), |record| {
            sealed_version(record).is_some_and(|version| version >= current)
        })
    }

    /// Seals again under the new key what a change of the key left for this computer to do. Nothing under an older key is taken
    /// after that.
    fn reseal(&self, run: &Running) -> Result<(), String> {
        let manager = self.keys().manager()?;
        let Some(what) = manager.resealing().map_err(|e| e.to_string())? else {
            return Ok(());
        };
        let current = manager
            .require_current()
            .map_err(|e| e.to_string())?
            .version();
        let mut zones: Vec<(&'static str, Option<&SyncEngine<FamilyMapper>>)> = run
            .engines
            .iter()
            .map(|(family, engine)| (family.zone(), Some(engine)))
            .collect();
        match what {
            Reseal::Own => {}
            Reseal::All => {
                let own = self.host.own_zones().iter().copied();
                zones.iter_mut().for_each(|(_, only)| *only = None);
                zones.extend(
                    own.chain([self.host.words().journal_zone])
                        .map(|zone| (zone, None)),
                );
            }
        }
        for (zone, only) in zones {
            let keys = ZoneKeys::new(manager.clone(), self.keys().app(), zone)
                .map_err(|e| e.to_string())?;
            let cipher = RecordCipher::new_versioned(zone, Arc::new(SyncKeys::new(Arc::new(keys))));
            reseal_zone(run.remote.zone(zone).as_ref(), &cipher, current, only)
                .map_err(|e| format!("{zone}: {e}"))?;
        }
        manager.resealed().map_err(|e| e.to_string())
    }

    fn deadman(&self) -> Deadman {
        Deadman::new(
            self.host.state_dir(),
            self.host.wipe_marker(),
            self.host.words().deadman_days,
        )
    }

    fn self_wipe(&self) -> Result<(), String> {
        self.deadman()
            .self_wipe(&self.host.copies(), || self.keys().manager())
    }

    fn learned_of_revocation(&self, run: &Running) -> Revocation {
        if matches!(run.remote, Remote::Hosted(_)) && run.remote.account().is_none() {
            return Revocation::Unreached;
        }
        let Ok(manager) = self.keys().manager() else {
            return Revocation::Unreached;
        };
        let Ok(Some(key)) = manager.current() else {
            return Revocation::Unreached;
        };
        crate::learned_of_revocation(run.revoked.as_ref(), &run.device, key.version(), || {
            RevokeWipe::new(manager, run.device.clone(), self.host.copies()).ok()
        })
    }

    /// Nothing of this computer's sync is left. Its clock goes too: approved again, it starts anew.
    fn wipe_done(&self) {
        self.deadman().restart();
        self.wiping().store(false, Ordering::SeqCst);
        self.status.reset();
    }

    /// Whether a wipe was started and not finished, by an earlier run of the application too.
    fn wipe_marked(&self) -> Result<bool, String> {
        if self.deadman().is_pending() {
            return Ok(true);
        }
        self.keys()
            .manager()?
            .wipe_pending()
            .map_err(|e| e.to_string())
    }

    /// Finishes a wipe that was started and not finished. `false` when one is still unfinished: no round runs until it is.
    fn finish_wipe(&self) -> bool {
        let marked = matches!(self.wipe_marked(), Ok(true));
        if let (Ok(manager), Some(device)) = (self.keys().manager(), self.host.device_id()) {
            if let Ok(wipe) = RevokeWipe::new(manager, device, self.host.copies()) {
                if let Err(error) = wipe.resume() {
                    self.host
                        .step_failed("sync.wipe_resume_failed", &error.to_string());
                }
            }
        }
        self.deadman()
            .resume(&self.host.copies(), || self.keys().manager());
        // An unreadable mark proves nothing: a wipe under way stays under way, and none is claimed.
        let Ok(unfinished) = self.wipe_marked() else {
            return false;
        };
        self.wiping().store(unfinished, Ordering::SeqCst);
        if marked && !unfinished {
            self.wipe_done();
        }
        !unfinished
    }

    /// Runs the owner's `delete` and queues the rows of `family` it removed for deletion on the other computers
    /// ([`SyncEngine::note_deleted_many`]), the family's last row too, which a pass cannot tell from a lost store. The removed
    /// rows are those the host's store listed before `delete` and not after, and of them only those a pass has listed here and
    /// the ledger knows the zone holds: a row never sent, or not yet seen by a pass, is left to the passes. `delete` always
    /// runs, and is all that happens when it fails, or while this computer holds no sync key, is being wiped, or the store
    /// cannot be listed. When more than one row was listed and none of them is left, the store is taken for lost and nothing
    /// is queued: one call removes one choice of the owner's, not a whole family. No pass or wipe runs meanwhile, so this
    /// waits for one in progress; `delete` must not call the runtime. A failure to queue goes to [`SyncHost::step_failed`]
    /// as `sync.delete_not_queued`.
    pub fn deleting<T, E>(
        &self,
        family: Family,
        delete: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let failed = |error: &str| self.host.step_failed("sync.delete_not_queued", error);
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        if self.wiping().load(Ordering::SeqCst) {
            return delete();
        }
        // No round has built the engines yet, or sync is off: the deletion is still queued for when it next runs.
        let mut built = None;
        if running.is_none() {
            match self.wipe_marked() {
                Ok(false) => match self.build() {
                    Ok(run) => built = Some(run),
                    Err(("sync_no_key" | "sync_no_device", _)) => {}
                    Err((code, _)) => failed(code),
                },
                Ok(true) => {}
                Err(error) => failed(&error),
            }
        }
        let Some(run) = running.as_mut().or(built.as_mut()) else {
            return delete();
        };
        let Some((_, engine)) = run.engines.iter_mut().find(|(f, _)| *f == family) else {
            return delete();
        };
        let store = self.host.store(family, &run.device);
        let ids = || -> SyncResult<BTreeSet<String>> {
            Ok(store.all()?.iter().map(|i| i.id().to_owned()).collect())
        };
        let before = ids();
        let out = delete()?;
        let queued = before.and_then(|before| {
            let after = ids()?;
            if before.len() > 1 && before.is_disjoint(&after) {
                return Err(SyncError::Persistence("every row is gone at once".into()));
            }
            // Only a row a pass has listed here and the zone is known to hold. A deletion queued for any other id
            // could erase a row another computer published under it, which this one never saw.
            let ledger = engine.ledger();
            let gone: Vec<String> = before
                .difference(&after)
                .filter(|id| {
                    ledger.listed.contains(*id)
                        && (ledger.remote_versions.contains_key(*id)
                            || ledger.aliases.contains_key(*id))
                })
                .cloned()
                .collect();
            engine.note_deleted_many(&gone, &BTreeSet::new())
        });
        if let Err(error) = queued {
            if self.host.switches().includes(family) {
                failed(&error.to_string());
            }
        }
        Ok(out)
    }

    /// The host's UI and command-line calls. Which of them need the owner is the host's to enforce before it calls.
    ///
    /// `sync.key.create` takes `replace` (a boolean, `false` when left out). No key is made while Drive cannot be read. Without
    /// `replace`, none is made for an account whose Drive holds sync records (`sync_key_elsewhere`). The host sends `true` only
    /// after the owner confirmed that no computer holds the old key; the new key then starts above every version those records
    /// say they are sealed under. It never replaces a key this computer holds, and removes nothing from Drive; a record left
    /// there under the old key is set aside and left as it is (CHANGELOG).
    pub fn call(&self, method: &str, params: &Value) -> Result<Value, Failure> {
        match method {
            "sync.status" => Ok(self.status_json()),
            "sync.drive.check" => self.store_check(),
            _ => self.owner_call(method, params),
        }
    }

    fn owner_call(&self, method: &str, params: &Value) -> Result<Value, Failure> {
        let keys = self.keys();
        match method {
            "sync.consent" => self.consent(params),
            "sync.key.create" => self.key_create(params),
            "sync.key.request" => self.key_request(params),
            "sync.key.accept" => self.key_accept(params),
            "sync.key.show" => keys
                .approve_show()
                .map(|(label, device, code)| json!({ "label": label, "device": device, "code": crate::format_code(&code) }))
                .map_err(|e| fail("sync_no_request", e)),
            "sync.key.approve" => keys
                .approve_commit(need(params, "typedCode")?)
                .map(|()| json!({ "approved": true }))
                .map_err(|e| fail("sync_code_refused", e)),
            "sync.revoke" => self.revoke(params),
            other => Err(fail("unknown_method", format!("unknown method: {other}"))),
        }
    }

    fn status_json(&self) -> Value {
        let switches = self.host.switches();
        let status = self.status.lock();
        let carried = match *self.carried.lock().unwrap_or_else(|e| e.into_inner()) {
            Some(report) => json!({
                "pushed": report.pushed,
                "applied": report.applied,
                "skipped": report.skipped,
            }),
            None => Value::Null,
        };
        json!({
            "enabled": switches.sync,
            "backend": match self.host.hosted() {
                Ok(None) => "drive",
                Ok(Some(_)) | Err(_) => "hosted",
            },
            "built": self.host.built(),
            "keyEnrolled": self.keys().enrolled(),
            "keyOutOfDate": self.keys().enrolled() && self.newer_key().load(Ordering::SeqCst),
            "lastPassMs": status.last_pass_ms,
            "families": status.families.iter().map(|(name, word)| json!({ "family": name, "outcome": word })).collect::<Vec<_>>(),
            "lease": Value::Null,
            "journal": carried,
            "consent": status.consent.iter().map(|(family, from, to)| json!({ "family": family, "from": from, "to": to })).collect::<Vec<_>>(),
            "lastError": status.last_error,
            "memoryHeldBack": self.host.held_back(),
        })
    }

    /// `sync.drive.check` asks the store in use, whichever it is.
    fn store_check(&self) -> Result<Value, Failure> {
        let remote = Remote::of(self.host)?;
        let Remote::Hosted(store) = &remote else {
            return self.drive_check();
        };
        remote.signed_in(self.host)?;
        let zone = self.host.words().journal_zone;
        let server = HttpBackend::new(
            store.client.clone(),
            store.tokens.clone(),
            HttpBackendConfig::new(&store.base_url, zone),
        );
        server
            .health()
            .and_then(|()| server.prepare())
            .map(|()| json!({ "ok": true }))
            .map_err(|error| remote.unread(&error))
    }

    fn drive_check(&self) -> Result<Value, Failure> {
        let (token, _) = self.host.access_token()?;
        let request = rightkit_http::Request::get("https://www.googleapis.com/drive/v3/files?spaces=appDataFolder&pageSize=1&fields=files(id)")
            .bearer(&token);
        let response = drive_client()
            .send(&request)
            .map_err(|_| fail("drive_unreachable", "Google Drive could not be reached"))?;
        match response.status {
            200 => Ok(json!({ "ok": true })),
            401 => Err(fail(
                SIGN_IN_AGAIN,
                "sign in to Google again: the saved sign-in is no longer accepted",
            )),
            403 => Ok(json!({
                "ok": false,
                "code": "drive_scope_needed",
                "message": self.host.words().drive_scope_needed,
            })),
            other => Ok(json!({ "ok": false, "code": "drive_refused", "status": other })),
        }
    }

    fn consent(&self, params: &Value) -> Result<Value, Failure> {
        let family = need(params, "family")?;
        let to = need(params, "to")?;
        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
        let run = running
            .as_mut()
            .ok_or_else(|| fail("sync_not_running", "sync is not running on this computer"))?;
        grant_consent(run, family, to)
            .map(|()| json!({ "granted": true }))
            .map_err(|e| match e {
                ConsentError::UnknownFamily => fail("invalid_request", "unknown family"),
                ConsentError::Refused(message) => fail("sync_consent_refused", message),
            })
    }

    fn require_direct_local(&self, device: &str) -> Result<(), Failure> {
        if self.host.on_direct_local_path(device) {
            Ok(())
        } else {
            Err(fail(DIRECT_REQUIRED, DIRECT_REQUIRED_TEXT))
        }
    }

    /// A second key for an account that has one cannot be opened by the first computer, and nothing of either arrives. So a key is
    /// made only where the store was reached and holds no record, or when the owner says the old key is lost (`replace`).
    fn key_create(&self, params: &Value) -> Result<Value, Failure> {
        let replace = match params.get("replace") {
            None => false,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| fail("invalid_request", "replace must be true or false"))?,
        };
        let keys = self.keys();
        // A key this computer holds is kept whatever the store says, so the store is read only to make one.
        let mut above = 0;
        if !keys.enrolled() {
            let remote = Remote::of(self.host)?;
            remote.signed_in(self.host)?;
            let zones = self
                .host
                .families()
                .iter()
                .map(|family| family.zone())
                .chain([self.host.words().journal_zone, REVOKED_ZONE])
                .map(|zone| remote.zone(zone));
            let unread = |e: SyncError| remote.unread(&e);
            if replace {
                above = highest_sealed_version(zones).map_err(unread)?;
            } else if holds_records(zones).map_err(unread)? {
                return Err(fail(
                    "sync_key_elsewhere",
                    "another of your computers already made the sync key: ask it to approve this one",
                ));
            }
        }
        let made = if replace {
            keys.create_replacement(above)
        } else {
            keys.create()
        };
        made.map(|created| json!({ "created": created }))
            .map_err(|e| fail("sync_key_unavailable", e))
    }

    fn key_request(&self, params: &Value) -> Result<Value, Failure> {
        let device = need(params, "device")?.to_owned();
        let label = text(params, "label").unwrap_or("this computer");
        self.require_direct_local(&device)?;
        let begin = self
            .keys()
            .request_begin(label)
            .map_err(|e| fail("sync_request_failed", e))?;
        let offered = self
            .host
            .peer_json(&device, "sync.key.begin", &json!({ "begin": b64(&begin) }))
            .map_err(peer_fail)?;
        let offer = unb64(offered["offer"].as_str().unwrap_or(""))?;
        let (reveal, code) = self
            .keys()
            .request_offer(&offer)
            .map_err(|e| fail("sync_request_failed", e))?;
        self.host
            .peer_json(
                &device,
                "sync.key.reveal",
                &json!({ "reveal": b64(&reveal) }),
            )
            .map_err(peer_fail)?;
        *self.requested.lock().unwrap_or_else(|e| e.into_inner()) = Some((device, None));
        *self.joining.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(
            json!({ "code": crate::format_code(&code), "next": "type this code on the approving computer, then type the code it shows here" }),
        )
    }

    fn key_accept(&self, params: &Value) -> Result<Value, Failure> {
        let joining = self
            .joining
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(device) = joining {
            self.require_direct_local(&device)?;
            return self.join(&device);
        }
        let typed = need(params, "typedCode")?;
        let (device, fetched) = self
            .requested
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| {
                fail(
                    "sync_no_request",
                    "no key request is in progress on this computer",
                )
            })?;
        self.require_direct_local(&device)?;
        let transfer = match fetched {
            Some(transfer) => transfer,
            None => {
                let answer = self
                    .host
                    .peer_json(&device, "sync.key.transfer", &json!({}))
                    .map_err(peer_fail)?;
                if answer["ready"] != true {
                    return Ok(
                        json!({ "pending": true, "next": "the approving computer has not typed this computer's code yet" }),
                    );
                }
                let transfer = unb64(answer["transfer"].as_str().unwrap_or(""))?;
                *self.requested.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some((device.clone(), Some(transfer.clone())));
                transfer
            }
        };
        self.keys()
            .request_accept(typed, &transfer)
            .map_err(|e| fail("sync_code_refused", e))?;
        self.newer_key().store(false, Ordering::SeqCst);
        *self.requested.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.joining.lock().unwrap_or_else(|e| e.into_inner()) = Some(device.clone());
        self.join(&device)
    }

    /// The key is here. A list that could not be reached is asked again by the next `sync.key.accept`, without a code.
    fn join(&self, device: &str) -> Result<Value, Failure> {
        self.host.join(&|message| {
            let answer = self
                .host
                .peer_json(device, "sync.key.transfer", &json!({ "join": message }))
                .map_err(peer_fail)?;
            // A version that does not know `join` answers as if asked for the key.
            if answer.get("ready").is_some() {
                return Err(fail(
                    "sync_peer_too_old",
                    "the approving computer needs a newer version of the app",
                ));
            }
            Ok(answer)
        })?;
        *self.joining.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(json!({ "installed": true }))
    }

    fn deliver(&self, device: &str, notice: &[u8]) -> Delivery {
        let told = json!({ "notice": b64(notice) });
        match self.host.peer_json(device, "sync.wipe", &told) {
            Ok(answer) if answer["outcome"] == "wiped" => Delivery::Wiped,
            Ok(_) => Delivery::NotAccepted,
            Err(_) => Delivery::Unreached,
        }
    }

    fn untold(&self) -> PathBuf {
        self.host.state_dir().join("untold")
    }

    /// Keeps the sealed notices for `device`, which [`SyncRuntime::tell_revoked`] carries to it.
    fn keep_untold(&self, device: &str, notices: &[Vec<u8>]) -> Result<(), String> {
        let notices: Vec<String> = notices.iter().map(|notice| b64(notice)).collect();
        let name = rightkit_fs::digest::sha256_bytes(device.as_bytes());
        let kept = json!({ "device": device, "notices": notices }).to_string();
        rightkit_fs::ensure_private_dir(&self.untold()).map_err(|e| e.to_string())?;
        rightkit_fs::atomic_write_private(&self.untold().join(name), kept.as_bytes())
            .map_err(|e| e.to_string())
    }

    /// Tries the wipe notices of the computers that did not answer their revoke, until each answers. The host may have taken such a
    /// computer off its server, so the link is the only way left. No lock is held: two computers may be telling each other.
    fn tell_revoked(&self) {
        let Ok(kept) = std::fs::read_dir(self.untold()) else {
            return;
        };
        for path in kept.flatten().map(|entry| entry.path()) {
            let Some(kept) = std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            else {
                continue;
            };
            let device = kept["device"].as_str().unwrap_or("");
            // Refused under every key: it wiped before, or was approved again with a newer one.
            let answered = kept["notices"].as_array().is_some_and(|notices| {
                notices
                    .iter()
                    .filter_map(|notice| unb64(notice.as_str()?).ok())
                    .map(|notice| self.deliver(device, &notice))
                    .find(|answer| *answer != Delivery::NotAccepted)
                    != Some(Delivery::Unreached)
            });
            if answered {
                if let Err(error) = std::fs::remove_file(&path) {
                    self.host
                        .step_failed("sync.wipe_not_kept", &error.to_string());
                }
            }
        }
    }

    fn revoke(&self, params: &Value) -> Result<Value, Failure> {
        let device = need(params, "device")?;
        *self.approved.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let manager = self
            .keys()
            .manager()
            .map_err(|e| fail("sync_key_unavailable", e))?;
        let issuer = self
            .host
            .device_id()
            .ok_or_else(|| fail("sync_no_device", "this computer has no device id yet"))?;
        let issued_at = rightkit_time::unix_millis_now() / 1000;
        let remote = Remote::of(self.host)?;
        let mut notices = Vec::new();
        let report = crate::revoke_device(
            &manager,
            &issuer,
            device,
            issued_at,
            |version, notice| {
                notices.push(notice.to_vec());
                let keys = Arc::new(KeysAt {
                    manager: manager.clone(),
                    app: self.keys().app(),
                    zone: REVOKED_ZONE,
                    version,
                });
                let zone = remote.sealed(REVOKED_ZONE, Arc::new(SyncKeys::new(keys)));
                crate::publish_revocation(zone.as_ref(), device, version, notice).is_ok()
            },
            |notice| self.deliver(device, notice),
        )
        .map_err(|e| fail("sync_revoke_failed", e.to_string()))?;
        if !report.notified {
            if let Err(error) = self.keep_untold(device, &notices) {
                self.host.step_failed("sync.wipe_not_kept", &error);
            }
        }
        self.forget_running();
        Ok(
            json!({ "notified": report.notified, "published": report.published, "olderKeysMissing": report.older_keys_missing, "rotated": true, "next": "approve each other computer again for the new key" }),
        )
    }

    /// A paired computer's call. `device` is the one the host authenticated on the link.
    pub fn on_peer(
        &self,
        device: &str,
        method: &str,
        params: &Value,
    ) -> Result<Value, (String, String)> {
        let refuse = |code: &str, message: &str| (code.to_string(), message.to_string());
        // A wipe is obeyed with sync off too: a revoked computer keeps its key and its copy otherwise.
        if method != "sync.wipe" && !self.host.switches().sync {
            return Err(refuse("sync_off", self.host.words().sync_off));
        }
        if method.starts_with("sync.key.") && !self.host.on_direct_local_path(device) {
            return Err(refuse(DIRECT_REQUIRED, DIRECT_REQUIRED_TEXT));
        }
        let keys = self.keys();
        match method {
            "sync.key.begin" => {
                if !keys.enrolled() {
                    return Err(refuse(
                        "sync_no_key",
                        "this computer holds no sync key to give",
                    ));
                }
                let begin = rightkit_crypto::base64_decode(params["begin"].as_str().unwrap_or(""))
                    .map_err(|_| refuse("invalid_request", "begin is not valid base64"))?;
                let (offer, label) = keys
                    .approve_begin(device, &begin)
                    .map_err(|e| ("sync_request_failed".to_string(), e))?;
                Ok(json!({ "offer": b64(&offer), "label": label }))
            }
            "sync.key.reveal" => {
                let reveal =
                    rightkit_crypto::base64_decode(params["reveal"].as_str().unwrap_or(""))
                        .map_err(|_| refuse("invalid_request", "reveal is not valid base64"))?;
                keys.approve_reveal(device, &reveal)
                    .map_err(|e| ("sync_request_failed".to_string(), e))?;
                Ok(json!({ "ok": true }))
            }
            "sync.key.transfer" if !params["join"].is_null() => {
                let approved = self.approved.lock().unwrap_or_else(|e| e.into_inner());
                if !approved
                    .as_ref()
                    .is_some_and(|(who, at)| who == device && at.elapsed() < APPROVED_FOR)
                {
                    return Err(refuse(
                        "sync_not_approved",
                        "the owner has not approved that computer here",
                    ));
                }
                // Held until the list has it: a revoke that comes now waits, so it is never undone by this.
                let enrolled = self.host.enrol(device, &params["join"]);
                drop(approved);
                enrolled.map_err(|(code, message)| (code.to_string(), message))
            }
            "sync.key.transfer" => Ok(match keys.approve_take_transfer(device) {
                Some(transfer) => {
                    *self.approved.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some((device.to_owned(), Instant::now()));
                    json!({ "ready": true, "transfer": b64(&transfer) })
                }
                None => json!({ "ready": false }),
            }),
            "sync.wipe" => {
                let notice =
                    rightkit_crypto::base64_decode(params["notice"].as_str().unwrap_or(""))
                        .map_err(|_| refuse("invalid_request", "notice is not valid base64"))?;
                let manager = keys
                    .manager()
                    .map_err(|e| ("sync_key_unavailable".to_string(), e))?;
                let me = self
                    .host
                    .device_id()
                    .ok_or_else(|| refuse("sync_no_device", "no device id"))?;
                let wipe = RevokeWipe::new(manager, me, self.host.copies())
                    .map_err(|e| ("sync_wipe_failed".to_string(), e.to_string()))?;
                let outcome = wipe
                    .handle_notice_with(&notice, || {
                        // The pass in progress stops at its next step. The lock is kept until the erase is over.
                        self.wiping().store(true, Ordering::SeqCst);
                        let mut running = self.running.lock().unwrap_or_else(|e| e.into_inner());
                        *running = None;
                        running
                    })
                    .map_err(|e| ("sync_wipe_failed".to_string(), e.to_string()))?;
                if outcome == NoticeOutcome::Wiped {
                    self.wipe_done();
                }
                Ok(json!({ "outcome": match outcome {
                    NoticeOutcome::Wiped => "wiped",
                    NoticeOutcome::NotForThisDevice => "not_for_this_device",
                    NoticeOutcome::Ignored => "ignored",
                } }))
            }
            other => Err(refuse(
                "unknown_method",
                &format!("unknown method: {other}"),
            )),
        }
    }
}

/// Whether any of the zones holds a record. A zone that was never made holds none.
fn holds_records(zones: impl Iterator<Item = Arc<dyn Backend>>) -> SyncResult<bool> {
    any_record(zones, |_| true)
}

/// The highest key version a record in the zones says it is sealed under, 0 when none does. A zone that cannot be read is an
/// error, never a lower answer.
fn highest_sealed_version(zones: impl Iterator<Item = Arc<dyn Backend>>) -> SyncResult<u32> {
    let mut highest = 0;
    any_record(zones, |record| {
        highest = highest.max(sealed_version(record).unwrap_or(0));
        false
    })?;
    Ok(highest)
}

/// Seals again under the current key the records of a zone that an older one seals: with `only`, just those that engine's ledger knows in
/// this very version. A record this computer cannot open is left. One written meanwhile is looked at again.
fn reseal_zone(
    zone: &dyn Backend,
    cipher: &RecordCipher,
    current: u32,
    only: Option<&SyncEngine<FamilyMapper>>,
) -> SyncResult<()> {
    for _ in 0..RESEAL_TRIES {
        let mut missed = false;
        any_page(zone, |page| {
            let mut again = Vec::new();
            for record in &page.records {
                if sealed_version(record).is_none_or(|version| version >= current) {
                    continue;
                }
                let Ok(plain) = cipher.open(record) else {
                    continue;
                };
                if only.is_none_or(|engine| synced(engine, &plain)) {
                    again.push(cipher.seal(&plain)?);
                }
            }
            for batch in again.chunks(zone.max_batch().max(1)) {
                for saved in zone.save_records(batch, SavePolicy::IfServerUnchanged)? {
                    match saved.result {
                        Err(SyncError::Conflict) => missed = true,
                        result => result?,
                    }
                }
            }
            Ok(false)
        })?;
        if !missed {
            return Ok(());
        }
    }
    Err(SyncError::Transient("the zone keeps changing".into()))
}

/// Whether `record` is what this computer last sent or took for that row.
fn synced(engine: &SyncEngine<FamilyMapper>, record: &RawRecord) -> bool {
    let ledger = engine.ledger();
    let Some(id) = record.text(field::ID) else {
        return false;
    };
    match record.date_ms(field::DELETED_AT) {
        Some(at) => ledger.tombstones.get(&id) == Some(&at),
        None => ledger.remote_versions.get(&id).is_some_and(|known| {
            known.record_name == record.record_name
                && Some(known.updated_at_ms) == record.date_ms(field::UPDATED_AT)
        }),
    }
}

/// Reads the zones' records until `found` answers true.
fn any_record(
    zones: impl Iterator<Item = Arc<dyn Backend>>,
    mut found: impl FnMut(&RawRecord) -> bool,
) -> SyncResult<bool> {
    for zone in zones {
        if any_page(zone.as_ref(), |page| {
            Ok(page.records.iter().any(&mut found))
        })? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Reads the zone's pages from the start until `found` answers true. A zone that is not there has none.
fn any_page(
    zone: &dyn Backend,
    mut found: impl FnMut(&ChangePage) -> SyncResult<bool>,
) -> SyncResult<bool> {
    let mut cursor = None;
    loop {
        let page = match zone.fetch_changes(cursor.as_deref()) {
            Ok(page) => page,
            Err(SyncError::ZoneMissing) => return Ok(false),
            Err(error) => return Err(error),
        };
        if found(&page)? {
            return Ok(true);
        }
        if !page.more_coming || page.new_token.is_none() {
            return Ok(false);
        }
        cursor = page.new_token;
    }
}

fn grant_consent(run: &mut Running, family: &str, to: &str) -> Result<(), ConsentError> {
    let (_, engine) = run
        .engines
        .iter_mut()
        .find(|(f, _)| family_word(*f) == family)
        .ok_or(ConsentError::UnknownFamily)?;
    engine
        .grant_consent(to, ConsentChoice::Merge)
        .map_err(|e| ConsentError::Refused(e.to_string()))
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
