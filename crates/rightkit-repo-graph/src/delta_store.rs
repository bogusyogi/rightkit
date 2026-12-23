//! Native port of `blueprint/src/graph/delta-store.mjs`.
//!
//! Correction to this module's earlier (GC6-era) doc comment: the native
//! store (`store.rs`, `migrations.rs`) is *not* schema-incompatible with the
//! legacy `better-sqlite3` store — `migrations.rs` creates the same
//! `files`/`symbols`/`edges`/`fact_owner`/`node_provider`/
//! `dependency_index`/`file_state`/`watch_state`/`event_journal`/
//! `generation`/`generation_leaf` tables `delta-store.mjs` was written
//! against, and `merkle_ledger.rs`/`identity.rs` already carry native ports
//! of `merkle-ledger.mjs`'s leaf-chain update and
//! `generation-identity.mjs`'s manifest digest. What *is* true is that
//! `store.rs` only exposes a whole-generation `save_generation` (clear every
//! body table, reinsert the full node/edge set); it has no incremental
//! per-file upsert entry point, and its `insert_node`/`insert_edge` are
//! private to that module. [`apply_file_delta`] below is therefore built on
//! new incremental primitives added in `store_delta.rs` (per this lane's
//! rule: never edit `store.rs`, add missing primitives in a new file
//! instead) rather than reusing `store.rs`'s private insert functions.
//!
//! [`apply_file_delta`] ports the legacy function's *structural* (non-doc)
//! delta path faithfully: the unchanged-digest noop short-circuit,
//! delete/rename fact retraction (edge unresolve + `deleteFactsByOwner` +
//! `files`/`file_state` row deletion + leaf-chain removal), structural fact
//! retraction-then-reinsertion per provider, `dependency_index` refresh,
//! `file_state` upsert, merkle leaf-chain update, and generation manifest
//! reseal (`resealGenerationIdentityDelta` + `refreshManifestCounts`),
//! applied-clock bookkeeping, and best-effort `event_journal` acknowledgment.
//! It returns the same `{applied, noop, path, appliedClock, orderWrites,
//! rootDigest}` result shape.
//!
//! Deliberately out of scope, with the reason:
//! - **Document-domain deltas** (`isDocumentDelta` in the legacy code:
//!   `.md`/`AGENTS.md`/`CLAUDE.md`/`README.md` paths, or an explicit doc
//!   provider/domain) are rejected with a typed error rather than silently
//!   handled. The legacy doc path additionally rewrites
//!   `claims.json`/`stale.json`/`queue.json` under the repo's `.agent`
//!   directory (`replaceDocumentArtifacts`) and records per-claim
//!   `fact_owner` rows — filesystem side effects and a document-claim
//!   projection this crate has no existing native counterpart for, and
//!   inventing one is a materially larger, separately-scoped port.
//! - **`orderWrites` is always `0`.** The legacy `reindexNodeOrdinals` is a
//!   symbol/file search-ordinal reindex (a query-projection concern); no
//!   native counterpart exists and building one is out of scope for a
//!   graph-store write port.
//! - **`provider_ranks`/`symbol_search`/`symbol_terms`** (query-projection
//!   caches touched by legacy `insertParsedFacts`/`registerProviderRanks`/
//!   `replaceSymbolSearchEntry`) are not maintained incrementally here for
//!   the same reason.
//! - **Telemetry** (`incrementTelemetry(db, "deltas_applied")`) has no
//!   native table (no `telemetry`-shaped table in `migrations.rs`) and is
//!   skipped.
//! - **`assertCompleteFileBatches`** (`publication-policy.mjs`) is not
//!   reproduced; this port does not validate factBatch completeness before
//!   applying.
//! - **Nested-transaction composition** (`options.inTransaction` /
//!   `requireOuterTransaction`, letting a caller batch several
//!   `applyFileDelta` calls inside one already-open transaction) is not
//!   supported: [`apply_file_delta`] always opens and owns its own
//!   `rusqlite` transaction. `rusqlite::Transaction` has no representation
//!   for "join an already-open transaction owned by the caller" the way the
//!   legacy `db.isTransaction` flag does.
//!
//! What else is ported here, exactly, because it is pure and self-contained:
//! - [`normalize_digest`] — the `xxh128:` prefixing helper.
//! - [`PendingDomains`] — the `watch_state` `domains_pending` CSV
//!   get/mark/clear logic (`readPendingDomains`/`markDomainPending`/
//!   `clearDomainPending`), reproduced over an in-memory value instead of a
//!   sqlite row so it stays testable without the legacy schema.
//! - [`replace_by_source`] — the splice-in-place-else-append logic used by
//!   `replaceDocumentArtifacts` to swap a source's entries for new ones while
//!   preserving the position and relative order of everything else.

/// Mirrors `normalizeDigest`: ensures the value carries the `xxh128:` scheme
/// prefix exactly once.
pub fn normalize_digest(value: &str) -> String {
    if value.starts_with("xxh128:") {
        value.to_string()
    } else {
        format!("xxh128:{value}")
    }
}

/// Mirrors the `watch_state` table's `domains_pending` key: a sorted,
/// deduplicated, comma-joined set of pending freshness domains
/// (`readPendingDomains`/`markDomainPending`/`clearDomainPending`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PendingDomains {
    domains: Vec<String>,
}

impl PendingDomains {
    /// Mirrors `readPendingDomains`: parses a stored CSV value (or an absent
    /// one, i.e. `""`) into a trimmed, non-empty, sorted list.
    pub fn from_stored(value: &str) -> Self {
        let mut domains: Vec<String> = value
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_string)
            .collect();
        domains.sort();
        Self { domains }
    }

    /// Mirrors `markDomainPending`: adds `domain` if not already present,
    /// keeping the set sorted.
    pub fn mark(&mut self, domain: &str) {
        if !self.domains.iter().any(|item| item == domain) {
            self.domains.push(domain.to_string());
            self.domains.sort();
        }
    }

    /// Mirrors `clearDomainPending`: removes `domain` if present.
    pub fn clear(&mut self, domain: &str) {
        self.domains.retain(|item| item != domain);
    }

    /// The domains currently pending, in sorted order.
    pub fn domains(&self) -> &[String] {
        &self.domains
    }

    /// Mirrors the stored representation: `None` when empty (the legacy code
    /// deletes the `watch_state` row rather than storing `""`), otherwise the
    /// comma-joined sorted set.
    pub fn to_stored(&self) -> Option<String> {
        if self.domains.is_empty() {
            None
        } else {
            Some(self.domains.join(","))
        }
    }
}

/// One entry in a source-keyed list, as used by `replaceDocumentArtifacts`
/// (e.g. a stale claim, a missing reference, an invalid supersession
/// marker). Only the `source` key matters for the splice logic; the payload
/// is opaque and carried through unchanged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceKeyed<T> {
    pub source: String,
    pub payload: T,
}

/// Mirrors `replaceBySource(entries, source, replacements)`: removes every
/// entry whose `source` matches, inserting `replacements` in the position of
/// the *first* removed entry (or appended at the end if none matched),
/// preserving the relative order of all other entries.
pub fn replace_by_source<T: Clone>(
    entries: &[SourceKeyed<T>],
    source: &str,
    replacements: &[SourceKeyed<T>],
) -> Vec<SourceKeyed<T>> {
    let mut output = Vec::with_capacity(entries.len() + replacements.len());
    let mut inserted = false;
    for entry in entries {
        if entry.source == source {
            if !inserted {
                output.extend(replacements.iter().cloned());
                inserted = true;
            }
            continue;
        }
        output.push(entry.clone());
    }
    if !inserted {
        output.extend(replacements.iter().cloned());
    }
    output
}

// ---------------------------------------------------------------------
// bounded git treeish materialisation
// ---------------------------------------------------------------------

use crate::git_command::{run_git, GitFailure};
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Upper bound for one git operation used by treeish projections.
pub const TREEISH_GIT_TIMEOUT: Duration = Duration::from_secs(10);
/// Shorter bound used while unregistering a temporary worktree. Cleanup is
/// best-effort from `Drop`, but never allowed to hold a request indefinitely.
pub const TREEISH_CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);

static TREEISH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Typed failures from disposable git state used by treeish projections.
#[derive(Debug, thiserror::Error)]
pub enum TreeishError {
    #[error("treeish reference is required")]
    ReferenceRequired,
    #[error("treeish '{reference}' is invalid ({operation})")]
    Invalid {
        reference: String,
        operation: &'static str,
    },
    #[error("git {operation} exceeded its bounded timeout")]
    Timeout { operation: &'static str },
    #[error("git {operation} failed")]
    Unavailable { operation: &'static str },
    #[error("treeish callback failed: {0}")]
    Callback(String),
    #[error("treeish worktree cleanup failed")]
    CleanupFailed,
}

impl TreeishError {
    /// Stable wire-facing code for callers translating errors into
    /// `BlueprintError` without parsing display text.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ReferenceRequired => "treeish_base_required",
            Self::Invalid { .. } => "treeish_invalid",
            Self::Timeout { .. } => "treeish_timeout",
            Self::Unavailable { .. } => "treeish_unavailable",
            Self::Callback(_) => "treeish_build_failed",
            Self::CleanupFailed => "treeish_cleanup_failed",
        }
    }
}

fn treeish_temp_path() -> PathBuf {
    let sequence = TREEISH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or_default();
    std::env::temp_dir().join(format!(
        "membrane-blueprint-treeish-{}-{nanos}-{sequence}",
        std::process::id()
    ))
}

/// Run git with bounded lifetime while draining stdout concurrently. Waiting
/// for a child before reading a piped stdout can deadlock once git fills the
/// pipe (the source of intermittent treeish timeouts); the reader starts
/// before polling the child, so output volume cannot block process progress.
pub fn run_treeish_git(
    repo_root: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<Vec<u8>, TreeishError> {
    run_git(Some(repo_root), args, Some(timeout), usize::MAX)
        .map(|output| output.bytes)
        .map_err(treeish_error)
}

fn run_treeish_git_status(
    repo_root: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<(), TreeishError> {
    run_git(Some(repo_root), args, Some(timeout), 0)
        .map(|_| ())
        .map_err(treeish_error)
}

fn treeish_error(failure: GitFailure) -> TreeishError {
    match failure {
        GitFailure::Spawn => TreeishError::Unavailable { operation: "spawn" },
        GitFailure::Timeout => TreeishError::Timeout {
            operation: "command",
        },
        GitFailure::Wait => TreeishError::Unavailable { operation: "wait" },
        GitFailure::Failed => TreeishError::Unavailable {
            operation: "command",
        },
    }
}

fn worktree_registered(repo_root: &Path, path: &Path) -> bool {
    let listing = match run_treeish_git(
        repo_root,
        &["worktree", "list", "--porcelain"],
        TREEISH_CLEANUP_TIMEOUT,
    ) {
        Ok(listing) => listing,
        // An unreadable registration list is unsafe to interpret as clean.
        Err(_) => return true,
    };
    let expected = path.to_string_lossy().replace('\\', "/");
    String::from_utf8_lossy(&listing).lines().any(|line| {
        line.strip_prefix("worktree ")
            .map(|value| value.replace('\\', "/").eq_ignore_ascii_case(&expected))
            .unwrap_or(false)
    })
}

/// Disposable detached worktree for one arbitrary git treeish. The path is
/// never reused, and explicit cleanup runs before return; `Drop` repeats it
/// on all early-error and panic-unwind paths.
pub struct TreeishWorktree {
    repo_root: PathBuf,
    path: PathBuf,
    cleaned: bool,
}

impl TreeishWorktree {
    pub fn create(repo_root: &Path, treeish: &str) -> Result<Self, TreeishError> {
        let treeish = treeish.trim();
        if treeish.is_empty() {
            return Err(TreeishError::ReferenceRequired);
        }
        let repo_root =
            std::fs::canonicalize(repo_root).map_err(|_| TreeishError::Unavailable {
                operation: "repository",
            })?;
        let path = treeish_temp_path();
        let mut worktree = Self {
            repo_root,
            path,
            cleaned: false,
        };
        let add_result = run_treeish_git_status(
            &worktree.repo_root,
            &[
                "worktree",
                "add",
                "--detach",
                &worktree.path.to_string_lossy(),
                treeish,
            ],
            TREEISH_GIT_TIMEOUT,
        );
        if let Err(error) = add_result {
            let mapped = match error {
                TreeishError::Timeout { .. } => TreeishError::Timeout {
                    operation: "worktree add",
                },
                TreeishError::Unavailable { .. } => TreeishError::Invalid {
                    reference: treeish.to_owned(),
                    operation: "worktree add",
                },
                other => other,
            };
            // `git worktree add` can register its metadata before a timeout;
            // clean that partial checkout before returning the typed failure.
            let cleanup = worktree.cleanup();
            return match cleanup {
                Ok(()) => Err(mapped),
                Err(cleanup_error) => Err(cleanup_error),
            };
        }
        Ok(worktree)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn cleanup(&mut self) -> Result<(), TreeishError> {
        if self.cleaned {
            return Ok(());
        }
        // Git must unregister worktree before its directory is removed. A
        // retry handles transient index/lock contention; prune after removal
        // clears metadata left by a failed remove.
        let mut removed = false;
        for _ in 0..3 {
            if run_treeish_git_status(
                &self.repo_root,
                &[
                    "worktree",
                    "remove",
                    "--force",
                    &self.path.to_string_lossy(),
                ],
                TREEISH_CLEANUP_TIMEOUT,
            )
            .is_ok()
            {
                removed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let directory_removed = !self.path.exists() || std::fs::remove_dir_all(&self.path).is_ok();
        if !removed && directory_removed {
            let _ = run_treeish_git_status(
                &self.repo_root,
                &["worktree", "prune", "--expire", "now"],
                TREEISH_CLEANUP_TIMEOUT,
            );
            removed = true;
        }
        self.cleaned =
            removed && directory_removed && !worktree_registered(&self.repo_root, &self.path);
        if self.cleaned {
            Ok(())
        } else {
            Err(TreeishError::CleanupFailed)
        }
    }
}

impl Drop for TreeishWorktree {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

/// Materialise one treeish, run graph-building callback, then unregister the
/// temporary worktree before returning. A panic still reaches `Drop`.
pub fn with_treeish_worktree<T, E, F>(
    repo_root: &Path,
    treeish: &str,
    callback: F,
) -> Result<T, TreeishError>
where
    E: Display,
    F: FnOnce(&Path) -> Result<T, E>,
{
    let mut worktree = TreeishWorktree::create(repo_root, treeish)?;
    let result =
        callback(worktree.path()).map_err(|error| TreeishError::Callback(error.to_string()));
    let cleanup = worktree.cleanup();
    match (result, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) => Err(error),
        (Err(_), Err(cleanup_error)) => Err(cleanup_error),
        (Ok(_), Err(error)) => Err(error),
    }
}

// ---------------------------------------------------------------------
// apply_file_delta
// ---------------------------------------------------------------------

use crate::merkle_ledger::update_leaf_chain;
use crate::store_delta::{
    acknowledge_file_state, acknowledge_journal, delete_facts_by_owner, delete_file_row,
    delete_file_state, ensure_watch_state, has_table, insert_dependencies, load_file_state,
    read_clock, read_manifest, read_source_observation, refresh_dependencies,
    refresh_manifest_counts, reseal_generation_identity_delta, root_digest_tx, select_fact_owners,
    set_clock, unresolve_edges_targeting, update_file_state, upsert_parsed_edge,
    upsert_parsed_node, FactOwnerRow,
};
use rightkit_db::rusqlite::{self, params, Connection, OptionalExtension};
use serde_json::{Map, Value};

/// Mirrors `delta.eventKind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum EventKind {
    Create,
    Modify,
    Delete,
    Rename,
    Repair,
}

/// One `factBatches[]` entry: a provider's parsed nodes/edges/dependencies
/// for this file. Mirrors `{ provider, parsed: { nodes, edges,
/// dependencies }, fileReport }` (this port does not use `fileReport`; see
/// module docs on `provider_ranks`/search-projection scope).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct FactBatch {
    pub provider_id: String,
    pub provider_version: String,
    pub nodes: Vec<Value>,
    pub edges: Vec<Value>,
    /// `(sourcePath, dependentPath, reason)` triples, mirrors
    /// `parsed.dependencies`.
    pub dependencies: Vec<(String, String, String)>,
}

/// Mirrors the subset of the legacy `delta` object this port acts on.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FileDelta {
    pub path: String,
    pub event_kind: EventKind,
    /// Raw digest (with or without the `xxh128:` prefix); `None` means the
    /// legacy `delta.contentDigest == null`.
    pub content_digest: Option<String>,
    pub rename_to: Option<String>,
    pub fact_batches: Vec<FactBatch>,
    pub source_clock: Option<i64>,
    pub journal_seq: Option<i64>,
    pub size: Option<i64>,
    pub mtime_ms: Option<f64>,
    pub file_identity: Option<String>,
    /// Mirrors `isDocumentDelta`; see module docs — a `true` value makes
    /// [`apply_file_delta`] return [`ApplyFileDeltaError::UnsupportedDocumentDelta`].
    pub is_document_delta: bool,
    /// Optional publication metadata supplied by the refresh coordinator.
    /// Keeping it on the delta makes graph identity and source observation
    /// part of the same transaction as row mutation.
    pub source_hash: Option<String>,
    /// Resolver configuration identity for the complete source scan.
    pub config_digest: Option<String>,
    pub source_observation: Option<Value>,
    pub file_report: Option<Value>,
    /// The file's new surface hash (`files.surface_hash`, work order 02.1), written with the facts.
    pub surface_hash: Option<String>,
    pub surface_symbols: Option<String>,
    /// The file's new raw reference rows (`refs`, 02.6), replacing its old rows with the facts.
    pub refs: Option<crate::ref_rows::RefUpdate>,
}

impl Default for FileDelta {
    fn default() -> Self {
        Self {
            path: String::new(),
            event_kind: EventKind::Modify,
            content_digest: None,
            rename_to: None,
            fact_batches: Vec::new(),
            source_clock: None,
            journal_seq: None,
            size: None,
            mtime_ms: None,
            file_identity: None,
            is_document_delta: false,
            source_hash: None,
            config_digest: None,
            source_observation: None,
            file_report: None,
            surface_hash: None,
            surface_symbols: None,
            refs: None,
        }
    }
}

/// Mirrors `options` (`{ inTransaction, deferJournalAck }`); see module docs
/// on why `inTransaction` composition is not supported. `cancellation` is a
/// native addition: a large event set can take minutes inside one
/// transaction, and the resident's deadline/cancel contract requires the
/// loop to observe the bound rather than run to completion.
#[derive(Debug, Clone, Default)]
pub struct ApplyOptions {
    pub defer_journal_ack: bool,
    pub cancellation: Option<crate::api::CancellationToken>,
    /// Pending dependent repairs to record or clear in the same transaction as the deltas
    /// (bogusyogi/rightkit#2014). Only `apply_file_deltas` writes it.
    pub dependent_repairs: Option<crate::store_delta::DependentRepairsUpdate>,
}

/// Mirrors `applyFileDelta`'s return shape.
#[derive(Debug, Clone, PartialEq)]
pub struct ApplyResult {
    pub applied: bool,
    pub noop: bool,
    pub path: String,
    pub applied_clock: i64,
    pub order_writes: i64,
    pub root_digest: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ApplyFileDeltaError {
    #[error("document deltas are not supported by this native port (path: {0}); see module docs")]
    UnsupportedDocumentDelta(String),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("{0}")]
    Store(String),
    #[error("apply cancelled")]
    Cancelled,
}

/// Reseal repository identity when source bytes are unchanged. Commit-only
/// HEAD changes use this path, so no file facts or provider rows are rebuilt.
pub fn apply_source_observation(
    conn: &mut Connection,
    observation: &Value,
    applied_clock: i64,
) -> Result<(), ApplyFileDeltaError> {
    let tx = conn.transaction()?;
    let applied_clock = applied_clock.max(read_clock(&tx, "applied_clock", 0)?);
    let mut manifest = read_manifest(&tx)?.ok_or_else(|| {
        ApplyFileDeltaError::Store("generation envelope is missing manifest".into())
    })?;
    let root_digest = root_digest_tx(&tx)?;
    reseal_generation_identity_delta(
        &mut manifest,
        Some(observation),
        root_digest.as_deref(),
        applied_clock,
    )
    .map_err(ApplyFileDeltaError::Store)?;
    crate::store_delta::write_manifest(&tx, &manifest)?;
    write_source_observation(&tx, observation)?;
    set_clock(&tx, "applied_clock", applied_clock)?;
    tx.commit()?;
    Ok(())
}

/// Native port of `applyFileDelta` for structural (non-document) deltas.
/// See the module docs for the exact behavioral contract and deviations.
pub fn apply_file_delta(
    conn: &mut Connection,
    delta: &FileDelta,
    options: ApplyOptions,
) -> Result<ApplyResult, ApplyFileDeltaError> {
    let tx = conn.transaction()?;
    let domain_edges = domain_edges_by_evidence_path(&tx)?;
    let result = apply_file_delta_tx(&tx, delta, &options, false, &domain_edges)?;
    tx.commit()?;
    Ok(result)
}

/// Apply one source event set inside one caller-owned transaction. All deltas
/// either publish together or leave prior generation identity untouched.
pub fn apply_file_deltas(
    conn: &mut Connection,
    deltas: &[FileDelta],
    options: ApplyOptions,
) -> Result<Vec<ApplyResult>, ApplyFileDeltaError> {
    let started = std::time::Instant::now();
    stderr_line!(
        "{}",
        serde_json::json!({"event":"blueprint_apply_phase","phase":"begin","deltas":deltas.len()})
    );
    conn.set_prepared_statement_cache_capacity(128);
    let tx = conn.transaction()?;
    stderr_line!(
        "{}",
        serde_json::json!({"event":"blueprint_apply_phase","phase":"transaction","elapsedMs":started.elapsed().as_millis()})
    );
    let results = apply_file_deltas_on(&tx, deltas, &options)?;
    tx.commit()?;
    stderr_line!(
        "{}",
        serde_json::json!({"event":"blueprint_apply_phase","phase":"commit","elapsedMs":started.elapsed().as_millis()})
    );
    Ok(results)
}

/// Apply one source event set on a connection whose transaction the caller owns, without
/// committing. The staged refresh holds one such transaction across every batch of a large delta,
/// so readers see the previous generation until the single commit that publishes the last batch.
pub fn apply_file_deltas_on(
    tx: &Connection,
    deltas: &[FileDelta],
    options: &ApplyOptions,
) -> Result<Vec<ApplyResult>, ApplyFileDeltaError> {
    let started = std::time::Instant::now();
    let mut results = Vec::with_capacity(deltas.len());
    let domain_edges = domain_edges_by_evidence_path(tx)?;
    for (index, delta) in deltas.iter().enumerate() {
        if index % 32 == 0 {
            if let Some(cancellation) = options.cancellation.as_ref() {
                if cancellation.is_cancelled() {
                    return Err(ApplyFileDeltaError::Cancelled);
                }
            }
        }
        results.push(apply_file_delta_tx(
            tx,
            delta,
            options,
            true,
            &domain_edges,
        )?);
    }
    if let Some(cancellation) = options.cancellation.as_ref() {
        if cancellation.is_cancelled() {
            return Err(ApplyFileDeltaError::Cancelled);
        }
    }
    // Integrity pass over the rewritten rows only (fact_owner and files are path-indexed): a
    // resolved edge to a file node that no longer exists is made unresolved, never committed.
    for delta in deltas
        .iter()
        .filter(|delta| !matches!(delta.event_kind, EventKind::Delete))
    {
        let path = delta.path.replace('\\', "/");
        tx.prepare_cached(
            "UPDATE edges SET target = NULL, resolved = 0 \
             WHERE id IN (SELECT fact_id FROM fact_owner WHERE source_path = ?1 AND fact_kind = 'edge') \
               AND target LIKE 'file:%' AND kind <> 'CALLS' \
               AND NOT EXISTS (SELECT 1 FROM files WHERE path = substr(edges.target, 6))",
        )?
        .execute(params![path])?;
    }
    if !deltas.is_empty() {
        // A full build makes a framework edge only between nodes that exist, and a domain node
        // only beside an edge that uses it (B5, rightkit#2170): a refresh that removes one end of
        // such an edge removes the edge, and then any domain node left with no edge.
        tx.execute(
            "DELETE FROM edges WHERE id LIKE '%:blueprint-framework-intelligence:%' AND ( \
               (target IS NOT NULL AND NOT EXISTS (SELECT 1 FROM symbols WHERE symbols.id = edges.target) \
                  AND NOT EXISTS (SELECT 1 FROM files WHERE edges.target LIKE 'file:%' AND files.path = substr(edges.target, 6))) \
               OR (NOT EXISTS (SELECT 1 FROM symbols WHERE symbols.id = edges.source) \
                  AND NOT EXISTS (SELECT 1 FROM files WHERE edges.source LIKE 'file:%' AND files.path = substr(edges.source, 6))))",
            [],
        )?;
        // The orphan set depends only on `symbols` and `edges`, and `symbols` is the last table
        // cleared, so every statement sees the same set: it is read once (the `kind` walk of the
        // symbol table is not indexed) and each table is cleared by id.
        let orphans: Vec<String> = {
            let mut statement = tx.prepare(
                "SELECT id FROM symbols WHERE kind = 'domain' \
                 AND NOT EXISTS (SELECT 1 FROM edges WHERE edges.target = symbols.id OR edges.source = symbols.id)",
            )?;
            let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
            rows.collect::<Result<_, _>>()?
        };
        if !orphans.is_empty() {
            for sql in [
                "DELETE FROM node_provider WHERE node_id = ?1",
                "DELETE FROM annotation_nodes WHERE id = ?1",
                "DELETE FROM fact_owner WHERE fact_kind = 'node' AND fact_id = ?1",
                "DELETE FROM symbols WHERE id = ?1",
            ] {
                let mut statement = tx.prepare_cached(sql)?;
                for id in &orphans {
                    statement.execute(params![id])?;
                }
            }
        }
        prune_deleted_domain_evidence(tx)?;
    }
    if let Some(update) = options.dependent_repairs.as_ref() {
        crate::store_delta::update_dependent_repairs(tx, update)?;
    }
    if !deltas.is_empty() {
        refresh_batch_manifest_counts(tx)?;
    }
    stderr_line!(
        "{}",
        serde_json::json!({"event":"blueprint_apply_phase","phase":"rows","elapsedMs":started.elapsed().as_millis()})
    );
    Ok(results)
}

fn domain_edges_by_evidence_path(
    tx: &Connection,
) -> Result<std::collections::HashMap<String, Vec<String>>, ApplyFileDeltaError> {
    let mut statement = tx.prepare(
        "SELECT json_extract(evidence, '$[0].path'), id FROM edges \
         WHERE source >= 'domain:' AND source < 'domain;' \
         AND id LIKE '%:blueprint-framework-intelligence:%'",
    )?;
    let mut rows = statement.query([])?;
    let mut found = std::collections::HashMap::<String, Vec<String>>::new();
    while let Some(row) = rows.next()? {
        if let Some(path) = row.get::<_, Option<String>>(0)? {
            found.entry(path).or_default().push(row.get(1)?);
        }
    }
    Ok(found)
}

/// A domain node lists every file that uses it in `frameworkEvidence`. A file the refresh deleted
/// is no longer a user, so its entry is dropped and the node's own line range and content hash
/// (the first entry's, as a full build writes them) follow the entries that remain (B5,
/// rightkit#2170): a full build of the tree without the file never lists it.
fn prune_deleted_domain_evidence(tx: &Connection) -> Result<(), ApplyFileDeltaError> {
    let mut pruned: Vec<(String, String)> = Vec::new();
    {
        let mut domains = tx.prepare("SELECT id, evidence FROM symbols WHERE kind = 'domain'")?;
        let mut present = tx.prepare("SELECT 1 FROM files WHERE path = ?1")?;
        let mut rows = domains.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let text: String = row.get(1)?;
            let Ok(mut value) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let Some(node) = value.get_mut(0).and_then(Value::as_object_mut) else {
                continue;
            };
            let Some(users) = node.get("frameworkEvidence").and_then(Value::as_array) else {
                continue;
            };
            let mut kept = Vec::with_capacity(users.len());
            for user in users {
                let gone = match user.get("path").and_then(Value::as_str) {
                    Some(path) => !present.exists([path])?,
                    None => false,
                };
                if !gone {
                    kept.push(user.clone());
                }
            }
            if kept.len() == users.len() {
                continue;
            }
            if let Some(first) = kept.first() {
                for key in ["startLine", "endLine", "contentHash"] {
                    if let Some(field) = first.get(key) {
                        node.insert(key.to_owned(), field.clone());
                    }
                }
            }
            node.insert("frameworkEvidence".to_owned(), Value::Array(kept));
            pruned.push((id, value.to_string()));
        }
    }
    for (id, evidence) in pruned {
        tx.execute(
            "UPDATE symbols SET evidence = ?1 WHERE id = ?2",
            params![evidence, id],
        )?;
    }
    Ok(())
}

/// Counts are transaction-final metadata. Recounting every whole table after
/// each path delta turns a batch into O(changed paths × graph rows) work.
fn refresh_batch_manifest_counts(tx: &Connection) -> Result<(), ApplyFileDeltaError> {
    let Some(mut manifest) = read_manifest(tx)? else {
        return Ok(());
    };
    refresh_manifest_counts(tx, &mut manifest)?;
    let source_observation = read_source_observation(tx)?;
    let digest =
        crate::identity::compute_manifest_digest_value(&manifest, source_observation.as_ref());
    manifest
        .as_object_mut()
        .expect("manifest must be an object")
        .insert("manifestDigest".into(), serde_json::Value::String(digest));
    crate::store_delta::write_manifest(tx, &manifest)?;
    Ok(())
}

fn apply_file_delta_tx(
    tx: &Connection,
    delta: &FileDelta,
    options: &ApplyOptions,
    defer_manifest_counts: bool,
    domain_edges: &std::collections::HashMap<String, Vec<String>>,
) -> Result<ApplyResult, ApplyFileDeltaError> {
    let path = delta.path.replace('\\', "/");
    if delta.is_document_delta {
        return Err(ApplyFileDeltaError::UnsupportedDocumentDelta(path));
    }
    let content_digest_value = delta.content_digest.as_deref().map(normalize_digest);
    let new_path = match delta.event_kind {
        EventKind::Rename => delta
            .rename_to
            .as_deref()
            .map(|p| p.replace('\\', "/"))
            .unwrap_or_else(|| path.clone()),
        _ => path.clone(),
    };

    let prior = load_file_state(tx, &path)?;
    // Whole-generation stores have no file_state rows, so verify same-byte
    // acknowledgements against persisted file content before suppressing a
    // no-fact publication.
    let prior_file_hash: Option<String> = tx
        .query_row(
            "SELECT content_hash FROM files WHERE path=?1",
            params![path],
            |row| row.get(0),
        )
        .optional()?;
    let unchanged_file_content = content_digest_value
        .as_deref()
        .zip(prior_file_hash.as_deref())
        .is_some_and(|(incoming, stored)| normalize_digest(stored) == incoming);
    ensure_watch_state(tx)?;
    let previous_applied = read_clock(tx, "applied_clock", 0)?;
    let applied_clock = delta.source_clock.unwrap_or(previous_applied + 1);

    // --- noop short-circuit -------------------------------------------------
    let is_short_circuit_eligible = !matches!(
        delta.event_kind,
        EventKind::Delete | EventKind::Rename | EventKind::Repair
    );
    if let (Some(digest), Some(prior_state)) = (content_digest_value.as_deref(), prior.as_ref()) {
        if is_short_circuit_eligible && prior_state.content_digest == digest {
            let acknowledged_clock = previous_applied.max(applied_clock);
            set_clock(tx, "applied_clock", acknowledged_clock)?;
            acknowledge_file_state(
                tx,
                &path,
                acknowledged_clock,
                delta.journal_seq,
                delta.size,
                delta.mtime_ms,
                delta.file_identity.as_deref(),
            )?;
            if let Some(seq) = delta.journal_seq {
                if !options.defer_journal_ack && has_table(tx, "event_journal")? {
                    acknowledge_journal(tx, seq, acknowledged_clock)?;
                }
            }
            let root_digest = root_digest_tx(tx)?;
            return Ok(ApplyResult {
                noop: true,
                applied: true,
                path,
                applied_clock: acknowledged_clock,
                order_writes: 0,
                root_digest,
            });
        }
    }

    let structural_providers: Vec<String> = {
        let mut seen = std::collections::BTreeSet::new();
        for batch in &delta.fact_batches {
            if !batch.provider_id.is_empty() {
                seen.insert(batch.provider_id.clone());
            }
        }
        seen.into_iter().collect()
    };
    // An empty provider batch is a complete replacement for this source
    // path. It is used by dependency repair so stale lexical/tree-sitter
    // owners cannot survive beside refreshed cross-file facts.
    let replace_all_providers = delta
        .fact_batches
        .iter()
        .any(|batch| batch.provider_id.is_empty());

    let old_owners: Vec<FactOwnerRow> =
        if matches!(delta.event_kind, EventKind::Delete | EventKind::Rename)
            || replace_all_providers
            || structural_providers.is_empty()
        {
            select_fact_owners(tx, &path, None)?
        } else {
            select_fact_owners(tx, &path, Some(&structural_providers))?
        };
    let old_node_ids: Vec<String> = old_owners
        .iter()
        .filter(|owner| owner.fact_kind == "node")
        .map(|owner| owner.fact_id.clone())
        .collect();

    if matches!(delta.event_kind, EventKind::Delete | EventKind::Rename) || replace_all_providers {
        let renamed_over = (new_path != path).then_some(&new_path);
        for rewritten in std::iter::once(&path).chain(renamed_over) {
            for id in domain_edges.get(rewritten).into_iter().flatten() {
                tx.prepare_cached("DELETE FROM edges WHERE id = ?1")?
                    .execute(params![id])?;
            }
        }
    }
    if matches!(delta.event_kind, EventKind::Delete | EventKind::Rename) {
        unresolve_edges_targeting(tx, &old_node_ids)?;
        delete_facts_by_owner(tx, &path, None)?;
        delete_file_row(tx, &path)?;
        crate::ref_rows::delete_file_refs(tx, &path)?;
        delete_file_state(tx, &path)?;
        update_leaf_chain(tx, &path, None)?;
    } else {
        if replace_all_providers {
            delete_facts_by_owner(tx, &path, None)?;
        } else {
            for provider_id in &structural_providers {
                delete_facts_by_owner(tx, &path, Some(provider_id.as_str()))?;
            }
        }
    }

    refresh_dependencies(tx, &path, &[])?;

    let order_writes: i64 = 0;

    let root_digest = if !matches!(delta.event_kind, EventKind::Delete)
        && !delta.fact_batches.is_empty()
    {
        let mut manifest = read_manifest(tx)?.ok_or_else(|| {
            ApplyFileDeltaError::Store("generation envelope is missing manifest".into())
        })?;
        let source_observation = delta
            .source_observation
            .clone()
            .or(read_source_observation(tx)?);
        let root_before = update_leaf_chain(tx, &new_path, content_digest_value.as_deref())?;
        // One source delta is one publication. Stamp affected rows with its
        // revision while leaving unrelated rows at their last-change revision.
        reseal_generation_identity_delta(
            &mut manifest,
            source_observation.as_ref(),
            Some(root_before.as_str()),
            applied_clock,
        )
        .map_err(ApplyFileDeltaError::Store)?;
        let generation_id = manifest
            .get("generationId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                ApplyFileDeltaError::Store("resealed manifest missing generationId".into())
            })?
            .to_owned();
        let mut dependencies: Vec<(String, String, String)> = Vec::new();
        let source_digest_for_facts = content_digest_value.clone().unwrap_or_default();
        for batch in &delta.fact_batches {
            let provider_id = if batch.provider_id.is_empty() {
                "native-rust"
            } else {
                batch.provider_id.as_str()
            };
            for node in &batch.nodes {
                upsert_parsed_node(
                    tx,
                    node,
                    &generation_id,
                    &source_digest_for_facts,
                    provider_id,
                    &batch.provider_version,
                    None,
                )
                .map_err(ApplyFileDeltaError::Store)?;
            }
            // The first node carrying an id decides its path (a missing path stays missing), as
            // the former per-edge linear search did; indexed once per batch.
            let mut node_paths: std::collections::HashMap<&str, Option<&str>> =
                std::collections::HashMap::with_capacity(batch.nodes.len());
            if !batch.edges.is_empty() {
                for node in &batch.nodes {
                    if let Some(id) = node.get("id").and_then(Value::as_str) {
                        node_paths
                            .entry(id)
                            .or_insert_with(|| node.get("path").and_then(Value::as_str));
                    }
                }
            }
            for edge in &batch.edges {
                let source_node_path = edge
                    .get("source")
                    .and_then(Value::as_str)
                    .filter(|source_id| !source_id.starts_with("domain:"))
                    .and_then(|source_id| node_paths.get(source_id).copied().flatten());
                upsert_parsed_edge(
                    tx,
                    edge,
                    &generation_id,
                    &source_digest_for_facts,
                    provider_id,
                    &batch.provider_version,
                    source_node_path,
                )
                .map_err(ApplyFileDeltaError::Store)?;
            }
            dependencies.extend(batch.dependencies.iter().cloned());
        }
        let mut unique = std::collections::BTreeMap::new();
        for dependency in dependencies {
            unique.insert(
                format!("{}:{}:{}", dependency.0, dependency.1, dependency.2),
                dependency,
            );
        }
        let unique_dependencies: Vec<(String, String, String)> = unique.into_values().collect();
        if new_path == path {
            // The rows touching this path were retracted above and nothing between has added
            // one, so a second retraction would only repeat the unindexed table walk.
            insert_dependencies(tx, &unique_dependencies)?;
        } else {
            refresh_dependencies(tx, &new_path, &unique_dependencies)?;
        }
        if let Some(hash) = delta.surface_hash.as_deref() {
            tx.prepare_cached(
                "UPDATE files SET surface_hash = ?1, surface_symbols = ?2 WHERE path = ?3",
            )?
            .execute(params![hash, delta.surface_symbols, new_path])?;
        } else if delta.event_kind != EventKind::Repair {
            // New facts with no computed surface: the stored hash described the old source.
            tx.prepare_cached(
                "UPDATE files SET surface_hash = NULL, surface_symbols = NULL WHERE path = ?1",
            )?
            .execute(params![new_path])?;
        }
        if let Some(update) = delta.refs.as_ref() {
            crate::ref_rows::apply_ref_update(tx, &new_path, update)?;
        }
        update_file_state(
            tx,
            &new_path,
            content_digest_value.as_deref().unwrap_or_default(),
            applied_clock,
            delta.file_identity.as_deref(),
            delta.size.unwrap_or(0),
            delta.mtime_ms,
            delta.journal_seq,
        )?;
        if !defer_manifest_counts {
            refresh_manifest_counts(tx, &mut manifest)?;
        }
        if let Some(source_hash) = &delta.source_hash {
            manifest
                .as_object_mut()
                .unwrap()
                .insert("sourceHash".into(), Value::String(source_hash.clone()));
        }
        if let Some(config_digest) = &delta.config_digest {
            manifest
                .as_object_mut()
                .unwrap()
                .insert("configDigest".into(), Value::String(config_digest.clone()));
        }
        let digest =
            crate::identity::compute_manifest_digest_value(&manifest, source_observation.as_ref());
        manifest
            .as_object_mut()
            .unwrap()
            .insert("manifestDigest".into(), Value::String(digest));
        crate::store_delta::write_manifest(tx, &manifest)?;
        root_digest_tx(tx)?
    } else {
        // Delete, or a non-delete event with no fact batches: reseal without
        // touching node/edge rows, mirroring the legacy `else if
        // (!isDocumentDelta)` branch. A verified same-byte acknowledgement
        // still advances file/journal state without publishing a generation.
        if !matches!(delta.event_kind, EventKind::Delete) {
            update_file_state(
                tx,
                &new_path,
                content_digest_value.as_deref().unwrap_or_default(),
                applied_clock,
                delta.file_identity.as_deref(),
                delta.size.unwrap_or(0),
                delta.mtime_ms,
                delta.journal_seq,
            )?;
        }
        let suppress_reseal = matches!(delta.event_kind, EventKind::Create | EventKind::Modify)
            && unchanged_file_content;
        if !suppress_reseal {
            if let Some(mut manifest) = read_manifest(tx)? {
                let source_observation = delta
                    .source_observation
                    .clone()
                    .or(read_source_observation(tx)?);
                let leaf_root = update_leaf_chain(tx, &path, content_digest_value.as_deref())?;
                reseal_generation_identity_delta(
                    &mut manifest,
                    source_observation.as_ref(),
                    Some(leaf_root.as_str()),
                    applied_clock,
                )
                .map_err(ApplyFileDeltaError::Store)?;
                if !defer_manifest_counts {
                    refresh_manifest_counts(tx, &mut manifest)?;
                }
                if let Some(source_hash) = &delta.source_hash {
                    manifest
                        .as_object_mut()
                        .unwrap()
                        .insert("sourceHash".into(), Value::String(source_hash.clone()));
                }
                if let Some(config_digest) = &delta.config_digest {
                    manifest
                        .as_object_mut()
                        .unwrap()
                        .insert("configDigest".into(), Value::String(config_digest.clone()));
                }
                let digest = crate::identity::compute_manifest_digest_value(
                    &manifest,
                    source_observation.as_ref(),
                );
                manifest
                    .as_object_mut()
                    .unwrap()
                    .insert("manifestDigest".into(), Value::String(digest));
                crate::store_delta::write_manifest(tx, &manifest)?;
            }
        }
        root_digest_tx(tx)?
    };

    set_clock(tx, "applied_clock", applied_clock)?;
    if let Some(seq) = delta.journal_seq {
        if !options.defer_journal_ack && has_table(tx, "event_journal")? {
            acknowledge_journal(tx, seq, applied_clock)?;
        }
    }

    if let Some(observation) = &delta.source_observation {
        write_source_observation(tx, observation)?;
    }
    if let Some(report) = &delta.file_report {
        update_file_report(tx, &path, report)?;
    }
    Ok(ApplyResult {
        applied: true,
        noop: false,
        path,
        applied_clock,
        order_writes,
        root_digest,
    })
}

fn write_source_observation(tx: &Connection, observation: &Value) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO generation(key,value) VALUES('sourceObservation',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![serde_json::to_string(observation).unwrap()],
    )?;
    Ok(())
}

fn update_file_report(tx: &Connection, path: &str, report: &Value) -> rusqlite::Result<()> {
    let Some(object) = report.as_object() else {
        return Ok(());
    };
    let existing: Option<String> = tx
        .query_row(
            "SELECT extra FROM files WHERE path=?1",
            params![path],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();
    let mut extra = match existing {
        Some(value) => {
            let parsed = serde_json::from_str::<Value>(&value)
                .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))?;
            parsed.as_object().cloned().ok_or_else(|| {
                rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "stored file extra must be a JSON object",
                )))
            })?
        }
        None => Map::new(),
    };
    extra.insert("__fileReport".into(), report.clone());
    tx.execute(
        "UPDATE files SET language=?1, provider=?2, parse_status=?3, error_node_count=?4, extra=?5 WHERE path=?6",
        params![
            object.get("language").and_then(Value::as_str),
            object.get("provider").and_then(Value::as_str),
            object.get("parseStatus").and_then(Value::as_str),
            object.get("errorNodeCount").and_then(Value::as_i64),
            serde_json::to_string(&Value::Object(extra)).unwrap(),
            path,
        ],
    )?;
    Ok(())
}
