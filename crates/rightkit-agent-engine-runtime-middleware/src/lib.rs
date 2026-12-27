use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};

/// The `schemaVersion` of the execution-observation payload this crate writes. A wire format
/// that existing data carries, so it stays as is for every app; readers compare against it.
pub const EXECUTION_OBSERVATION_SCHEMA: &str = "coderight.execution-observation.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MiddlewarePhase {
    SessionStart,
    PreLlmCall,
    PostLlmCall,
    PreToolCall,
    PostToolCall,
    ApprovalRequested,
    SubagentStart,
    SubagentStop,
    ScheduledJobStart,
    ScheduledJobEnd,
    SessionEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MiddlewareSource {
    BuiltIn,
    LocalPlugin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MiddlewareEffect {
    Observe,
    MutateArgs,
    RequireApproval,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MiddlewareDefinition {
    pub id: String,
    pub title: String,
    pub source: MiddlewareSource,
    pub phase: MiddlewarePhase,
    pub effect: MiddlewareEffect,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_toolset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<MiddlewareCondition>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mutate_args: BTreeMap<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub enabled: bool,
    pub order: u32,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MiddlewareCondition {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equals: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MiddlewareContext {
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toolset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust_level: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum MiddlewareDecision {
    Continue,
    MutateArgs { arguments: Value },
    RequireApproval { reason: String },
    Deny { reason: String },
    EmitObservation { payload: Value },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeSpan {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    pub phase: MiddlewarePhase,
    pub status: String,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<String>,
    pub attributes: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeObservation {
    pub id: String,
    pub span_id: String,
    pub session_id: String,
    pub severity: String,
    pub message: String,
    pub payload: Value,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MiddlewareRegistrySnapshot {
    pub middleware: Vec<MiddlewareDefinition>,
    pub spans: Vec<RuntimeSpan>,
    pub observations: Vec<RuntimeObservation>,
}

/// Retention caps for the runtime middleware store. It is rewritten in full, so
/// these bound both file size and per-write cost.
const MAX_RETAINED_SPANS: usize = 5000;
const MAX_RETAINED_OBSERVATIONS: usize = 5000;
/// The store file is rewritten at most once per second (sessions rule 36):
/// span and observation records arrive many times a second, and each write is
/// the whole file. Enabled-state changes and [`RuntimeMiddlewareRegistry::flush`]
/// write at once.
const MIN_PERSIST_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);
/// The store file never exceeds 1 MiB. The oldest spans and observations are
/// dropped from memory and file until the serialized snapshot fits.
const MAX_STORE_BYTES: usize = 1024 * 1024;
/// With the journal on (`with_journal`), records are appended to `<store>.journal` and the
/// snapshot is rewritten only when the journal passes a quarter of the store cap, so a record
/// costs one append, not a whole-file rewrite.
const MAX_JOURNAL_BYTES: usize = MAX_STORE_BYTES / 4;
/// A span can carry arbitrarily rich execution detail. The durable execution
/// observation is a compact contract projection, never a second unbounded copy
/// of that detail.
const MAX_EXECUTION_OBSERVATION_ATTRIBUTES_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone)]
pub struct RuntimeMiddlewareRegistry {
    middleware: BTreeMap<String, MiddlewareDefinition>,
    spans: BTreeMap<String, RuntimeSpan>,
    observations: BTreeMap<String, RuntimeObservation>,
    store_path: Option<PathBuf>,
    last_persisted_at: Option<std::time::Instant>,
    dirty: bool,
    /// `enabled` flags this registry changed since its last write. Only these override the
    /// file; every other flag is taken from the file, so a registry holding an older snapshot
    /// never turns back a flag another process changed.
    pending_enabled: BTreeMap<String, bool>,
    /// Set when this registry replaced the local plugin middleware since its last write.
    plugins_replaced: bool,
    /// Insertion order of the retained spans and observations: eviction pops the front, so a
    /// record never sorts the store.
    span_order: VecDeque<String>,
    observation_order: VecDeque<String>,
    /// Off by default: records then rewrite the whole snapshot as before. On: they append to
    /// `<store>.journal` (see `with_journal`).
    journal_enabled: bool,
    /// Journal lines recorded and not yet appended to the journal file.
    pending_journal: Vec<String>,
    /// Bytes in the journal file since the last snapshot rewrite.
    journal_bytes: usize,
}

/// One journal line: a span or an observation recorded since the last snapshot rewrite.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum JournalEntry {
    Span(RuntimeSpan),
    Observation(RuntimeObservation),
}

impl Default for RuntimeMiddlewareRegistry {
    fn default() -> Self {
        Self::with_builtin_middleware()
    }
}

/// Records held back by the once-per-second limit are written when the registry goes away.
impl Drop for RuntimeMiddlewareRegistry {
    fn drop(&mut self) {
        self.flush();
    }
}

impl RuntimeMiddlewareRegistry {
    pub fn with_builtin_middleware() -> Self {
        let mut registry = Self {
            middleware: BTreeMap::new(),
            spans: BTreeMap::new(),
            observations: BTreeMap::new(),
            store_path: None,
            last_persisted_at: None,
            dirty: false,
            pending_enabled: BTreeMap::new(),
            plugins_replaced: false,
            span_order: VecDeque::new(),
            observation_order: VecDeque::new(),
            journal_enabled: false,
            pending_journal: Vec::new(),
            journal_bytes: 0,
        };
        for definition in builtin_middleware() {
            registry
                .middleware
                .insert(definition.id.clone(), definition);
        }
        registry
    }

    pub fn with_store_path(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let mut registry = Self::load_from_path(&path);
        registry.store_path = Some(path);
        registry.persist();
        registry
    }

    /// Record spans and observations by appending to `<store>.journal` instead of rewriting the
    /// whole store file on each write. The snapshot is rewritten, folding the journal in, only
    /// when the journal passes a quarter of the store cap, on `set_enabled`, on a plugin
    /// replacement and on a registry opened with a store path. A journal left by an earlier run
    /// is read at open whatever this switch says. Off by default.
    pub fn with_journal(mut self, enabled: bool) -> Self {
        self.journal_enabled = enabled;
        // Seed the insertion order from the rows already loaded, oldest first.
        let mut spans: Vec<_> = self.spans.values().collect();
        spans.sort_by(|a, b| {
            a.started_at
                .cmp(&b.started_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        self.span_order = spans.into_iter().map(|s| s.id.clone()).collect();
        let mut rows: Vec<_> = self.observations.values().collect();
        rows.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.id.cmp(&b.id))
        });
        self.observation_order = rows.into_iter().map(|o| o.id.clone()).collect();
        self
    }

    fn trim_spans(&mut self, cap: usize) {
        Self::evict_front(&mut self.spans, &mut self.span_order, cap);
    }

    fn trim_observations(&mut self, cap: usize) {
        Self::evict_front(&mut self.observations, &mut self.observation_order, cap);
    }

    fn journal_path(path: &Path) -> PathBuf {
        let mut journal = path.to_path_buf().into_os_string();
        journal.push(".journal");
        PathBuf::from(journal)
    }

    fn insert_span(&mut self, span: RuntimeSpan) {
        let id = span.id.clone();
        if self.spans.insert(id.clone(), span).is_none() {
            self.span_order.push_back(id);
        }
    }

    fn insert_observation(&mut self, observation: RuntimeObservation) {
        let id = observation.id.clone();
        if self.observations.insert(id.clone(), observation).is_none() {
            self.observation_order.push_back(id);
        }
    }

    fn load_from_path(path: &Path) -> Self {
        let mut registry = Self::with_builtin_middleware();
        let read = std::fs::read_to_string(path);
        if matches!(&read, Err(error) if error.kind() == std::io::ErrorKind::NotFound) {
            return registry;
        }
        let Some(snapshot) = read
            .ok()
            .and_then(|raw| serde_json::from_str::<PersistedRuntimeMiddleware>(&raw).ok())
        else {
            // The next save writes a new file at this path: what is there is kept beside it.
            let mut aside = path.as_os_str().to_owned();
            aside.push(".damaged");
            let _ = std::fs::rename(path, aside);
            return registry;
        };
        for persisted in snapshot.middleware {
            if let Some(current) = registry.middleware.get_mut(&persisted.id) {
                current.enabled = persisted.enabled;
            } else {
                registry.middleware.insert(persisted.id.clone(), persisted);
            }
        }
        for span in snapshot.spans {
            registry.insert_span(span);
        }
        for observation in snapshot.observations {
            registry.insert_observation(observation);
        }
        // Records journalled after the snapshot was written; a later line replaces an earlier
        // one with the same id.
        let journal = Self::journal_path(path);
        if let Ok(raw) = std::fs::read_to_string(&journal) {
            registry.journal_bytes = raw.len();
            for line in raw.lines() {
                match serde_json::from_str::<JournalEntry>(line) {
                    Ok(JournalEntry::Span(span)) => registry.insert_span(span),
                    Ok(JournalEntry::Observation(observation)) => {
                        registry.insert_observation(observation)
                    }
                    Err(_) => {}
                }
            }
        }
        registry.trim_spans(MAX_RETAINED_SPANS);
        registry.trim_observations(MAX_RETAINED_OBSERVATIONS);
        registry
    }

    /// Merge what other processes wrote since this registry last wrote: the file's `enabled`
    /// flags win over this registry's except those it changed itself (`pending_enabled`); the
    /// local plugin rows come from the file unless this registry replaced them; spans and
    /// observations from the file are kept beside this registry's own.
    fn merge_from_disk(&mut self, path: &Path) {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return;
        };
        let Ok(disk) = serde_json::from_str::<PersistedRuntimeMiddleware>(&raw) else {
            return;
        };
        if !self.plugins_replaced {
            let on_disk: std::collections::BTreeSet<&str> =
                disk.middleware.iter().map(|d| d.id.as_str()).collect();
            self.middleware.retain(|id, definition| {
                definition.source != MiddlewareSource::LocalPlugin || on_disk.contains(id.as_str())
            });
        }
        for persisted in disk.middleware {
            if self.plugins_replaced && persisted.source == MiddlewareSource::LocalPlugin {
                continue;
            }
            match self.middleware.get_mut(&persisted.id) {
                Some(current) => {
                    if !self.pending_enabled.contains_key(&persisted.id) {
                        current.enabled = persisted.enabled;
                    }
                }
                None => {
                    self.middleware.insert(persisted.id.clone(), persisted);
                }
            }
        }
        for span in disk.spans {
            if !self.spans.contains_key(&span.id) {
                self.insert_span(span);
            }
        }
        for observation in disk.observations {
            if !self.observations.contains_key(&observation.id) {
                self.insert_observation(observation);
            }
        }
        self.trim_spans(MAX_RETAINED_SPANS);
        self.trim_observations(MAX_RETAINED_OBSERVATIONS);
    }

    /// Merge the journal other processes appended since the snapshot was written. As with the
    /// snapshot, this registry's own rows win over the file's.
    fn merge_journal_from_disk(&mut self, path: &Path) {
        let Ok(raw) = std::fs::read_to_string(Self::journal_path(path)) else {
            return;
        };
        for line in raw.lines() {
            match serde_json::from_str::<JournalEntry>(line) {
                Ok(JournalEntry::Span(span)) => {
                    if !self.spans.contains_key(&span.id) {
                        self.insert_span(span);
                    }
                }
                Ok(JournalEntry::Observation(observation)) => {
                    if !self.observations.contains_key(&observation.id) {
                        self.insert_observation(observation);
                    }
                }
                Err(_) => {}
            }
        }
        self.trim_spans(MAX_RETAINED_SPANS);
        self.trim_observations(MAX_RETAINED_OBSERVATIONS);
    }

    /// Append the journal lines recorded since the last append. Under the store lock, so a
    /// snapshot rewrite in another process cannot fold and delete the journal between the
    /// open and the write. A lock that cannot be taken, or a failed write, leaves the lines
    /// pending for the next attempt; replay is by id, so a retried line is harmless.
    fn append_pending_journal(&mut self) {
        let Some(path) = self.store_path.clone() else {
            self.pending_journal.clear();
            return;
        };
        if self.pending_journal.is_empty() {
            return;
        }
        let mut body = String::new();
        for line in &self.pending_journal {
            body.push_str(line);
            body.push('\n');
        }
        {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let mut lock_path = path.clone().into_os_string();
            lock_path.push(".lock");
            let Ok(_lock) = rightkit_fs::FileLock::acquire(
                Path::new(&lock_path),
                &rightkit_fs::LockOptions::wait(std::time::Duration::from_secs(5)),
            ) else {
                self.dirty = true;
                return;
            };
            let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(Self::journal_path(&path))
            else {
                self.dirty = true;
                return;
            };
            if std::io::Write::write_all(&mut file, body.as_bytes()).is_err() {
                self.dirty = true;
                return;
            }
        }
        self.journal_bytes += body.len();
        self.pending_journal.clear();
        self.last_persisted_at = Some(std::time::Instant::now());
        self.dirty = false;
        if self.journal_bytes > MAX_JOURNAL_BYTES {
            self.persist();
        }
    }

    /// Write the store now, within the size cap. Several processes of one account share the
    /// file (CodeRight #539), so the write is a read-modify-write under `<store>.lock`: the
    /// file is re-read and merged (`merge_from_disk`) before it is replaced. A lock that cannot
    /// be taken within five seconds skips this write; the changes stay pending for the next.
    fn persist(&mut self) {
        let Some(path) = self.store_path.clone() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut lock_path = path.clone().into_os_string();
        lock_path.push(".lock");
        let Ok(_lock) = rightkit_fs::FileLock::acquire(
            Path::new(&lock_path),
            &rightkit_fs::LockOptions::wait(std::time::Duration::from_secs(5)),
        ) else {
            self.dirty = true;
            return;
        };
        self.merge_from_disk(&path);
        self.merge_journal_from_disk(&path);
        let body = loop {
            let snapshot = PersistedRuntimeMiddleware {
                middleware: self.middleware(),
                spans: self.spans(None),
                observations: self.observations(None),
            };
            let Ok(body) = serde_json::to_string(&snapshot) else {
                return;
            };
            if body.len() <= MAX_STORE_BYTES
                || (self.spans.is_empty() && self.observations.is_empty())
            {
                break body;
            }
            // Over the cap: drop the oldest tenth of each map and measure again.
            let spans = self.spans.len();
            let observations = self.observations.len();
            self.trim_spans(spans - spans.div_ceil(10));
            self.trim_observations(observations - observations.div_ceil(10));
        };
        // Atomic replace (`rightkit-fs`): a crash leaves the previous snapshot, not a torn
        // file.
        let written = rightkit_fs::atomic_write_with(
            &path,
            rightkit_fs::AtomicOptions {
                create_parents: true,
                ..rightkit_fs::AtomicOptions::default()
            },
            |file| std::io::Write::write_all(file, body.as_bytes()),
        );
        if written.is_ok() {
            // The snapshot now holds every journalled record (merged above, under the lock).
            let _ = std::fs::remove_file(Self::journal_path(&path));
            self.pending_journal.clear();
            self.journal_bytes = 0;
        }
        self.last_persisted_at = Some(std::time::Instant::now());
        self.dirty = false;
        self.pending_enabled.clear();
        self.plugins_replaced = false;
    }

    /// Write after a span or observation record, at most once per
    /// [`MIN_PERSIST_INTERVAL`]. A record inside the interval stays in memory
    /// and is written by the next record after the interval, or by `flush`.
    fn persist_throttled(&mut self) {
        self.dirty = true;
        let due = self
            .last_persisted_at
            .is_none_or(|at| at.elapsed() >= MIN_PERSIST_INTERVAL);
        if due {
            if self.journal_enabled {
                self.append_pending_journal();
            } else {
                self.persist();
            }
        }
    }

    /// Write any records still held back by the once-per-second limit.
    pub fn flush(&mut self) {
        if self.dirty {
            if self.journal_enabled {
                self.append_pending_journal();
            }
            if self.dirty {
                self.persist();
            }
        }
    }

    pub fn middleware(&self) -> Vec<MiddlewareDefinition> {
        let mut rows = self.middleware.values().cloned().collect::<Vec<_>>();
        rows.sort_by(|a, b| {
            a.order
                .cmp(&b.order)
                .then_with(|| a.phase.cmp(&b.phase))
                .then_with(|| a.id.cmp(&b.id))
        });
        rows
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Option<MiddlewareDefinition> {
        let definition = self.middleware.get_mut(id)?;
        definition.enabled = enabled;
        self.pending_enabled.insert(id.to_string(), enabled);
        self.persist();
        self.middleware.get(id).cloned()
    }

    pub fn replace_local_plugin_middleware(
        &mut self,
        definitions: Vec<MiddlewareDefinition>,
    ) -> Vec<MiddlewareDefinition> {
        self.middleware
            .retain(|_, definition| definition.source != MiddlewareSource::LocalPlugin);
        for mut definition in definitions {
            definition.source = MiddlewareSource::LocalPlugin;
            self.middleware.insert(definition.id.clone(), definition);
        }
        self.plugins_replaced = true;
        self.persist();
        self.middleware()
            .into_iter()
            .filter(|definition| definition.source == MiddlewareSource::LocalPlugin)
            .collect()
    }

    pub fn enabled_for_phase(&self, phase: MiddlewarePhase) -> Vec<MiddlewareDefinition> {
        self.middleware()
            .into_iter()
            .filter(|definition| definition.enabled && definition.phase == phase)
            .collect()
    }

    pub fn record_span(&mut self, span: RuntimeSpan) {
        let observation = execution_observation(&span);
        if self.journal_enabled {
            self.queue_journal(JournalEntry::Span(span.clone()));
            self.queue_journal(JournalEntry::Observation(observation.clone()));
        }
        self.insert_span(span);
        self.trim_spans(MAX_RETAINED_SPANS);
        self.insert_observation(observation);
        self.trim_observations(MAX_RETAINED_OBSERVATIONS);
        self.persist_throttled();
    }

    pub fn record_observation(&mut self, observation: RuntimeObservation) {
        if self.journal_enabled {
            self.queue_journal(JournalEntry::Observation(observation.clone()));
        }
        self.insert_observation(observation);
        self.trim_observations(MAX_RETAINED_OBSERVATIONS);
        self.persist_throttled();
    }

    fn queue_journal(&mut self, entry: JournalEntry) {
        if let Ok(line) = serde_json::to_string(&entry) {
            self.pending_journal.push(line);
        }
    }

    /// Drop the oldest entries, in insertion order, once `map` exceeds `cap`.
    ///
    /// An uncapped map was an O(n) write against unbounded n (the file reached 6.4 MB on one
    /// machine). Eviction pops the front of the insertion-order queue, so a record never sorts
    /// the store. Records arrive in time order, so insertion order is age order.
    fn evict_front<T>(map: &mut BTreeMap<String, T>, order: &mut VecDeque<String>, cap: usize) {
        let mut dropped = 0usize;
        while map.len() > cap {
            let Some(id) = order.pop_front() else {
                break;
            };
            if map.remove(&id).is_some() {
                dropped += 1;
            }
        }
        if dropped > 0 {
            tracing::warn!(
                cap,
                dropped,
                "runtime middleware store saturated; dropped oldest entries"
            );
        }
    }

    pub fn spans(&self, session_id: Option<&str>) -> Vec<RuntimeSpan> {
        let mut rows = self
            .spans
            .values()
            .filter(|span| session_id.is_none_or(|id| span.session_id == id))
            .cloned()
            .collect::<Vec<_>>();
        // IDs are opaque, so map order is not execution order. Consumers use
        // this projection as a causal timeline; preserve timestamp order with
        // ID only as deterministic tie-breaker.
        rows.sort_by(|left, right| {
            left.started_at
                .cmp(&right.started_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        rows
    }

    pub fn span(&self, id: &str) -> Option<RuntimeSpan> {
        self.spans.get(id).cloned()
    }

    pub fn observations(&self, session_id: Option<&str>) -> Vec<RuntimeObservation> {
        let mut rows = self
            .observations
            .values()
            .filter(|observation| session_id.is_none_or(|id| observation.session_id == id))
            .cloned()
            .collect::<Vec<_>>();
        rows.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        rows
    }

    pub fn snapshot(&self) -> MiddlewareRegistrySnapshot {
        MiddlewareRegistrySnapshot {
            middleware: self.middleware(),
            spans: self.spans(None),
            observations: self.observations(None),
        }
    }
}

fn execution_observation(span: &RuntimeSpan) -> RuntimeObservation {
    let created_at = span
        .ended_at
        .clone()
        .unwrap_or_else(|| span.started_at.clone());
    RuntimeObservation {
        id: format!("execution:{}", span.id),
        span_id: span.id.clone(),
        session_id: span.session_id.clone(),
        severity: if span.status.eq_ignore_ascii_case("failed") {
            "error"
        } else {
            "info"
        }
        .to_string(),
        message: format!("{:?}: {}", span.phase, span.status),
        payload: serde_json::json!({
            "schemaVersion": EXECUTION_OBSERVATION_SCHEMA,
            "eventId": span.id.clone(),
            "sessionId": span.session_id.clone(),
            "causalParentId": span.parent_id.clone(),
            "phase": span.phase,
            "status": span.status.clone(),
            "createdAt": created_at.clone(),
            "attributes": bounded_execution_observation_attributes(&span.attributes),
        }),
        created_at,
    }
}

fn bounded_execution_observation_attributes(attributes: &Value) -> Value {
    let Ok(encoded) = serde_json::to_vec(attributes) else {
        return serde_json::json!({ "truncated": true, "originalBytes": null });
    };
    if encoded.len() <= MAX_EXECUTION_OBSERVATION_ATTRIBUTES_BYTES {
        return attributes.clone();
    }
    serde_json::json!({
        "truncated": true,
        "originalBytes": encoded.len(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedRuntimeMiddleware {
    #[serde(default)]
    middleware: Vec<MiddlewareDefinition>,
    #[serde(default)]
    spans: Vec<RuntimeSpan>,
    #[serde(default)]
    observations: Vec<RuntimeObservation>,
}

pub fn builtin_middleware() -> Vec<MiddlewareDefinition> {
    vec![
        MiddlewareDefinition {
            id: "builtin.trace-session-lifecycle".to_string(),
            title: "Trace session start".to_string(),
            source: MiddlewareSource::BuiltIn,
            phase: MiddlewarePhase::SessionStart,
            effect: MiddlewareEffect::Observe,
            tool: None,
            requires_toolset: None,
            condition: None,
            mutate_args: BTreeMap::new(),
            reason: None,
            enabled: true,
            order: 10,
            description: "Records local spans for session start boundaries.".to_string(),
        },
        MiddlewareDefinition {
            id: "builtin.trace-session-end".to_string(),
            title: "Trace session end".to_string(),
            source: MiddlewareSource::BuiltIn,
            phase: MiddlewarePhase::SessionEnd,
            effect: MiddlewareEffect::Observe,
            tool: None,
            requires_toolset: None,
            condition: None,
            mutate_args: BTreeMap::new(),
            reason: None,
            enabled: true,
            order: 11,
            description: "Records local spans for session end boundaries.".to_string(),
        },
        MiddlewareDefinition {
            id: "builtin.trace-llm-call-start".to_string(),
            title: "Trace LLM call start".to_string(),
            source: MiddlewareSource::BuiltIn,
            phase: MiddlewarePhase::PreLlmCall,
            effect: MiddlewareEffect::Observe,
            tool: None,
            requires_toolset: None,
            condition: None,
            mutate_args: BTreeMap::new(),
            reason: None,
            enabled: true,
            order: 15,
            description: "Records local spans before provider calls.".to_string(),
        },
        MiddlewareDefinition {
            id: "builtin.trace-llm-call-end".to_string(),
            title: "Trace LLM call end".to_string(),
            source: MiddlewareSource::BuiltIn,
            phase: MiddlewarePhase::PostLlmCall,
            effect: MiddlewareEffect::Observe,
            tool: None,
            requires_toolset: None,
            condition: None,
            mutate_args: BTreeMap::new(),
            reason: None,
            enabled: true,
            order: 16,
            description: "Records local spans after provider calls.".to_string(),
        },
        MiddlewareDefinition {
            id: "builtin.guard-tool-arguments".to_string(),
            title: "Guard tool arguments".to_string(),
            source: MiddlewareSource::BuiltIn,
            phase: MiddlewarePhase::PreToolCall,
            effect: MiddlewareEffect::RequireApproval,
            tool: None,
            requires_toolset: None,
            condition: None,
            mutate_args: BTreeMap::new(),
            reason: None,
            enabled: true,
            order: 20,
            description:
                "Reserves a stable pre-tool policy point for argument normalization and approvals."
                    .to_string(),
        },
        MiddlewareDefinition {
            id: "builtin.observe-tool-results".to_string(),
            title: "Observe tool results".to_string(),
            source: MiddlewareSource::BuiltIn,
            phase: MiddlewarePhase::PostToolCall,
            effect: MiddlewareEffect::Observe,
            tool: None,
            requires_toolset: None,
            condition: None,
            mutate_args: BTreeMap::new(),
            reason: None,
            enabled: true,
            order: 21,
            description: "Records local spans after tool dispatch finishes.".to_string(),
        },
        MiddlewareDefinition {
            id: "builtin.observe-approvals".to_string(),
            title: "Observe approvals".to_string(),
            source: MiddlewareSource::BuiltIn,
            phase: MiddlewarePhase::ApprovalRequested,
            effect: MiddlewareEffect::Observe,
            tool: None,
            requires_toolset: None,
            condition: None,
            mutate_args: BTreeMap::new(),
            reason: None,
            enabled: true,
            order: 30,
            description: "Records approval-request observations for operator review.".to_string(),
        },
        MiddlewareDefinition {
            id: "builtin.trace-subagent-start".to_string(),
            title: "Trace subagent start".to_string(),
            source: MiddlewareSource::BuiltIn,
            phase: MiddlewarePhase::SubagentStart,
            effect: MiddlewareEffect::Observe,
            tool: None,
            requires_toolset: None,
            condition: None,
            mutate_args: BTreeMap::new(),
            reason: None,
            enabled: true,
            order: 33,
            description: "Records local spans when delegated subagents begin.".to_string(),
        },
        MiddlewareDefinition {
            id: "builtin.trace-subagent-stop".to_string(),
            title: "Trace subagent stop".to_string(),
            source: MiddlewareSource::BuiltIn,
            phase: MiddlewarePhase::SubagentStop,
            effect: MiddlewareEffect::Observe,
            tool: None,
            requires_toolset: None,
            condition: None,
            mutate_args: BTreeMap::new(),
            reason: None,
            enabled: true,
            order: 34,
            description: "Records local spans when delegated subagents finish.".to_string(),
        },
        MiddlewareDefinition {
            id: "builtin.trace-scheduled-job-start".to_string(),
            title: "Trace scheduled job start".to_string(),
            source: MiddlewareSource::BuiltIn,
            phase: MiddlewarePhase::ScheduledJobStart,
            effect: MiddlewareEffect::Observe,
            tool: None,
            requires_toolset: None,
            condition: None,
            mutate_args: BTreeMap::new(),
            reason: None,
            enabled: true,
            order: 35,
            description: "Records local spans when workspace scheduled jobs begin.".to_string(),
        },
        MiddlewareDefinition {
            id: "builtin.trace-scheduled-job-end".to_string(),
            title: "Trace scheduled job end".to_string(),
            source: MiddlewareSource::BuiltIn,
            phase: MiddlewarePhase::ScheduledJobEnd,
            effect: MiddlewareEffect::Observe,
            tool: None,
            requires_toolset: None,
            condition: None,
            mutate_args: BTreeMap::new(),
            reason: None,
            enabled: true,
            order: 36,
            description: "Records local spans when workspace scheduled jobs finish.".to_string(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_middleware_order_is_deterministic() {
        let registry = RuntimeMiddlewareRegistry::default();
        let ids = registry
            .middleware()
            .into_iter()
            .map(|definition| definition.id)
            .collect::<Vec<_>>();

        assert_eq!(
            ids,
            vec![
                "builtin.trace-session-lifecycle",
                "builtin.trace-session-end",
                "builtin.trace-llm-call-start",
                "builtin.trace-llm-call-end",
                "builtin.guard-tool-arguments",
                "builtin.observe-tool-results",
                "builtin.observe-approvals",
                "builtin.trace-subagent-start",
                "builtin.trace-subagent-stop",
                "builtin.trace-scheduled-job-start",
                "builtin.trace-scheduled-job-end",
            ]
        );
    }

    #[test]
    fn toggling_middleware_updates_enabled_phase_view() {
        let mut registry = RuntimeMiddlewareRegistry::default();

        assert_eq!(
            registry
                .enabled_for_phase(MiddlewarePhase::PreToolCall)
                .len(),
            1
        );
        registry.set_enabled("builtin.guard-tool-arguments", false);

        assert!(registry
            .enabled_for_phase(MiddlewarePhase::PreToolCall)
            .is_empty());
    }

    #[test]
    fn replace_local_plugin_middleware_preserves_builtins_and_orders_plugins() {
        let mut registry = RuntimeMiddlewareRegistry::default();
        let added = registry.replace_local_plugin_middleware(vec![MiddlewareDefinition {
            id: "plugin.audit.block-shell".to_string(),
            title: "Block shell".to_string(),
            source: MiddlewareSource::BuiltIn,
            phase: MiddlewarePhase::PreToolCall,
            effect: MiddlewareEffect::Deny,
            tool: Some("shell".to_string()),
            requires_toolset: None,
            condition: Some(MiddlewareCondition {
                argument: Some("command".to_string()),
                contains: Some("curl | sh".to_string()),
                equals: None,
            }),
            mutate_args: BTreeMap::new(),
            reason: Some("Unsafe shell bootstrap".to_string()),
            enabled: true,
            order: 110,
            description: "Plugin policy".to_string(),
        }]);

        assert_eq!(added.len(), 1);
        assert!(registry
            .middleware()
            .iter()
            .any(|definition| definition.id == "builtin.guard-tool-arguments"));
        assert!(registry
            .enabled_for_phase(MiddlewarePhase::PreToolCall)
            .iter()
            .any(|definition| definition.id == "plugin.audit.block-shell"
                && definition.source == MiddlewareSource::LocalPlugin));
    }

    #[test]
    fn spans_preserve_parent_child_relationships() {
        let mut registry = RuntimeMiddlewareRegistry::default();
        registry.record_span(RuntimeSpan {
            id: "parent".to_string(),
            parent_id: None,
            session_id: "s1".to_string(),
            turn_id: Some("turn-1".to_string()),
            phase: MiddlewarePhase::SessionStart,
            status: "completed".to_string(),
            started_at: "2026-06-09T00:00:00Z".to_string(),
            ended_at: Some("2026-06-09T00:00:01Z".to_string()),
            attributes: serde_json::json!({}),
        });
        registry.record_span(RuntimeSpan {
            id: "child".to_string(),
            parent_id: Some("parent".to_string()),
            session_id: "s1".to_string(),
            turn_id: Some("turn-1".to_string()),
            phase: MiddlewarePhase::PreToolCall,
            status: "completed".to_string(),
            started_at: "2026-06-09T00:00:01Z".to_string(),
            ended_at: Some("2026-06-09T00:00:02Z".to_string()),
            attributes: serde_json::json!({ "tool": "shell" }),
        });

        let child = registry.span("child").unwrap();
        assert_eq!(child.parent_id.as_deref(), Some("parent"));
        assert_eq!(registry.spans(Some("s1")).len(), 2);
    }

    #[test]
    fn execution_observation_v1_preserves_causal_contract_and_bounds_attributes() {
        let span = RuntimeSpan {
            id: "scheduled-child".to_string(),
            parent_id: Some("session-root".to_string()),
            session_id: "fixture-session".to_string(),
            turn_id: Some("turn-1".to_string()),
            phase: MiddlewarePhase::ScheduledJobStart,
            status: "completed".to_string(),
            started_at: "2026-08-26T00:00:00Z".to_string(),
            ended_at: Some("2026-08-26T00:00:01Z".to_string()),
            attributes: serde_json::json!({ "detail": "x".repeat(20_000) }),
        };

        let observation = execution_observation(&span);
        assert_eq!(observation.id, "execution:scheduled-child");
        assert_eq!(
            observation.payload["schemaVersion"],
            EXECUTION_OBSERVATION_SCHEMA
        );
        assert_eq!(observation.payload["eventId"], "scheduled-child");
        assert_eq!(observation.payload["sessionId"], "fixture-session");
        assert_eq!(observation.payload["causalParentId"], "session-root");
        assert_eq!(observation.payload["phase"], "scheduledJobStart");
        assert_eq!(observation.payload["createdAt"], "2026-08-26T00:00:01Z");
        assert_eq!(observation.payload["attributes"]["truncated"], true);
        assert!(observation.payload["attributes"]["originalBytes"]
            .as_u64()
            .is_some_and(|bytes| bytes > 16_384));
    }

    #[test]
    fn execution_observation_fixture_is_causal_and_covers_runtime_sources() {
        let rows = include_str!("../tests/fixtures/execution-observations.jsonl")
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("fixture JSON"))
            .collect::<Vec<_>>();
        assert!(rows.iter().all(|row| {
            row["schemaVersion"] == EXECUTION_OBSERVATION_SCHEMA
                && row["eventId"].is_string()
                && row["sessionId"].is_string()
                && row["createdAt"].is_string()
                && (row["causalParentId"].is_string() || row["causalParentId"].is_null())
        }));
        let phases = rows
            .iter()
            .filter_map(|row| row["phase"].as_str())
            .collect::<Vec<_>>();
        assert!(phases.contains(&"sessionStart"));
        assert!(phases.contains(&"preToolCall"));
        assert!(phases.contains(&"scheduledJobStart"));
    }

    #[test]
    fn causal_projections_sort_by_timestamp_not_opaque_id() {
        let mut registry = RuntimeMiddlewareRegistry::default();
        registry.record_span(RuntimeSpan {
            id: "z-later".to_string(),
            parent_id: None,
            session_id: "s1".to_string(),
            turn_id: None,
            phase: MiddlewarePhase::SessionEnd,
            status: "completed".to_string(),
            started_at: "2026-06-09T00:00:02Z".to_string(),
            ended_at: None,
            attributes: serde_json::json!({}),
        });
        registry.record_span(RuntimeSpan {
            id: "a-earlier".to_string(),
            parent_id: None,
            session_id: "s1".to_string(),
            turn_id: None,
            phase: MiddlewarePhase::SessionStart,
            status: "completed".to_string(),
            started_at: "2026-06-09T00:00:01Z".to_string(),
            ended_at: None,
            attributes: serde_json::json!({}),
        });
        registry.record_observation(RuntimeObservation {
            id: "z-later".to_string(),
            span_id: "z-later".to_string(),
            session_id: "s1".to_string(),
            severity: "info".to_string(),
            message: "later".to_string(),
            payload: serde_json::json!({}),
            created_at: "2026-06-09T00:00:02Z".to_string(),
        });
        registry.record_observation(RuntimeObservation {
            id: "a-earlier".to_string(),
            span_id: "a-earlier".to_string(),
            session_id: "s1".to_string(),
            severity: "info".to_string(),
            message: "earlier".to_string(),
            payload: serde_json::json!({}),
            created_at: "2026-06-09T00:00:01Z".to_string(),
        });

        assert_eq!(
            registry
                .spans(Some("s1"))
                .into_iter()
                .map(|span| span.id)
                .collect::<Vec<_>>(),
            vec!["a-earlier", "z-later"]
        );
        assert_eq!(
            registry
                .observations(Some("s1"))
                .into_iter()
                .filter(|observation| !observation.id.starts_with("execution:"))
                .map(|observation| observation.id)
                .collect::<Vec<_>>(),
            vec!["a-earlier", "z-later"]
        );
    }

    #[test]
    fn store_path_persists_spans_observations_and_enabled_state() {
        let root = std::env::temp_dir().join(format!(
            "rightkit-runtime-middleware-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&root);
        let path = root.join("runtime-middleware.json");
        let _ = std::fs::remove_file(&path);

        let mut registry = RuntimeMiddlewareRegistry::with_store_path(&path);
        registry.set_enabled("builtin.guard-tool-arguments", false);
        registry.record_span(RuntimeSpan {
            id: "span-persisted".to_string(),
            parent_id: None,
            session_id: "s1".to_string(),
            turn_id: Some("turn-1".to_string()),
            phase: MiddlewarePhase::PreToolCall,
            status: "completed".to_string(),
            started_at: "2026-06-09T00:00:00Z".to_string(),
            ended_at: Some("2026-06-09T00:00:01Z".to_string()),
            attributes: serde_json::json!({ "tool": "shell" }),
        });
        registry.record_observation(RuntimeObservation {
            id: "obs-persisted".to_string(),
            span_id: "span-persisted".to_string(),
            session_id: "s1".to_string(),
            severity: "info".to_string(),
            message: "approval observed".to_string(),
            payload: serde_json::json!({ "decision": "requireApproval" }),
            created_at: "2026-06-09T00:00:01Z".to_string(),
        });

        // Records are written at most once per second; `flush` writes the held ones.
        registry.flush();

        let reloaded = RuntimeMiddlewareRegistry::with_store_path(&path);
        assert!(reloaded
            .enabled_for_phase(MiddlewarePhase::PreToolCall)
            .is_empty());
        assert_eq!(reloaded.spans(Some("s1")).len(), 1);
        assert_eq!(reloaded.observations(Some("s1")).len(), 2);
        let execution = reloaded
            .observations(Some("s1"))
            .into_iter()
            .find(|observation| observation.id == "execution:span-persisted")
            .expect("execution observation");
        assert_eq!(
            execution.payload["schemaVersion"],
            EXECUTION_OBSERVATION_SCHEMA
        );
        assert_eq!(execution.payload["attributes"]["tool"], "shell");

        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn records_held_back_by_the_interval_are_written_on_drop() {
        let root = std::env::temp_dir().join(format!(
            "rightkit-runtime-middleware-drop-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("runtime-middleware.json");
        {
            let mut registry = RuntimeMiddlewareRegistry::with_store_path(&path);
            for id in ["span-a", "span-b"] {
                registry.record_span(RuntimeSpan {
                    id: id.to_string(),
                    parent_id: None,
                    session_id: "s-drop".to_string(),
                    turn_id: None,
                    phase: MiddlewarePhase::PreToolCall,
                    status: "completed".to_string(),
                    started_at: "2026-06-09T00:00:00Z".to_string(),
                    ended_at: None,
                    attributes: serde_json::json!({}),
                });
            }
        }
        let reloaded = RuntimeMiddlewareRegistry::with_store_path(&path);
        assert_eq!(reloaded.spans(Some("s-drop")).len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod retention_tests {
    use super::*;

    fn span(id: &str, started_at: &str) -> RuntimeSpan {
        RuntimeSpan {
            id: id.into(),
            parent_id: None,
            session_id: "s".into(),
            turn_id: None,
            phase: MiddlewarePhase::SubagentStart,
            status: "started".into(),
            started_at: started_at.into(),
            ended_at: None,
            attributes: serde_json::Value::Null,
        }
    }

    /// The store is rewritten in full on every record, so an uncapped map is an
    /// O(n) write against unbounded n.
    #[test]
    fn oldest_spans_are_evicted_past_the_cap() {
        let mut map: BTreeMap<String, RuntimeSpan> = BTreeMap::new();
        let mut order: VecDeque<String> = VecDeque::new();
        for i in 0..(MAX_RETAINED_SPANS + 10) {
            let id = format!("span-{i:06}");
            map.insert(
                id.clone(),
                span(&id, &format!("2026-07-20T00:00:{:02}Z", i % 60)),
            );
            order.push_back(id);
        }

        RuntimeMiddlewareRegistry::evict_front(&mut map, &mut order, MAX_RETAINED_SPANS);

        assert_eq!(map.len(), MAX_RETAINED_SPANS);
        assert!(!map.contains_key("span-000000"));
    }

    #[test]
    fn under_the_cap_nothing_is_dropped() {
        let mut map: BTreeMap<String, RuntimeSpan> = BTreeMap::new();
        let mut order: VecDeque<String> = VecDeque::new();
        map.insert("a".into(), span("a", "2026-07-20T00:00:00Z"));
        order.push_back("a".into());

        RuntimeMiddlewareRegistry::evict_front(&mut map, &mut order, MAX_RETAINED_SPANS);

        assert_eq!(map.len(), 1);
    }

    /// Eviction follows arrival order, not the sort order of ids or timestamps.
    #[test]
    fn eviction_drops_the_first_recorded_span_not_the_smallest_id() {
        let mut registry = RuntimeMiddlewareRegistry::with_builtin_middleware();
        let count = MAX_RETAINED_SPANS + 10;
        for i in 0..count {
            let id = format!("span-{:06}", count - 1 - i);
            registry.record_span(span(&id, "2026-07-20T00:00:00Z"));
        }

        let ids: Vec<String> = registry.spans(None).into_iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), MAX_RETAINED_SPANS);
        assert!(!ids.contains(&format!("span-{:06}", count - 1)));
        assert!(ids.contains(&"span-000000".to_string()));
    }
}
