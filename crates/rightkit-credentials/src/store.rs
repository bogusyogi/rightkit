use crate::backend::{system_backend, Backend, ConditionalDelete, Interaction};
use crate::error::{Error, Result};
use crate::namespace::{check_target, Namespace};
use crate::rotation::{lock_file_name, FileHold, RotationLock};
use crate::secret::Secret;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Create the directory a host passes to [`Config::rotation_lock_dir`] (and its parents) with the
/// and return it. On Unix the directory itself is made private to this user (`0700`), also when it
/// already exists with wider permissions, because the rotation lock refuses any other. The error is
/// `"credential lock directory {dir}: {error}"`.
pub fn create_rotation_lock_dir(dir: impl Into<PathBuf>) -> std::result::Result<PathBuf, String> {
    let dir = dir.into();
    private_dir(&dir)
        .map_err(|err| format!("credential lock directory {}: {err}", dir.display()))?;
    Ok(dir)
}

fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        builder.mode(0o700);
        builder.create(dir)?;
        if std::fs::metadata(dir)?.permissions().mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    builder.create(dir)
}

/// The store of `service` as the keyring crate lays credentials out ([`WindowsTarget::KeyringCompat`]),
/// interactive and refused under a guard. The error is `"could not open secure store: {error}"`,
/// or says that the platform has no secure storage.
///
/// [`WindowsTarget::KeyringCompat`]: crate::WindowsTarget::KeyringCompat
pub fn keyring_store(service: &str) -> std::result::Result<Store, String> {
    if !cfg!(any(windows, target_os = "macos", target_os = "linux")) {
        return Err("secure storage is not supported on this platform".to_string());
    }
    let namespace = Namespace::new(service)
        .map_err(|err| format!("could not open secure store: {err}"))?
        .windows_target(crate::WindowsTarget::KeyringCompat);
    Ok(Store::open(
        Config::new(namespace)
            .interaction(Interaction::Interactive)
            .guard_mode(GuardMode::Deny),
    ))
}

/// What a write may do to a credential that already exists. Every write a [`Store`] makes that
/// can replace a stored value goes through [`Store::put`] with one of these, chosen by the
/// caller; nothing replaces a value by default. This covers [`Store`] only: the
/// `apple_helper::AppleHelper` driver is a separate client of the Swift helper, outside `Store`
/// and its exclusion, and its `write` replaces by design (as in 0.1.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteIntent {
    /// Create the credential; if one exists, change nothing and report that it was not written.
    CreateOnly,
    /// Create the credential or overwrite the one that exists (a rotation, a user's "Save key").
    Replace,
}

/// Standard padded base64 (RFC 4648) of `bytes`. The only encoder this crate needs, for minted keys.
fn base64_standard(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Universal guard variable honoured by every app (in addition to the app's own variables).
pub const UNIVERSAL_GUARD_ENV: &str = "RIGHTKIT_NO_KEYCHAIN";

/// What a tripped guard does. It never touches the OS credential store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardMode {
    /// Every operation fails with [`Error::Guarded`] (e.g. an app guard such as `MYAPP_DISABLE_OS_KEYCHAIN`).
    /// The in-memory swap (`GuardMode::Memory`) is removed (rightkit-credentials 0.4.6): Adrian,
    /// 2026-11-03, "no dummy data, no fucking made up shit. real data. snapshot and restore."
    Deny,
}

#[derive(Clone)]
pub struct Config {
    namespace: Namespace,
    interaction: Interaction,
    guard_envs: Vec<String>,
    guard_mode: GuardMode,
    forced_guard: bool,
    timeout: Option<Duration>,
    backend: Option<Arc<dyn Backend>>,
    rotation_lock_dir: Option<PathBuf>,
    read_only: bool,
}

impl Config {
    pub fn new(namespace: Namespace) -> Self {
        Self {
            namespace,
            interaction: Interaction::NonInteractive,
            guard_envs: Vec::new(),
            guard_mode: GuardMode::Deny,
            forced_guard: false,
            timeout: None,
            backend: None,
            rotation_lock_dir: None,
            read_only: false,
        }
    }
    /// App-specific guard variable names, e.g. `MYAPP_NO_KEYCHAIN`. A guard is tripped by a
    /// variable that is set to anything except empty/`0`/`false`/`off`/`no`.
    pub fn guard_env(mut self, name: impl Into<String>) -> Self {
        self.guard_envs.push(name.into());
        self
    }
    pub fn guard_mode(mut self, mode: GuardMode) -> Self {
        self.guard_mode = mode;
        self
    }
    /// Force the guard from code, e.g. `.guard_when(cfg!(test), GuardMode::Deny)`; a consuming
    /// crate's own test binaries are not visible to this library.
    pub fn guard_when(mut self, condition: bool, mode: GuardMode) -> Self {
        if condition {
            self.forced_guard = true;
            self.guard_mode = mode;
        }
        self
    }
    pub fn interaction(mut self, mode: Interaction) -> Self {
        self.interaction = mode;
        self
    }
    /// Per-operation cap (default 5s non-interactive, 90s interactive).
    pub fn timeout(mut self, d: Duration) -> Self {
        self.timeout = Some(d);
        self
    }
    /// Replace the OS store (tests, isolated keychains). Guards still take precedence.
    pub fn backend(mut self, backend: Arc<dyn Backend>) -> Self {
        self.backend = Some(backend);
        self
    }
    /// The directory of the cross-process rotation lock files (`begin_rotation`,
    /// `commit_rotation`, `abort_rotation` and their `_of` forms). It must be an absolute path
    /// that is private to the current user (created `0700` on Unix; on Windows pick a directory
    /// under the user's profile), and EVERY process that rotates the same credential must use the
    /// same directory, for example the app's per-user runtime or state directory. A durable (OS)
    /// store refuses to rotate without it, because a process-local lock cannot exclude an
    /// abort/rebegin in another process; an injected non-durable backend does not need it.
    pub fn rotation_lock_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.rotation_lock_dir = Some(dir.into());
        self
    }

    /// Refuse every change. [`Store::put`], `set`, `add_if_absent`, `delete`, `delete_if_equals`,
    /// `set_isolated`, [`crate::slots`] and [`crate::key_slot`] writes and every rotation step
    /// (begin, commit, abort) answer [`Error::ReadOnly`] before the OS store or the rotation lock
    /// is touched. Reads are unchanged; a read that would have to create a value (a missing key in
    /// [`Store::get_or_create_key`]) is refused the same way. Every store derived from this one
    /// (`pinned`, `with_namespace`, `interactive` and the rest) is read-only too, and there is no
    /// way back. [`crate::apple_helper`] and `protected_key` do not use a `Config` and are not
    /// covered.
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }
}

pub(crate) fn env_tripped(name: &str) -> bool {
    match std::env::var(name) {
        Ok(v) => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "off" | "no"
        ),
        Err(std::env::VarError::NotUnicode(_)) => true,
        Err(_) => false,
    }
}

/// Non-secret description of how a store is wired (safe for diagnostics and `/health`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Diagnostics {
    pub namespace: String,
    pub backend: &'static str,
    pub interaction: &'static str,
    pub guard: Option<String>,
}

/// A handle on one namespace of one credential store.
///
/// ## Timeouts and retries
/// Every call runs on a worker thread so it can time out. A timed-out OS call cannot be
/// cancelled and keeps running. Mutations (`set`, `delete`, `add_if_absent`, `delete_if_equals`,
/// and so `get_or_create_key`) of one native credential are therefore serialised, and the
/// target stays claimed until the OS call actually returns: a call that is still within its
/// caller's deadline is waited for, and a retry that arrives while a timed-out call is still
/// running gets [`Error::InProgress`] instead of racing it (the stalled call could otherwise
/// finish later and overwrite the retry). Retry after a short delay. Reads are never refused for
/// this reason. The store a mutation addresses is decided once per call ([`Backend::pinned`]) and
/// both the exclusion and the write use that decision, so a default store that changes while an
/// earlier call is stalled cannot split them.
#[derive(Clone)]
pub struct Store {
    ns: Namespace,
    backend: Arc<dyn Backend>,
    mode: Interaction,
    timeout: Duration,
    guard: Option<(String, GuardMode)>,
    rotation_lock_dir: Option<PathBuf>,
    /// Set only on the bound store of one rotation invocation (`RotationHeld::bind`): every
    /// mutation's worker thread keeps this cross-process lock until its backend call returns.
    rotation_hold: Option<FileHold>,
    /// [`Config::read_only`].
    read_only: bool,
}

struct Denied(String);

impl Backend for Denied {
    fn name(&self) -> &'static str {
        "guard-deny"
    }
    fn get(&self, _: &Namespace, _: &str, _: Interaction) -> Result<Option<Secret>> {
        Err(Error::Guarded {
            guard: self.0.clone(),
        })
    }
    fn exists(&self, _: &Namespace, _: &str, _: Interaction) -> Result<bool> {
        Err(Error::Guarded {
            guard: self.0.clone(),
        })
    }
    fn set(&self, _: &Namespace, _: &str, _: &Secret, _: Interaction) -> Result<()> {
        Err(Error::Guarded {
            guard: self.0.clone(),
        })
    }
    fn add_if_absent(&self, _: &Namespace, _: &str, _: &Secret, _: Interaction) -> Result<bool> {
        Err(Error::Guarded {
            guard: self.0.clone(),
        })
    }
    fn delete(&self, _: &Namespace, _: &str, _: Interaction) -> Result<bool> {
        Err(Error::Guarded {
            guard: self.0.clone(),
        })
    }
    fn delete_if_equals(
        &self,
        _: &Namespace,
        _: &str,
        _: &Secret,
        _: Interaction,
    ) -> Result<ConditionalDelete> {
        Err(Error::Guarded {
            guard: self.0.clone(),
        })
    }
    #[cfg(target_os = "macos")]
    fn access_admits_only_self(
        &self,
        _: &Namespace,
        _: &str,
        _: &str,
        _: Interaction,
    ) -> Result<crate::macos::AccessProof> {
        Err(Error::Guarded {
            guard: self.0.clone(),
        })
    }
    #[cfg(target_os = "macos")]
    fn set_isolated(
        &self,
        _: &Namespace,
        _: &str,
        _: &Secret,
        _: &str,
        _: Interaction,
    ) -> Result<()> {
        Err(Error::Guarded {
            guard: self.0.clone(),
        })
    }
}

/// Serializes read→mint→persist inside this process; `add_if_absent` covers other processes.
static MINT_LOCK: Mutex<()> = Mutex::new(());

/// One process-local lock per credential target for whole rotation invocations (`rotation.rs`;
/// the cross-process layer is a lock file beside it). The
/// per-call [`TargetPermit`] below cannot span a rotation: it is released with each OS call,
/// so an abort/rebegin could land between commit's pending read and its primary write and the
/// stale commit would then overwrite the newer primary and delete the newer marker. Keyed like
/// the in-flight table (bound store identity + the backend's native credential identity), so
/// every `Store` reaching the same native credential takes the same rotation lock. Entries are
/// retained for the process; rotation targets are few and long-lived.
static ROTATION_LOCKS: Mutex<BTreeMap<TargetKey, Arc<std::sync::atomic::AtomicBool>>> =
    Mutex::new(BTreeMap::new());

/// Where a mutation of one credential target stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// The OS call is running and its caller is still waiting for it.
    Running,
    /// The OS call is still running but its caller gave up (timed out).
    Abandoned,
}

/// Identity of a credential target: the backend's store identity and the backend's identity for
/// the native credential ([`Backend::credential_identity`]). Stores that reach the same native
/// credential share a key, even when each was opened over its own backend instance.
type TargetKey = (String, String);

/// `Backend::exclusion_identity`, else the instance's allocation.
fn backend_identity(backend: &Arc<dyn Backend>) -> String {
    backend
        .exclusion_identity()
        .unwrap_or_else(|| format!("instance:{:p}", Arc::as_ptr(backend) as *const ()))
}

/// The ONE decision of which store a mutation addresses: the backend the mutation will run on and
/// the identity of the store it is bound to, both taken from the same [`Backend::pinned`] answer.
/// A backend that never changes target is used as it is. A pinned backend that cannot name its
/// store is refused: an unnamed store would be locked under the pinned object's own, throwaway
/// identity, which excludes nothing.
fn bind_mutation(backend: &Arc<dyn Backend>) -> Result<(Arc<dyn Backend>, String)> {
    match backend.pinned()? {
        Some(pinned) => {
            let identity = pinned.exclusion_identity().ok_or_else(|| {
                Error::Unavailable("a pinned backend must name the store it is bound to".into())
            })?;
            Ok((pinned, identity))
        }
        None => Ok((backend.clone(), backend_identity(backend))),
    }
}

/// Mutations in flight, one per target. A timed-out OS call cannot be cancelled and keeps
/// running on its worker thread; its entry stays here until that call returns, so a retry can
/// neither start beside it nor be overwritten by it.
static IN_FLIGHT: Mutex<BTreeMap<TargetKey, (u64, Slot)>> = Mutex::new(BTreeMap::new());
static IN_FLIGHT_CHANGED: Condvar = Condvar::new();
static NEXT_PERMIT: AtomicU64 = AtomicU64::new(1);

fn in_flight() -> MutexGuard<'static, BTreeMap<TargetKey, (u64, Slot)>> {
    IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The exclusive right to mutate one credential target. It lives on the worker thread and is
/// released when the OS call returns, not when the caller stops waiting.
struct TargetPermit {
    key: TargetKey,
    id: u64,
}

impl TargetPermit {
    /// Take the target. Another mutation of it that is still within its caller's deadline is
    /// waited for (until `deadline`); one whose caller already timed out is not waited for.
    /// Either way, a target that is still busy is `Error::InProgress`, never a second writer.
    fn acquire(key: TargetKey, op: &'static str, deadline: Instant) -> Result<Self> {
        let mut map = in_flight();
        loop {
            match map.get(&key).map(|(_, slot)| *slot) {
                None => {
                    let id = NEXT_PERMIT.fetch_add(1, Ordering::Relaxed);
                    map.insert(key.clone(), (id, Slot::Running));
                    return Ok(Self { key, id });
                }
                Some(Slot::Abandoned) => return Err(Error::InProgress { op }),
                Some(Slot::Running) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(Error::InProgress { op });
                    }
                    map = IN_FLIGHT_CHANGED
                        .wait_timeout(map, deadline - now)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
            }
        }
    }

    /// Handle the waiting caller keeps so it can mark this call abandoned when it times out.
    fn ticket(&self) -> (TargetKey, u64) {
        (self.key.clone(), self.id)
    }
}

impl Drop for TargetPermit {
    fn drop(&mut self) {
        let mut map = in_flight();
        if map.get(&self.key).is_some_and(|(id, _)| *id == self.id) {
            map.remove(&self.key);
        }
        drop(map);
        IN_FLIGHT_CHANGED.notify_all();
    }
}

/// The caller stopped waiting for the call that holds `ticket`; it is still running.
fn abandon(ticket: &(TargetKey, u64)) {
    let mut map = in_flight();
    if let Some(entry) = map.get_mut(&ticket.0) {
        if entry.0 == ticket.1 {
            entry.1 = Slot::Abandoned;
        }
    }
    drop(map);
    IN_FLIGHT_CHANGED.notify_all();
}

impl Store {
    /// Resolve guards and the backend. Infallible: a tripped guard yields a denying store, never the
    /// OS store.
    pub fn open(cfg: Config) -> Store {
        // Either an env trip or a caller-forced guard.
        let tripped = cfg
            .guard_envs
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(UNIVERSAL_GUARD_ENV))
            .find(|n| env_tripped(n))
            .map(str::to_string)
            .or_else(|| cfg.forced_guard.then(|| "forced-by-caller".to_string()));
        let timeout = cfg.timeout.unwrap_or(match cfg.interaction {
            Interaction::NonInteractive => Duration::from_secs(5),
            Interaction::Interactive => Duration::from_secs(90),
        });
        let (backend, guard): (Arc<dyn Backend>, _) = match tripped {
            Some(name) => match cfg.guard_mode {
                GuardMode::Deny => (
                    Arc::new(Denied(name.clone())),
                    Some((name, GuardMode::Deny)),
                ),
            },
            None => (cfg.backend.unwrap_or_else(system_backend), None),
        };
        Store {
            ns: cfg.namespace,
            backend,
            mode: cfg.interaction,
            timeout,
            guard,
            rotation_lock_dir: cfg.rotation_lock_dir,
            rotation_hold: None,
            read_only: cfg.read_only,
        }
    }

    pub fn namespace(&self) -> &Namespace {
        &self.ns
    }
    /// Resolve the current backend once and retain that store across later calls.
    /// Keep this handle across `begin_rotation`, external rekeying, and commit/abort when the
    /// default keychain might change. Ordinary handles continue following the current default.
    /// After a restart, reselect the original default keychain before recovery; an explicit
    /// production macOS file backend remains read/delete-only.
    pub fn pinned(&self) -> Result<Store> {
        let (backend, _) = bind_mutation(&self.backend)?;
        Ok(Store {
            backend,
            ..self.clone()
        })
    }
    /// Whether [`Config::read_only`] was set.
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// The refusal every change goes through.
    pub(crate) fn writable(&self, op: &'static str) -> Result<()> {
        if self.read_only {
            return Err(Error::ReadOnly { op });
        }
        Ok(())
    }

    pub fn guard_active(&self) -> bool {
        self.guard.is_some()
    }
    pub fn diagnostics(&self) -> Diagnostics {
        Diagnostics {
            namespace: self.ns.service().to_string(),
            backend: self.backend.name(),
            interaction: match self.mode {
                Interaction::NonInteractive => "non-interactive",
                Interaction::Interactive => "interactive",
            },
            guard: self.guard.as_ref().map(|(n, _)| n.clone()),
        }
    }

    /// Same store, with the cross-process rotation lock directory set (see
    /// [`Config::rotation_lock_dir`]).
    pub fn with_rotation_lock_dir(&self, dir: impl Into<PathBuf>) -> Store {
        Store {
            rotation_lock_dir: Some(dir.into()),
            ..self.clone()
        }
    }

    /// Same store whose mutations keep `hold` (the rotation lock file) until their backend call
    /// returns, even when the caller times out first.
    pub(crate) fn with_rotation_hold(&self, hold: Option<FileHold>) -> Store {
        Store {
            rotation_hold: hold,
            ..self.clone()
        }
    }

    /// Same backend and policy, another namespace (legacy services, `SecretRef.service`).
    pub fn with_namespace(&self, ns: Namespace) -> Store {
        Store { ns, ..self.clone() }
    }
    /// Same store, forced non-interactive: nothing it reads can raise an OS prompt. A store that
    /// is already non-interactive keeps its own timeout.
    pub fn non_interactive(&self) -> Store {
        let timeout = if self.mode == Interaction::NonInteractive {
            self.timeout
        } else {
            Duration::from_secs(5)
        };
        Store {
            mode: Interaction::NonInteractive,
            timeout,
            ..self.clone()
        }
    }
    /// Same store, interactive. Use only for an explicit user action such as "Save key".
    pub fn interactive(&self) -> Store {
        let timeout = if self.mode == Interaction::Interactive {
            self.timeout
        } else {
            Duration::from_secs(90)
        };
        Store {
            mode: Interaction::Interactive,
            timeout,
            ..self.clone()
        }
    }

    /// One bound store plus its whole-rotation lock for `account`
    /// (see `ROTATION_LOCKS` and `rotation.rs`). The store is bound once, here, through the
    /// same [`bind_mutation`] decision mutations use, and the account is named by the backend's
    /// native credential identity, so `begin`/`commit`/`abort` on any `Store` over the same
    /// native credential serialise against each other: in this process through the shared
    /// mutex, and across processes through the lock file named by the same identity in
    /// `rotation_lock_dir`. A durable backend with no lock directory is refused (fail closed):
    /// nothing would exclude another process. The caller takes the lock with
    /// [`RotationLock::acquire`] and uses the returned store for the whole invocation, including
    /// reads and cleanup.
    pub(crate) fn rotation_store(&self, account: &str) -> Result<(Store, RotationLock)> {
        check_target(&self.ns, account)?;
        let (backend, store) = bind_mutation(&self.backend)?;
        let credential = backend.credential_identity(&self.ns, account)?;
        let file = match &self.rotation_lock_dir {
            Some(dir) => {
                if !dir.is_absolute() {
                    return Err(Error::Invalid {
                        what: "rotation lock directory",
                        reason: "must be an absolute path".into(),
                    });
                }
                // Named by the canonical native store identity and credential identity ONLY,
                // never by `Backend::name` (a diagnostic label that differs between backends
                // reaching one keychain, for example the default and an explicit file), and not
                // by the per-allocation fallback of the in-process table. Every alias of one
                // native credential, in any process, therefore derives the same file.
                let identity = backend.exclusion_identity().unwrap_or_default();
                Some(dir.join(lock_file_name(&identity, &credential)))
            }
            None if backend.durable() => {
                return Err(Error::Unavailable(
                    "rotation on a durable credential store needs Config::rotation_lock_dir, a lock directory shared by every process"
                        .into(),
                ));
            }
            None => None,
        };
        let key = (store, credential);
        let mut locks = ROTATION_LOCKS
            .lock()
            .map_err(|_| Error::Unavailable("rotation lock registry poisoned".into()))?;
        let local = locks
            .entry(key)
            .or_insert_with(|| Arc::new(std::sync::atomic::AtomicBool::new(false)))
            .clone();
        Ok((
            Store {
                backend,
                ..self.clone()
            },
            RotationLock::new(local, file, self.timeout),
        ))
    }

    /// Native exclusion key for this backend and account. Pin a mutable default store
    /// before retaining this identity across operations.
    pub(crate) fn mutation_target(&self, account: &str) -> Result<(String, String)> {
        check_target(&self.ns, account)?;
        Ok((
            backend_identity(&self.backend),
            self.backend.credential_identity(&self.ns, account)?,
        ))
    }

    /// Whether a mutation of `account` is inside a backend call right now, including one whose
    /// caller timed out. Non-blocking.
    pub(crate) fn mutation_in_flight(&self, account: &str) -> Result<bool> {
        let key = self.mutation_target(account)?;
        Ok(in_flight().contains_key(&key))
    }

    /// Called under the rotation lock before changing its marker. A timed-out primary write
    /// still owns its target: abort/rebegin must not retire its recovery value until it returns.
    pub(crate) fn rotation_ready(&self, account: &str) -> Result<()> {
        let key = self.mutation_target(account)?;
        let deadline = Instant::now()
            .checked_add(self.timeout)
            .unwrap_or_else(Instant::now);
        drop(TargetPermit::acquire(key, "rotation", deadline)?);
        Ok(())
    }

    fn run<T: Send + 'static>(
        &self,
        op: &'static str,
        account: &str,
        mutation: bool,
        f: impl FnOnce(Arc<dyn Backend>, Namespace, String, Interaction) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.run_admitted(op, account, mutation, None, f)
            .map(|value| value.expect("unconditional store call always runs"))
    }

    /// Admission runs on the mutation worker AFTER the native target has been claimed, directly
    /// before the backend call. Returning false means no backend call ran. A true answer is the
    /// operation's admission point: shutdown may abandon it, but cannot cancel it afterwards.
    fn run_admitted<T: Send + 'static>(
        &self,
        op: &'static str,
        account: &str,
        mutation: bool,
        admission: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
        f: impl FnOnce(Arc<dyn Backend>, Namespace, String, Interaction) -> Result<T> + Send + 'static,
    ) -> Result<Option<T>> {
        check_target(&self.ns, account)?;
        // Every change a `Store` makes is a mutation run through here.
        if mutation {
            self.writable(op)?;
        }
        let started = Instant::now();
        // A timeout too large to add to the clock is treated as "a year".
        let deadline = started
            .checked_add(self.timeout)
            .unwrap_or_else(|| started + Duration::from_secs(365 * 24 * 60 * 60));
        // Mutations of one native target run one at a time, and a call that timed out keeps its
        // place until the OS returns: a retry is refused rather than raced.
        let (backend, permit) = if mutation {
            // The store is decided ONCE, here, and the mutation runs on the backend that decision
            // returned: the exclusion key and the write cannot name different stores even if the
            // OS default changes while an earlier call is stalled (`bind_mutation`).
            let (backend, store) = bind_mutation(&self.backend)?;
            // The BACKEND says which native credential this is (service and account on macOS,
            // the normalised target on Windows), so two stores that reach one native item
            // through different Windows prefixes still exclude each other.
            let key = (store, backend.credential_identity(&self.ns, account)?);
            (backend, Some(TargetPermit::acquire(key, op, deadline)?))
        } else {
            (self.backend.clone(), None)
        };
        let ticket = permit.as_ref().map(TargetPermit::ticket);
        // A mutation inside a rotation carries the cross-process lock into its worker: a call
        // that times out is still running, and the rotation must stay exclusive until it ends.
        let hold = if mutation {
            self.rotation_hold.clone()
        } else {
            None
        };
        let (ns, acct, mode) = (self.ns.clone(), account.to_string(), self.mode);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = if admission.as_ref().is_none_or(|admit| admit()) {
                f(backend, ns, acct, mode).map(Some)
            } else {
                Ok(None)
            };
            // Released before the result is sent, so a caller that has its answer can retry at once.
            drop(permit);
            drop(hold);
            let _ = tx.send(result);
        });
        // An abandoned thread stays blocked in the OS call until a prompt is dismissed, then exits.
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(result) => result,
            Err(_) => {
                if let Some(ticket) = &ticket {
                    abandon(ticket);
                }
                Err(Error::Timeout {
                    op,
                    secs: self.timeout.as_secs(),
                })
            }
        }
    }

    /// `Ok(None)` only when the store authoritatively reports the item absent.
    pub fn get(&self, account: &str) -> Result<Option<Secret>> {
        self.run("get", account, false, |b, ns, a, m| b.get(&ns, &a, m))
    }
    /// [`Store::get`] as text: `Ok(None)` only when the store authoritatively reports the item
    /// absent; a value that is not UTF-8 and every store error is `Err` with the error's text
    /// (never the secret value).
    pub fn get_text(&self, account: &str) -> std::result::Result<Option<String>, String> {
        match self.get(account) {
            Ok(Some(secret)) => secret
                .expose_str()
                .map(|s| Some(s.to_owned()))
                .map_err(|e| e.to_string()),
            Ok(None) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }
    /// Passive presence. Never requests secret bytes and never prompts.
    pub fn exists(&self, account: &str) -> Result<bool> {
        self.run("presence", account, false, |b, ns, a, m| {
            b.exists(&ns, &a, m)
        })
    }
    /// The one write primitive. `Ok(true)` when the value was written, `Ok(false)` only for
    /// [`WriteIntent::CreateOnly`] when a credential already exists (nothing was changed). The
    /// check and the write are ONE backend call made under this target's exclusion
    /// (`add_if_absent`, never a presence check followed by a write), so a credential saved by
    /// another writer in between is never overwritten by [`WriteIntent::CreateOnly`]. An empty
    /// secret is rejected; use [`Store::delete`].
    pub fn put(&self, account: &str, secret: &Secret, intent: WriteIntent) -> Result<bool> {
        if secret.is_empty() {
            return Err(Error::Invalid {
                what: "secret",
                reason: "empty (use delete)".into(),
            });
        }
        let s = secret.clone();
        match intent {
            WriteIntent::Replace => self.run("set", account, true, move |b, ns, a, m| {
                b.set(&ns, &a, &s, m).map(|()| true)
            }),
            WriteIntent::CreateOnly => self.run("add", account, true, move |b, ns, a, m| {
                b.add_if_absent(&ns, &a, &s, m)
            }),
        }
    }
    /// Slot writes use the same binding, target permit and atomic add as public writes. `None`
    /// means shutdown refused admission on the worker, before any backend mutation.
    pub(crate) fn put_admitted(
        &self,
        account: &str,
        secret: &Secret,
        intent: WriteIntent,
        admission: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Result<Option<bool>> {
        if secret.is_empty() {
            return Err(Error::Invalid {
                what: "secret",
                reason: "empty (use delete)".into(),
            });
        }
        let secret = secret.clone();
        let op = match intent {
            WriteIntent::Replace => "set",
            WriteIntent::CreateOnly => "add",
        };
        self.run_admitted(
            op,
            account,
            true,
            Some(admission),
            move |b, ns, a, m| match intent {
                WriteIntent::Replace => b.set(&ns, &a, &secret, m).map(|()| true),
                WriteIntent::CreateOnly => b.add_if_absent(&ns, &a, &secret, m),
            },
        )
    }

    /// Create or replace: [`Store::put`] with [`WriteIntent::Replace`]. The method name is the
    /// caller's statement of intent; code that must not overwrite uses [`Store::put`] with
    /// [`WriteIntent::CreateOnly`] or [`Store::add_if_absent`].
    pub fn set(&self, account: &str, secret: &Secret) -> Result<()> {
        self.put(account, secret, WriteIntent::Replace).map(|_| ())
    }
    pub fn set_str(&self, account: &str, value: &str) -> Result<()> {
        self.set(account, &Secret::from_string(value))
    }
    /// macOS only. Read-only proof that `account`'s keychain item can be read only by the running
    /// process: [`crate::macos::AccessProof::SelfOnly`] when every access entry that authorizes
    /// reading the secret trusts exactly this process and the partition list (if any) names only
    /// `team_id`; `Absent` when there is no item; `Foreign` when it is anything else. An access
    /// object that cannot be read is an `Err`, never `SelfOnly`. No secret is read and nothing is
    /// changed. `team_id` is the ten-character Apple team identifier of the running app.
    #[cfg(target_os = "macos")]
    pub fn access_admits_only_self(
        &self,
        account: &str,
        team_id: &str,
    ) -> Result<crate::macos::AccessProof> {
        let team = team_id.to_string();
        self.run("access", account, false, move |b, ns, a, m| {
            b.access_admits_only_self(&ns, &a, &team, m)
        })
    }
    /// macOS only. Create `account` with an access control that trusts only the running process,
    /// on the same pinned keychain and under the same per-target exclusion as [`Store::put`]. An
    /// existing item is updated in place only when [`Store::access_admits_only_self`] proves it
    /// self-only (its access is kept); an existing item that is not proven is refused with
    /// `Error::Unavailable` and neither changed nor deleted. A new item is read back and deleted
    /// again if its access is not proven. An empty secret is rejected.
    #[cfg(target_os = "macos")]
    pub fn set_isolated(&self, account: &str, secret: &Secret, team_id: &str) -> Result<()> {
        let secret = secret.clone();
        let team = team_id.to_string();
        self.run("set", account, true, move |b, ns, a, m| {
            b.set_isolated(&ns, &a, &secret, &team, m)
        })
    }
    /// `Ok(true)` if an item was removed.
    pub fn delete(&self, account: &str) -> Result<bool> {
        self.run("delete", account, true, |b, ns, a, m| b.delete(&ns, &a, m))
    }
    /// Remove the item only if it still holds `expected`, as one step the store's writers cannot
    /// interleave with (see [`Backend::delete_if_equals`]). [`ConditionalDelete::Unsupported`]
    /// means nothing was removed.
    pub fn delete_if_equals(&self, account: &str, expected: &Secret) -> Result<ConditionalDelete> {
        let e = expected.clone();
        self.run("delete", account, true, move |b, ns, a, m| {
            b.delete_if_equals(&ns, &a, &e, m)
        })
    }
    /// [`Store::put`] with [`WriteIntent::CreateOnly`]: `Ok(false)` when a credential exists.
    pub fn add_if_absent(&self, account: &str, secret: &Secret) -> Result<bool> {
        self.put(account, secret, WriteIntent::CreateOnly)
    }

    /// Whether this store keeps what it is given beyond the process: no guard is active and the
    /// backend says it is [`Backend::durable`]. A guarded store denies and is never
    /// durable. Destructive migration requires it of its destination.
    pub fn is_durable(&self) -> bool {
        self.guard.is_none() && self.backend.durable()
    }

    /// The key the service manager sealed for this service, for a headless Linux host that has no
    /// Secret Service. It reads one file of the private directory named by `CREDENTIALS_DIRECTORY`
    /// (systemd `LoadCredentialEncrypted=` or `ImportCredential=`), refusing a directory or file that
    /// is a link, is not the current user's, is open to group or others, or is not 32 to 4096 bytes.
    /// The key is only read: nothing is written, minted or cached, and there is no fallback to a
    /// file, the environment or memory. Every other system answers [`Error::Unavailable`]. A host
    /// derives its per-purpose keys from this one with a KDF; the vault process alone holds the
    /// variable, so an agent's shell cannot read the key.
    pub fn sealed_service_key(name: &str) -> Result<Secret> {
        #[cfg(target_os = "linux")]
        {
            crate::linux::read_sealed_key(name)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = name;
            Err(Error::Unavailable(
                "a sealed service key is read from the service manager on Linux only".into(),
            ))
        }
    }

    /// A fresh random key of `bytes` (16..=1024) random bytes from the OS CSPRNG, as standard
    /// base64 text, the same form [`Store::get_or_create_key`] stores. Nothing is stored; use it
    /// for a rotation key (`begin_rotation`). An RNG failure is an error, never a weak key.
    pub fn generate_key(bytes: usize) -> Result<Secret> {
        if !(16..=1024).contains(&bytes) {
            return Err(Error::Invalid {
                what: "key length",
                reason: "must be 16..=1024 bytes".into(),
            });
        }
        let mut raw = zeroize::Zeroizing::new(vec![0u8; bytes]);
        getrandom::fill(&mut raw).map_err(|_| Error::Unavailable("OS CSPRNG failed".into()))?;
        Ok(Secret::from_string(base64_standard(&raw)))
    }

    /// Get-or-create a random key (SQLCipher DB key etc.), returned as standard base64 text
    /// (compatible with the `<prefix>/<account>` shape). A read failure is NEVER treated as absence: only an
    /// authoritative "absent" mints, and creation is add-if-absent so concurrent processes adopt
    /// the winner's key. Returns the key and whether this call created it.
    pub fn get_or_create_key(&self, account: &str, bytes: usize) -> Result<(Secret, bool)> {
        if !(16..=1024).contains(&bytes) {
            return Err(Error::Invalid {
                what: "key length",
                reason: "must be 16..=1024 bytes".into(),
            });
        }
        let _mint = MINT_LOCK
            .lock()
            .map_err(|_| Error::Unavailable("mint lock poisoned".into()))?;
        if let Some(existing) = self.get(account)?.filter(|s| !s.is_empty()) {
            return Ok((existing, false));
        }
        let fresh = Self::generate_key(bytes)?;
        if self.add_if_absent(account, &fresh)? {
            return Ok((fresh, true));
        }
        match self.get(account)?.filter(|s| !s.is_empty()) {
            Some(winner) => Ok((winner, false)),
            None => Err(Error::Backend {
                op: "get_or_create_key",
                code: 0,
            }),
        }
    }
}

#[cfg(test)]
mod base64_tests {
    use super::{base64_standard, Store};

    #[test]
    fn generate_key_is_fresh_sized_and_bounded() {
        let a = Store::generate_key(32).unwrap();
        let b = Store::generate_key(32).unwrap();
        assert_eq!(a.len(), 44);
        assert!(!a.ct_eq(&b));
        assert!(Store::generate_key(15).is_err());
        assert!(Store::generate_key(1025).is_err());
    }

    #[test]
    fn matches_rfc4648_vectors() {
        for (raw, want) in [
            (&b""[..], ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (b"fooba", "Zm9vYmE="),
            (b"foobar", "Zm9vYmFy"),
            (&[0xfb, 0xff, 0xbf], "+/+/"),
        ] {
            assert_eq!(base64_standard(raw), want);
        }
    }
}
