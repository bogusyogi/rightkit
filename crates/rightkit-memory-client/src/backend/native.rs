//! `MemoryBackend` and Adapt client over the independent `membrane` CLI.
//!
//! Everything here goes through `crate::membrane::MembraneBackend`; each CLI call is a
//! child process bounded by the adapter's hard timeout, and each async call is additionally
//! bounded by the caller's [`CallContext`] deadline and cancellation.
//!
//! Mapping notes (the CLI is narrower than the old resident protocol):
//!
//! * `put`, `try_put`, `save`: `membrane memory push --name --scope --tier --json --stdin`; the
//!   id is the one admission assigns. A binary without those flags refuses the push, and a tier
//!   other than `semantic` is refused before it.
//! * `remember`: `membrane memory push --stdin` stores the content bytes verbatim, unnamed and
//!   unscoped; keywords are not sent.
//! * `remember_consolidated`: no server-side dedupe exists. An exact (trimmed) content match
//!   in the top search hit returns `Ok(None)`; anything else is pushed. The similarity
//!   `threshold` is not used, so near-duplicates are kept rather than risk losing a memory.
//! * `recall_for_repository`: `memory search --repo`; Membrane scopes the search.
//! * `recall_scored`/`search`: `memory search`. For callers that still pass a scope list,
//!   `scopes` is applied client-side to items that carry a scope; items with no scope or
//!   `global` stay.
//! * `list`: `memory list` (the `scope` argument cannot be forwarded and is ignored).
//! * `entries`, `get_full`, `activity_json`, `embedder_dim`: no CLI equivalent, explicit error.
//! * `record_injections`, `log_recall_with_replay`: telemetry only; Pulse records injections
//!   itself, so these succeed as no-ops.

use crate::backend::contract::{CallContext, MemoryBackend};
use crate::backend::error::{MemoryBackendError, MemoryBackendErrorKind};
use crate::backend::types::{
    normalize_scope, BackendBinding, BackendIdentity, FullMemoryRecord, JsonValue, MemoryEntry,
    MemoryId, MemoryListRow, MemoryTier, SaveOutcome, SavedMemory, Score,
};
use crate::membrane::{
    candidates, verify_candidates, ContextPull, LocatorRoots, MembraneBackend, MembraneCli,
    MembraneError, MembraneOutcome, MemoryItem, MemoryPlacement, Off, PayloadCandidate,
    PayloadRefusal, Unavailable, VerifiedPayload, OFF_REASON, SIGNED_MANIFEST_FILE,
};
use async_trait::async_trait;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Error text for operations Pulse's CLI does not expose yet.
pub const NOT_AVAILABLE_VIA_CLI: &str = "not available via Membrane CLI (Orthic-Labs/pulse#129)";

static OFF: Unavailable = Unavailable;

/// A payload that passed verification, with the adapter that runs it.
struct Resolved {
    cli: MembraneCli,
    payload: VerifiedPayload,
}

enum Inner {
    /// An explicit adapter (a test binary, a custom timeout): only the `where` check applies.
    Cli {
        cli: MembraneCli,
        /// `membrane where --json` check, run once on first use (never at construction).
        verified: OnceLock<Result<(), String>>,
    },
    /// The installed payload: found at construction, verified (owner, artifact, protocol) once
    /// on first use.
    Located {
        candidates: Vec<PayloadCandidate>,
        stamps: Vec<Vec<Option<FileStamp>>>,
        resolved: OnceLock<Result<Box<Resolved>, PayloadRefusal>>,
    },
    /// No payload is on the machine.
    Off,
}

impl Inner {
    fn resolved(&self) -> Option<&Result<Box<Resolved>, PayloadRefusal>> {
        match self {
            Inner::Located {
                candidates,
                resolved,
                ..
            } => Some(resolved.get_or_init(|| {
                verify_candidates(candidates).map(|payload| {
                    Box::new(Resolved {
                        cli: MembraneCli::new(payload.binary.clone()),
                        payload,
                    })
                })
            })),
            _ => None,
        }
    }

    fn backend(&self) -> Result<&dyn MembraneBackend, String> {
        match self {
            Inner::Off => Ok(&OFF),
            Inner::Located { .. } => match self.resolved() {
                Some(Ok(resolved)) => Ok(&resolved.cli),
                Some(Err(refusal)) => Err(refusal.reason()),
                None => Ok(&OFF),
            },
            Inner::Cli { cli, verified } => {
                match verified.get_or_init(|| cli.verify().map(|_| ()).map_err(|e| e.to_string())) {
                    Ok(()) => Ok(cli),
                    Err(reason) => Err(reason.clone()),
                }
            }
        }
    }

    fn run<T>(
        &self,
        f: impl FnOnce(&dyn MembraneBackend) -> Result<T, MembraneError>,
    ) -> Result<T, MembraneError> {
        match self.backend() {
            Ok(backend) => f(backend),
            // A refused payload carries its typed `off: <token>` reason as it is.
            Err(reason) if MembraneOutcome::from_off_reason(&reason).is_some() => {
                Err(MembraneError::Unavailable(reason))
            }
            Err(reason) => Err(MembraneError::Unavailable(format!(
                "off: membrane unusable: {reason}"
            ))),
        }
    }
}

/// Where a handle stands: no payload on the machine, bound to a verified one, or a payload that
/// was found and refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingState {
    Unbound,
    Bound,
    Refused,
}

#[derive(Clone)]
struct Shared {
    handle: MembraneHandle,
    epoch: u64,
}

static SHARED: RwLock<Option<Shared>> = RwLock::new(None);
static ROOTS: RwLock<(u64, Option<LocatorRoots>)> = RwLock::new((0, None));

const REBIND_ATTEMPTS: usize = 8;

fn locator_snapshot() -> (u64, LocatorRoots) {
    let held = ROOTS.read().unwrap_or_else(|e| e.into_inner());
    (
        held.0,
        held.1.clone().unwrap_or_else(LocatorRoots::installed),
    )
}

fn locator_generation() -> u64 {
    ROOTS.read().unwrap_or_else(|e| e.into_inner()).0
}

pub(crate) fn locator_roots() -> LocatorRoots {
    locator_snapshot().1
}

fn epoch_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1, |since| (since.as_millis() as u64).max(1))
}

/// Length and modification time of one file; `None` when it cannot be read.
type FileStamp = (u64, Option<SystemTime>);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

/// What a candidate's verification reads: the binary and the runtime manifests stored beside it
/// (`manifest.json` for the shared runtime's SHA-256, [`SIGNED_MANIFEST_FILE`] for the signed
/// record). A change to any of them can change the verdict, so the fast path compares all.
fn payload_stamps(binary: &Path) -> Vec<Option<FileStamp>> {
    let beside = |name: &str| binary.parent().and_then(|dir| file_stamp(&dir.join(name)));
    vec![
        file_stamp(binary),
        beside("manifest.json"),
        beside(SIGNED_MANIFEST_FILE),
    ]
}

fn shared_slot() -> (MembraneHandle, u64) {
    if let Some(held) = SHARED.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return (held.handle.clone(), held.epoch);
    }
    let mut slot = SHARED.write().unwrap_or_else(|e| e.into_inner());
    let held = slot.get_or_insert_with(|| Shared {
        handle: MembraneHandle::connect(),
        epoch: epoch_now(),
    });
    (held.handle.clone(), held.epoch)
}

/// Shared, cheaply cloneable access to the located `membrane` binary.
#[derive(Clone)]
pub struct MembraneHandle {
    inner: Arc<Inner>,
}

impl MembraneHandle {
    /// Find the independently installed Membrane CLI. Touches the filesystem only; the payload is verified (owner,
    /// artifact, protocol) lazily on first call, and nothing unverified is run.
    pub fn connect() -> Self {
        Self::connect_in(&locator_roots())
    }

    fn connect_in(roots: &LocatorRoots) -> Self {
        let candidates = candidates(roots);
        let inner = if candidates.is_empty() {
            Inner::Off
        } else {
            let stamps = candidates
                .iter()
                .map(|candidate| payload_stamps(&candidate.binary))
                .collect();
            Inner::Located {
                candidates,
                stamps,
                resolved: OnceLock::new(),
            }
        };
        Self {
            inner: Arc::new(inner),
        }
    }

    /// For an embedding host that keeps its payloads in folders of its own: discovery for
    /// [`Self::connect`] and the process-wide handle reads `roots` instead of the machine's
    /// installed locations. Every payload found there is still verified (owner, artifact,
    /// protocol) before it runs. Takes effect at the next [`Self::refresh`].
    pub fn use_locator_roots(roots: LocatorRoots) {
        let mut held = ROOTS.write().unwrap_or_else(|e| e.into_inner());
        held.0 += 1;
        held.1 = Some(roots);
    }

    /// The one process-wide handle, shared by the memory backend, `DaemonState.membrane` and the
    /// transcript exporter. While no payload is on the machine each call looks again (the
    /// filesystem only), so a Membrane that installs after this process started is picked up
    /// without a restart. A payload that was found, verified or refused is kept until
    /// [`Self::refresh`] rebinds it.
    pub fn shared() -> Self {
        Self::shared_with_epoch().0
    }

    /// The process-wide handle and the epoch it is bound under, read together.
    pub fn shared_with_epoch() -> (Self, u64) {
        let (handle, epoch) = shared_slot();
        if handle.is_off() {
            return Self::rebind();
        }
        (handle, epoch)
    }

    /// The epoch of the process-wide binding: a Unix-millisecond stamp, never 0, that rises on
    /// every rebind and does not change while the binding holds.
    pub fn epoch() -> u64 {
        Self::shared_with_epoch().1
    }

    /// Look for the payload again and return the process-wide handle. A binding that has not
    /// changed (still absent, the same payload still in use, or the same refusal) is kept as it
    /// is and its epoch stays. Any other change swaps the handle and raises the epoch.
    pub fn refresh() -> Self {
        Self::rebind().0
    }

    fn rebind() -> (Self, u64) {
        for _ in 0..REBIND_ATTEMPTS {
            let (current, epoch) = shared_slot();
            let (generation, roots) = locator_snapshot();
            let fresh = Self::connect_in(&roots);
            if current.same_binding_as(&fresh) {
                let slot = SHARED.read().unwrap_or_else(|e| e.into_inner());
                let settled = locator_generation() == generation
                    && slot.as_ref().is_none_or(|held| {
                        held.epoch == epoch && Arc::ptr_eq(&held.handle.inner, &current.inner)
                    });
                if settled {
                    return (current, epoch);
                }
                continue;
            }
            let fresh_identity = fresh.identity();
            let unchanged = current.identity() == fresh_identity;
            let mut slot = SHARED.write().unwrap_or_else(|e| e.into_inner());
            let superseded = locator_generation() != generation
                || slot.as_ref().is_some_and(|held| {
                    held.epoch != epoch || !Arc::ptr_eq(&held.handle.inner, &current.inner)
                });
            if superseded {
                continue;
            }
            if unchanged {
                *slot = Some(Shared {
                    handle: fresh.clone(),
                    epoch,
                });
                return (fresh, epoch);
            }
            let next = slot
                .as_ref()
                .map_or_else(epoch_now, |held| epoch_now().max(held.epoch + 1));
            *slot = Some(Shared {
                handle: fresh.clone(),
                epoch: next,
            });
            return (fresh, next);
        }
        shared_slot()
    }

    fn same_binding_as(&self, other: &Self) -> bool {
        match (&*self.inner, &*other.inner) {
            (Inner::Off, Inner::Off) => true,
            (
                Inner::Located {
                    candidates: held,
                    stamps: held_stamps,
                    resolved,
                },
                Inner::Located {
                    candidates, stamps, ..
                },
            ) => {
                held == candidates
                    && held_stamps == stamps
                    && !matches!(resolved.get(), Some(Err(_)))
            }
            _ => false,
        }
    }

    /// What a binding is: its state, the payload (or refusal text), and the roots it was found in.
    /// Only a refusal is keyed on the candidate paths as well as its text, so two different roots
    /// that fail with the same words are two bindings.
    fn identity(&self) -> (BindingState, Option<String>, Vec<PathBuf>) {
        let roots: Vec<PathBuf> = match &*self.inner {
            Inner::Located { candidates, .. } => candidates
                .iter()
                .map(|candidate| candidate.binary.clone())
                .collect(),
            _ => Vec::new(),
        };
        match self.binding_state() {
            BindingState::Unbound => (BindingState::Unbound, None, Vec::new()),
            BindingState::Bound => (
                BindingState::Bound,
                self.verified_payload().map(|payload| {
                    payload
                        .artifact_digest
                        .unwrap_or_else(|| payload.binary.display().to_string())
                }),
                Vec::new(),
            ),
            BindingState::Refused => (BindingState::Refused, self.off_reason(), roots),
        }
    }

    /// Whether this handle is bound to a verified payload, found none, or was refused. May run
    /// the verification (bounded).
    pub fn binding_state(&self) -> BindingState {
        match &*self.inner {
            Inner::Off => BindingState::Unbound,
            Inner::Cli { .. } => match self.inner.backend() {
                Ok(_) => BindingState::Bound,
                Err(_) => BindingState::Refused,
            },
            Inner::Located { .. } => match self.inner.resolved() {
                Some(Ok(_)) => BindingState::Bound,
                _ => BindingState::Refused,
            },
        }
    }

    /// The verified adapter, or `None` when no payload is present or it failed verification.
    pub fn verified_cli(&self) -> Option<MembraneCli> {
        match &*self.inner {
            Inner::Off => None,
            Inner::Cli { cli, .. } => self.inner.backend().ok().map(|_| cli.clone()),
            Inner::Located { .. } => match self.inner.resolved() {
                Some(Ok(resolved)) => Some(resolved.cli.clone()),
                _ => None,
            },
        }
    }

    /// The payload in use, as verification established it (its canonical path, where it was
    /// found and its digest). `None` for an explicit adapter, an absent payload and a refused
    /// one. May run the verification (bounded).
    pub fn verified_payload(&self) -> Option<VerifiedPayload> {
        match self.inner.resolved() {
            Some(Ok(resolved)) => Some(resolved.payload.clone()),
            _ => None,
        }
    }

    /// Why the installed payload is not in use: absent, or the refusal verification gave.
    /// `None` when a payload is bound and for an explicit adapter. May run the verification.
    pub fn refusal(&self) -> Option<PayloadRefusal> {
        match &*self.inner {
            Inner::Off => Some(PayloadRefusal::absent()),
            Inner::Cli { .. } => None,
            Inner::Located { .. } => match self.inner.resolved() {
                Some(Err(refusal)) => Some(refusal.clone()),
                _ => None,
            },
        }
    }

    /// The typed reason context is off (R21); `None` when a payload is bound. An explicit
    /// adapter that failed its `where` check is unavailable. May run the verification.
    pub fn outcome(&self) -> Option<MembraneOutcome> {
        match &*self.inner {
            Inner::Cli { .. } => self
                .inner
                .backend()
                .err()
                .map(|_| MembraneOutcome::Unavailable),
            _ => self.refusal().map(|refusal| refusal.outcome),
        }
    }

    /// Shareable `MembraneBackend`: the verified CLI, else the typed [`Off`] backend (which is
    /// `Unavailable`'s behaviour with the real reason).
    pub fn backend_arc(&self) -> Arc<dyn MembraneBackend + Send + Sync> {
        match self.verified_cli() {
            Some(cli) => Arc::new(cli),
            None => match self.refusal() {
                Some(refusal) => Arc::new(Off::from(&refusal)),
                None => Arc::new(Unavailable),
            },
        }
    }

    /// Use an explicit adapter (custom timeout, test binary).
    pub fn from_cli(cli: MembraneCli) -> Self {
        Self {
            inner: Arc::new(Inner::Cli {
                cli,
                verified: OnceLock::new(),
            }),
        }
    }

    /// True when no payload was found on the machine (the typed outcome `absent`). A payload that
    /// was found and refused is not off in this sense: see [`Self::outcome`].
    pub fn is_off(&self) -> bool {
        matches!(*self.inner, Inner::Off)
    }

    /// The `off: <token>: ...` reason (absent, or the refusal's), or an explicit adapter's verify
    /// failure. May run the verification (bounded).
    pub fn off_reason(&self) -> Option<String> {
        match &*self.inner {
            Inner::Off => Some(OFF_REASON.to_owned()),
            Inner::Located { .. } => self.refusal().map(|refusal| refusal.reason()),
            Inner::Cli { .. } => self
                .inner
                .backend()
                .err()
                .map(|reason| format!("off: membrane unusable: {reason}")),
        }
    }

    /// Synchronous call, bounded by the adapter's per-invocation timeout.
    pub fn call_blocking<T>(
        &self,
        f: impl FnOnce(&dyn MembraneBackend) -> Result<T, MembraneError>,
    ) -> Result<T, MembraneError> {
        self.inner.run(f)
    }

    /// Async call on the blocking pool, bounded by the context deadline and cancellation.
    /// A timeout or cancellation of a mutation reports `CommitUnknown`.
    pub async fn call<T, F>(
        &self,
        context: &CallContext,
        mutation: bool,
        f: F,
    ) -> Result<T, MemoryBackendError>
    where
        T: Send + 'static,
        F: FnOnce(&dyn MembraneBackend) -> Result<T, MembraneError> + Send + 'static,
    {
        context.check()?;
        let inner = Arc::clone(&self.inner);
        let task = tokio::task::spawn_blocking(move || inner.run(f));
        let cancel = context.cancellation();
        let deadline = context.deadline();
        let waited = async {
            match deadline {
                Some(at) => tokio::time::timeout_at(tokio::time::Instant::from_std(at), task)
                    .await
                    .map_err(|_| ()),
                None => Ok(task.await),
            }
        };
        let joined = tokio::select! {
            result = waited => match result {
                Ok(joined) => joined,
                Err(()) => return Err(interrupted(mutation, true)),
            },
            _ = cancel.cancelled() => return Err(interrupted(mutation, false)),
        };
        match joined {
            Ok(result) => result.map_err(|error| map_error(error, mutation)),
            Err(error) => Err(MemoryBackendError::Internal {
                code: "membrane_task_failed".into(),
                message: format!("membrane call did not complete: {error}"),
            }),
        }
    }

    /// Bounded async `context pull`. Membrane absent yields empty text with the off reason.
    pub async fn context_pull(
        &self,
        context: &CallContext,
        cwd: &Path,
        prompt: &str,
        budget: Option<usize>,
        repo: Option<&Path>,
    ) -> Result<ContextPull, MemoryBackendError> {
        let (cwd, prompt, repo) = (
            cwd.to_path_buf(),
            prompt.to_owned(),
            repo.map(Path::to_path_buf),
        );
        self.call(context, false, move |m| {
            m.context_pull(&cwd, &prompt, budget, repo.as_deref())
        })
        .await
    }
}

fn interrupted(mutation: bool, timed_out: bool) -> MemoryBackendError {
    match (mutation, timed_out) {
        (true, _) => MemoryBackendError::commit_unknown(
            "membrane mutation interrupted before an answer; it may have committed",
        ),
        (false, true) => MemoryBackendError::timeout("memory operation deadline elapsed"),
        (false, false) => MemoryBackendError::cancelled("memory operation cancelled"),
    }
}

/// Map an adapter error. A mutation whose outcome is unknown (timeout, odd exit, unparsable
/// answer after the child ran) is `CommitUnknown`, never a plain failure.
pub fn map_error(error: MembraneError, mutation: bool) -> MemoryBackendError {
    let message = error.to_string();
    match error {
        MembraneError::Unavailable(_)
        | MembraneError::Spawn(_)
        | MembraneError::ResidentUnreachable(_) => MemoryBackendError::BackendUnavailable {
            code: "backend_unavailable".into(),
            message,
        },
        MembraneError::Timeout(_) if mutation => MemoryBackendError::commit_unknown(message),
        MembraneError::Timeout(_) => MemoryBackendError::timeout(message),
        MembraneError::Exit { .. } | MembraneError::Parse(_) if mutation => {
            MemoryBackendError::commit_unknown(message)
        }
        MembraneError::Internal(_) => MemoryBackendError::Store {
            code: "membrane_internal".into(),
            message,
        },
        MembraneError::Usage(_) => MemoryBackendError::Invalid {
            code: "membrane_usage".into(),
            message,
        },
        MembraneError::NotAvailable(_) => MemoryBackendError::Unavailable {
            code: "membrane_not_available".into(),
            message,
        },
        MembraneError::Parse(_) | MembraneError::UnsupportedSchema { .. } => {
            MemoryBackendError::Incompatible {
                code: "membrane_schema".into(),
                message,
            }
        }
        MembraneError::Exit { .. } => MemoryBackendError::Internal {
            code: "membrane_exit".into(),
            message,
        },
    }
}

fn not_available(operation: &str) -> MemoryBackendError {
    MemoryBackendError::Unavailable {
        code: "not_available_via_membrane_cli".into(),
        message: format!("{operation}: {NOT_AVAILABLE_VIA_CLI}"),
    }
}

pub fn is_unavailable(error: &MemoryBackendError) -> bool {
    matches!(
        error.kind(),
        MemoryBackendErrorKind::Unavailable | MemoryBackendErrorKind::BackendUnavailable
    )
}

/// Memory backend over the independent `membrane` CLI.
pub struct MembraneMemoryBackend {
    handle: MembraneHandle,
    binding: BackendBinding,
}

impl MembraneMemoryBackend {
    pub fn new(handle: MembraneHandle) -> Self {
        Self {
            handle,
            binding: BackendBinding::new(BackendIdentity::service("membrane-cli", 1, 1, None)),
        }
    }

    pub fn handle(&self) -> &MembraneHandle {
        &self.handle
    }

    async fn push(&self, context: &CallContext, text: &str) -> Result<Value, MemoryBackendError> {
        let text = text.to_owned();
        let answer = self
            .handle
            .call(context, true, move |m| m.memory_push(&text))
            .await?;
        if answer.get("stored").and_then(Value::as_bool) == Some(false) {
            return Err(MemoryBackendError::Store {
                code: "membrane_push_refused".into(),
                message: format!("membrane did not store the memory: {answer}"),
            });
        }
        Ok(answer)
    }
}

fn pushed_id(answer: &Value) -> Option<String> {
    ["id", "memory_id", "memoryId"]
        .iter()
        .find_map(|key| answer.get(*key).and_then(Value::as_str))
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

fn count(value: &Value) -> u32 {
    match value {
        Value::Number(n) => n.as_u64().unwrap_or(0).min(u32::MAX as u64) as u32,
        Value::Bool(true) => 1,
        _ => 0,
    }
}

fn tier_of(raw: &str) -> MemoryTier {
    MemoryTier::parse(raw).unwrap_or(MemoryTier::Semantic)
}

fn entry_from_item(item: &MemoryItem) -> MemoryEntry {
    MemoryEntry {
        id: item.id.clone(),
        tier: tier_of(&item.tier),
        content: item.content.clone().unwrap_or_default(),
        keywords: Vec::new(),
        score: item.score.unwrap_or(0.0),
        created_at: String::new(),
        access_count: count(&item.access),
        embedding: None,
        scope_id: item
            .scope
            .as_deref()
            .map(normalize_scope)
            .unwrap_or_else(|| "global".to_owned()),
    }
}

fn in_scopes(item: &MemoryItem, scopes: &[String]) -> bool {
    if scopes.is_empty() {
        return true;
    }
    match item.scope.as_deref().map(normalize_scope) {
        None => true,
        Some(scope) => scope == "global" || scopes.iter().any(|s| normalize_scope(s) == scope),
    }
}

fn now_rfc3339() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    rightkit_time::DateTime::from_unix(secs, 0)
        .map(|dt| dt.format_rfc3339())
        .unwrap_or_default()
}

fn pushed_entry(answer: &Value, content: &str, keywords: Vec<String>) -> MemoryEntry {
    MemoryEntry {
        id: pushed_id(answer).unwrap_or_else(|| "membrane-pushed".to_owned()),
        tier: MemoryTier::Semantic,
        content: content.to_owned(),
        keywords,
        score: 1.0,
        created_at: now_rfc3339(),
        access_count: 0,
        embedding: None,
        scope_id: "global".to_owned(),
    }
}

#[async_trait]
impl MemoryBackend for MembraneMemoryBackend {
    fn binding(&self) -> &BackendBinding {
        &self.binding
    }

    async fn activity_json(
        &self,
        _: &CallContext,
        _: usize,
    ) -> Result<JsonValue, MemoryBackendError> {
        Err(not_available("activity_json"))
    }

    async fn delete(&self, context: &CallContext, id: &str) -> Result<bool, MemoryBackendError> {
        let id = id.to_owned();
        let deleted = self
            .handle
            .call(context, true, move |m| m.memory_delete(&id))
            .await?;
        Ok(deleted.deleted)
    }

    async fn embedder_dim(&self, _: &CallContext) -> Result<usize, MemoryBackendError> {
        Err(not_available("embedder_dim"))
    }

    /// `memory list` carries no content, so full entries cannot be built; use `list` for rows
    /// and `search`/`recall_scored` for content.
    async fn entries(
        &self,
        _: &CallContext,
        _: usize,
    ) -> Result<Vec<MemoryEntry>, MemoryBackendError> {
        Err(not_available("entries (memory list has no content)"))
    }

    async fn get_full(
        &self,
        _: &CallContext,
        _: &str,
    ) -> Result<FullMemoryRecord, MemoryBackendError> {
        Err(not_available("get_full"))
    }

    #[allow(clippy::too_many_arguments)]
    async fn log_recall_with_replay(
        &self,
        context: &CallContext,
        _: &str,
        _: Option<&str>,
        _: usize,
        _: usize,
        _: usize,
        _: usize,
        _: &str,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<&str>,
        _: Option<&str>,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<(), MemoryBackendError> {
        context.check()
    }

    async fn metrics_json(&self, context: &CallContext) -> Result<JsonValue, MemoryBackendError> {
        let status = self.handle.call(context, false, |m| m.status()).await?;
        Ok(status.raw)
    }

    async fn put(
        &self,
        context: &CallContext,
        name: &str,
        content: &str,
        scope: &str,
        tier: MemoryTier,
    ) -> Result<MemoryId, MemoryBackendError> {
        Ok(self.save(context, name, content, scope, tier).await?.id)
    }

    async fn save(
        &self,
        context: &CallContext,
        name: &str,
        content: &str,
        scope: &str,
        tier: MemoryTier,
    ) -> Result<SavedMemory, MemoryBackendError> {
        let text = content.to_owned();
        let (name, scope) = (name.trim().to_owned(), scope.trim().to_owned());
        let placed = self
            .handle
            .call(context, true, move |m| {
                let placement = MemoryPlacement {
                    name: (!name.is_empty()).then_some(name.as_str()),
                    scope: (!scope.is_empty()).then_some(scope.as_str()),
                    tier: Some(tier),
                };
                m.memory_push_placed(&text, &placement)
            })
            .await?;
        let outcome = match placed.status.as_str() {
            "replayed" | "already-stored" => SaveOutcome::AlreadySubmitted,
            "deduplicated" => SaveOutcome::OlderKept,
            _ => SaveOutcome::Stored,
        };
        Ok(SavedMemory {
            id: placed.id,
            outcome,
        })
    }

    async fn recall_for_repository(
        &self,
        context: &CallContext,
        query: &str,
        limit: usize,
        repository: &Path,
    ) -> Result<Vec<(MemoryEntry, Score)>, MemoryBackendError> {
        let (query, repository) = (query.to_owned(), repository.to_path_buf());
        let found = self
            .handle
            .call(context, false, move |m| {
                m.memory_search(&query, &[], limit, Some(&repository))
            })
            .await?;
        Ok(found
            .items
            .iter()
            .map(|item| {
                let entry = entry_from_item(item);
                let score = entry.score;
                (entry, score)
            })
            .collect())
    }

    async fn recall_scored(
        &self,
        context: &CallContext,
        query: &str,
        limit: usize,
        scopes: &[String],
    ) -> Result<Vec<(MemoryEntry, Score)>, MemoryBackendError> {
        // Over-fetch because scope filtering happens after the CLI answers.
        let fetch = if scopes.is_empty() {
            limit
        } else {
            limit.saturating_mul(3).clamp(1, 200)
        };
        let query = query.to_owned();
        let found = self
            .handle
            .call(context, false, move |m| {
                m.memory_search(&query, &[], fetch, None)
            })
            .await?;
        Ok(found
            .items
            .iter()
            .filter(|item| in_scopes(item, scopes))
            .take(limit)
            .map(|item| {
                let entry = entry_from_item(item);
                let score = entry.score;
                (entry, score)
            })
            .collect())
    }

    async fn record_injections(
        &self,
        context: &CallContext,
        _: &[String],
    ) -> Result<(), MemoryBackendError> {
        context.check()
    }

    async fn remember(
        &self,
        context: &CallContext,
        content: &str,
        keywords: Vec<String>,
    ) -> Result<MemoryEntry, MemoryBackendError> {
        let answer = self.push(context, content).await?;
        Ok(pushed_entry(&answer, content, keywords))
    }

    /// Membrane resolves scope server-side; `global` is always a valid member of the chain.
    async fn scopes(&self, context: &CallContext) -> Result<Vec<String>, MemoryBackendError> {
        context.check()?;
        Ok(vec!["global".to_owned()])
    }

    async fn search(
        &self,
        context: &CallContext,
        query: &str,
        limit: usize,
    ) -> Result<Vec<MemoryEntry>, MemoryBackendError> {
        let query = query.to_owned();
        let found = self
            .handle
            .call(context, false, move |m| {
                m.memory_search(&query, &[], limit, None)
            })
            .await?;
        Ok(found.items.iter().map(entry_from_item).collect())
    }

    async fn try_put(
        &self,
        context: &CallContext,
        name: &str,
        content: &str,
        scope: &str,
        tier: MemoryTier,
    ) -> Result<MemoryId, MemoryBackendError> {
        self.put(context, name, content, scope, tier).await
    }

    async fn list(
        &self,
        context: &CallContext,
        _scope: Option<&str>,
    ) -> Result<Vec<MemoryListRow>, MemoryBackendError> {
        const LIST_LIMIT: usize = 1000;
        let list = self
            .handle
            .call(context, false, |m| m.memory_list(LIST_LIMIT, None))
            .await?;
        Ok(list
            .items
            .iter()
            .map(|item| MemoryListRow {
                id: item.id.clone(),
                tier: tier_of(&item.tier),
                chars: item.chars.unwrap_or(0) as usize,
                access_count: count(&item.access),
                inject_count: count(&item.inject),
            })
            .collect())
    }

    async fn remember_consolidated(
        &self,
        context: &CallContext,
        _name: &str,
        content: &str,
        keywords: Vec<String>,
        _threshold: Score,
    ) -> Result<Option<MemoryEntry>, MemoryBackendError> {
        let probe = content.to_owned();
        let found = self
            .handle
            .call(context, false, move |m| {
                m.memory_search(&probe, &[], 1, None)
            })
            .await?;
        let wanted = content.trim();
        if found
            .items
            .iter()
            .any(|item| item.content.as_deref().map(str::trim) == Some(wanted))
        {
            return Ok(None);
        }
        let answer = self.push(context, content).await?;
        Ok(Some(pushed_entry(&answer, content, keywords)))
    }
}

/// True when no Membrane payload was found, so context runs off (`OFF_REASON`).
pub fn context_is_off() -> bool {
    MembraneHandle::shared().is_off()
}

/// Connect to Membrane. No payload yields the explicit unavailable backend with the absent
/// reason ([`OFF_REASON`]); sessions keep running without memory.
pub fn connect_from_environment() -> Result<Arc<dyn MemoryBackend>, MemoryBackendError> {
    let handle = MembraneHandle::shared();
    if handle.is_off() {
        return Ok(Arc::new(
            crate::backend::unavailable::UnavailableMemoryBackend::new(
                "backend_unavailable",
                OFF_REASON,
            ),
        ));
    }
    Ok(Arc::new(MembraneMemoryBackend::new(handle)))
}

/// Membrane's repository scope slug for a workspace root. Reproduced exactly from
/// `membrane_federation::root::canonical_repository_id`
/// (`context/engine/crates/membrane-federation/src/root.rs:148`) so ids stay byte-identical.
pub fn canonical_repository_scope(path: &Path) -> String {
    let mut value = path.to_string_lossy().replace('\\', "/");
    if let Some(rest) = value.strip_prefix("//?/") {
        value = rest.to_owned();
    }
    value = value.replace([':', '/'], "-");
    let value = value.trim_matches('-');
    if value.is_empty() {
        return "global".to_owned();
    }
    let bytes = value.as_bytes();
    if bytes.len() > 1 && bytes[0].is_ascii_lowercase() && bytes[1] == b'-' {
        let mut normalized = value.to_owned();
        normalized.replace_range(..1, &value[..1].to_ascii_uppercase());
        normalized
    } else {
        value.to_owned()
    }
}

/// Adapt operations over `membrane adapt ...`.
#[derive(Clone)]
pub struct AdaptClient {
    handle: MembraneHandle,
}

impl AdaptClient {
    pub fn new(handle: MembraneHandle) -> Self {
        Self { handle }
    }

    /// `adapt observe` with an `AdaptObservationRequestV1` document.
    pub fn observe_execution(&self, request: Value) -> Result<Value, MembraneError> {
        if !request.is_object() {
            return Err(MembraneError::Usage(
                "Adapt observation request must be a JSON object".into(),
            ));
        }
        self.handle.call_blocking(|m| m.adapt_observe(&request))
    }

    /// `adapt status`: live Adapt progress for a scope.
    pub fn status(&self, scope: impl Into<String>) -> Result<Value, MembraneError> {
        let scope = scope.into();
        self.handle.call_blocking(|m| m.adapt_status(&scope))
    }

    /// `adapt mine-session` over committed session transcripts; report only.
    pub fn mine_session(
        &self,
        session_ids: Vec<String>,
        scope: impl Into<String>,
        min_recurrence: u32,
    ) -> Result<Value, MembraneError> {
        let scope = scope.into();
        self.handle
            .call_blocking(|m| m.adapt_mine_session(&session_ids, &scope, min_recurrence))
    }

    pub fn review_taste(
        &self,
        input: std::path::PathBuf,
        installation_id: impl Into<String>,
        canonical_pool_sha256: Option<String>,
        created_at: impl Into<String>,
    ) -> Result<Value, MembraneError> {
        let (installation_id, created_at) = (installation_id.into(), created_at.into());
        self.handle.call_blocking(|m| {
            m.adapt_taste_review(
                &input,
                &installation_id,
                &created_at,
                canonical_pool_sha256.as_deref(),
            )
        })
    }

    pub fn adjudicate_taste(
        &self,
        manifest: std::path::PathBuf,
        decisions: std::path::PathBuf,
        validated_at: impl Into<String>,
    ) -> Result<Value, MembraneError> {
        let validated_at = validated_at.into();
        self.handle
            .call_blocking(|m| m.adapt_adjudicate_taste(&manifest, &decisions, &validated_at))
    }

    pub fn apply_insights(
        &self,
        input: std::path::PathBuf,
        installation_id: impl Into<String>,
        dry_run: bool,
    ) -> Result<Value, MembraneError> {
        let installation_id = installation_id.into();
        self.handle
            .call_blocking(|m| m.adapt_apply_insights(&input, &installation_id, dry_run))
    }

    pub fn apply_taste(
        &self,
        manifest: std::path::PathBuf,
        dry_run: bool,
    ) -> Result<Value, MembraneError> {
        self.handle
            .call_blocking(|m| m.adapt_apply_manifest(&manifest, dry_run))
    }

    pub fn recall(
        &self,
        query: impl Into<String>,
        scope: impl Into<String>,
        k: usize,
        dimensions: Vec<String>,
    ) -> Result<Value, MembraneError> {
        let (query, scope) = (query.into(), scope.into());
        self.handle
            .call_blocking(|m| m.adapt_recall(&query, k, &scope, &dimensions))
    }
}

#[cfg(all(test, unix))]
mod stamp_tests {
    use super::*;
    use crate::membrane::LocatorRoots;
    use std::os::unix::fs::PermissionsExt;

    fn helpers_with_payload(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("rk-native-stamps-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("current/bin")).expect("create folder");
        let binary = dir.join("current/bin/membrane");
        std::fs::write(&binary, "#!/bin/sh\nexit 1\n").expect("write payload");
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        dir
    }

    fn connect(dir: &Path) -> MembraneHandle {
        MembraneHandle::connect_in(&LocatorRoots {
            membrane_state: Some(dir.join("state")),
            ..LocatorRoots::default()
        })
    }

    #[test]
    fn a_manifest_only_change_is_not_the_same_binding() {
        let dir = helpers_with_payload("manifest");
        let held = connect(&dir);
        assert!(
            held.same_binding_as(&connect(&dir)),
            "nothing changed, the binding is kept"
        );

        std::fs::write(dir.join("current/bin/manifest.json"), "{\"files\":[]}")
            .expect("write manifest");
        assert!(
            !held.same_binding_as(&connect(&dir)),
            "a new runtime manifest beside an unchanged binary is a change"
        );

        let held = connect(&dir);
        std::fs::write(dir.join("current/bin/manifest.json"), "{\"files\":[1]}")
            .expect("rewrite manifest");
        assert!(
            !held.same_binding_as(&connect(&dir)),
            "a rewritten runtime manifest is a change"
        );

        let held = connect(&dir);
        std::fs::write(dir.join("current/bin").join(SIGNED_MANIFEST_FILE), "{}")
            .expect("write signed manifest");
        assert!(
            !held.same_binding_as(&connect(&dir)),
            "a signed runtime-artifact manifest is a change"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_refusal_is_identified_by_its_root_as_well_as_its_text() {
        let (first_dir, second_dir) = (helpers_with_payload("a"), helpers_with_payload("b"));
        let (first, second) = (connect(&first_dir), connect(&second_dir));
        let (first_id, second_id) = (first.identity(), second.identity());
        assert_eq!(first_id.0, BindingState::Refused);
        assert_eq!(first_id.1, second_id.1, "identical refusal text");
        assert_ne!(
            first_id, second_id,
            "different roots are different identities"
        );
        let _ = std::fs::remove_dir_all(&first_dir);
        let _ = std::fs::remove_dir_all(&second_dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(scope: Option<&str>, tier: &str) -> MemoryItem {
        MemoryItem {
            id: "m1".into(),
            tier: tier.into(),
            chars: Some(4),
            access: serde_json::json!(3),
            inject: serde_json::json!(true),
            scope: scope.map(str::to_owned),
            score: Some(0.5),
            content: Some("text".into()),
        }
    }

    #[test]
    fn repository_scope_matches_the_old_membrane_slug() {
        assert_eq!(
            canonical_repository_scope(Path::new(r"\\?\d:\Claude\myapp")),
            "D--Claude-myapp"
        );
        assert_eq!(
            canonical_repository_scope(Path::new("/Users/a/b")),
            "Users-a-b"
        );
        assert_eq!(canonical_repository_scope(Path::new("/")), "global");
    }

    #[test]
    fn item_maps_without_losing_content_or_tier() {
        let entry = entry_from_item(&item(Some("d--Claude"), "Episodic"));
        assert_eq!(entry.content, "text");
        assert_eq!(entry.tier, MemoryTier::Episodic);
        assert_eq!(entry.scope_id, "D--Claude");
        assert_eq!(entry.access_count, 3);
        assert_eq!(
            entry_from_item(&item(None, "durable")).tier,
            MemoryTier::Semantic
        );
    }

    #[test]
    fn scope_filter_keeps_global_and_unscoped() {
        let scopes = vec!["D--Claude".to_owned()];
        assert!(in_scopes(&item(None, "x"), &scopes));
        assert!(in_scopes(&item(Some("global"), "x"), &scopes));
        assert!(in_scopes(&item(Some("d--Claude"), "x"), &scopes));
        assert!(!in_scopes(&item(Some("D--Other"), "x"), &scopes));
    }

    #[test]
    fn unknown_mutation_outcomes_are_commit_unknown() {
        let timeout = MembraneError::Timeout(std::time::Duration::from_secs(1));
        assert_eq!(
            map_error(timeout, true).kind(),
            MemoryBackendErrorKind::CommitUnknown
        );
        let timeout = MembraneError::Timeout(std::time::Duration::from_secs(1));
        assert_eq!(
            map_error(timeout, false).kind(),
            MemoryBackendErrorKind::Timeout
        );
        assert_eq!(
            map_error(MembraneError::Unavailable("x".into()), true).kind(),
            MemoryBackendErrorKind::BackendUnavailable
        );
    }
}
