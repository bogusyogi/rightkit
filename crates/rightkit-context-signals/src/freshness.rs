use crate::digest::digest_bytes;
use crate::MemoryStore;
pub use rightkit_context_pipeline::freshness::*;
use rightkit_fs::digest::Sha256Hasher;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Hash-bound barrier proof consumed by Membrane adapters. The working-tree
/// graph remains session-neutral; overlay identity is carried only here.
pub fn source_barrier_receipt(
    verdict: &FreshnessVerdict,
    repository_id: &str,
    session_id: &str,
    worktree_path: &str,
) -> serde_json::Value {
    let generation_id = contract_digest(
        verdict
            .blueprint_generation
            .clone()
            .unwrap_or_else(|| digest_bytes(verdict.snapshot_id.as_bytes())),
    );
    let manifest_digest = contract_digest(
        verdict
            .manifest_digest
            .clone()
            .unwrap_or_else(|| digest_bytes(verdict.snapshot_id.as_bytes())),
    );
    let source_observation_digest = digest_bytes(
        serde_json::json!({
            "head": verdict.head_commit,
            "base": verdict.base_commit,
            "blueprint_base": verdict.blueprint_base_commit,
            "generation": generation_id,
        })
        .to_string()
        .as_bytes(),
    );
    let status = match verdict.graph_state {
        GraphState::Clean | GraphState::DirtyOverlay => "current",
        GraphState::StaleSnapshot => "stale",
        GraphState::ConcurrentUpdate => "drifted",
        GraphState::PartialReindex => "degraded",
        GraphState::MissingSnapshot | GraphState::Indeterminate => "blocked",
    };
    serde_json::json!({
        "schema": "membrane.source-barrier-receipt.v1",
        "repository_id": repository_id,
        "barrier_clock": 0,
        "applied_graph_clock": 0,
        "event_gap": verdict.reasons.iter().any(|reason| reason == "event_gap"),
        "generation_id": generation_id.clone(),
        "manifest_digest": manifest_digest,
        "source_observation_digest": source_observation_digest,
        "dirty_overlay_digest": contract_digest(verdict.overlay_digest.clone()),
        "overlay_identity": {
            "session_id": session_id,
            "worktree_path": worktree_path,
            "generation_id": generation_id,
            "overlay_digest": contract_digest(verdict.overlay_digest.clone()),
        },
        "status": status,
    })
}

fn contract_digest(value: String) -> String {
    if value.len() == 71
        && value.starts_with("sha256:")
        && value[7..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        value
    } else {
        digest_bytes(value.as_bytes())
    }
}

#[derive(Clone, Default)]
pub struct FreshnessCoordinator {
    state: Arc<Mutex<HashMap<PathBuf, FreshnessCacheEntry>>>,
}

#[derive(Clone, Default)]
struct FreshnessCacheEntry {
    verdict: Option<FreshnessVerdict>,
    observed_at: Option<Instant>,
    refresh_in_flight: bool,
}

impl FreshnessCoordinator {
    /// Return the most recent generation-stamped verdict immediately and refresh it on a
    /// background thread. Repository observation is never executed by the prompt HTTP waiter.
    pub fn latest_or_schedule(&self, store: MemoryStore, repo_root: PathBuf) -> FreshnessVerdict {
        let refresh_root = repo_root.clone();
        self.latest_or_schedule_with(repo_root, move || {
            evaluate_repository_freshness(&store, refresh_root)
        })
    }

    fn latest_or_schedule_with<F>(&self, repo_root: PathBuf, evaluator: F) -> FreshnessVerdict
    where
        F: FnOnce() -> FreshnessVerdict + Send + 'static,
    {
        let (mut returned, launch) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let entry = state.entry(repo_root.clone()).or_default();
            let launch = !entry.refresh_in_flight;
            if launch {
                entry.refresh_in_flight = true;
            }
            let mut returned = entry
                .verdict
                .clone()
                .unwrap_or_else(refresh_pending_verdict);
            returned.cache_age_ms = entry.observed_at.map(elapsed_ms);
            returned.refresh_in_flight = entry.refresh_in_flight;
            (returned, launch)
        };

        if launch {
            let coordinator = self.clone();
            std::thread::spawn(move || {
                let evaluated = std::panic::catch_unwind(std::panic::AssertUnwindSafe(evaluator));
                let mut state = coordinator
                    .state
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                let entry = state.entry(repo_root).or_default();
                if let Ok(mut verdict) = evaluated {
                    verdict.cache_age_ms = Some(0);
                    verdict.refresh_in_flight = false;
                    entry.verdict = Some(verdict);
                    entry.observed_at = Some(Instant::now());
                }
                entry.refresh_in_flight = false;
            });
        }
        returned.refresh_in_flight = true;
        returned
    }
}

fn refresh_pending_verdict() -> FreshnessVerdict {
    let mut verdict = unavailable(
        GraphState::Indeterminate,
        0,
        "refresh_pending",
        BTreeMap::new(),
    );
    verdict.refresh_in_flight = true;
    verdict
}

/// Canonicalize a requested repository and confine it to the configured workspace.
/// Errors intentionally omit filesystem paths so the HTTP surface stays content-free.
pub fn canonical_repo_root(
    requested: &Path,
    configured_workspace: &Path,
) -> Result<PathBuf, String> {
    if !crate::outside_path::accepted(&requested.to_string_lossy()) {
        return Err(crate::outside_path::REFUSED.to_owned());
    }
    let allowed = configured_workspace
        .canonicalize()
        .map_err(|_| "configured workspace is unavailable".to_string())?;
    let requested = requested
        .canonicalize()
        .map_err(|_| "repoRoot is not an existing directory".to_string())?;
    if !requested.is_dir() {
        return Err("repoRoot is not an existing directory".to_string());
    }
    if requested == allowed || requested.starts_with(&allowed) {
        Ok(requested)
    } else {
        Err("repoRoot is outside the configured workspace".to_string())
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PacketRevisionsV1 {
    pub source_revision: Option<String>,
    pub grant_revision: u64,
    pub index_revision: Option<String>,
    pub overlay_revision: u64,
}

pub fn committed_write_revision() -> u64 {
    COMMITTED_REVISION.load(std::sync::atomic::Ordering::SeqCst)
}

pub fn retire_committed_writes_through(revision: u64) {
    committed_writes().retain(|write| write.revision > revision);
}

pub fn committed_writes_matching(
    query: &str,
    caller: Option<&rightkit_memory_store::scope::CallerScopeV1>,
    limit: usize,
) -> Vec<CommittedWrite> {
    let terms: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|term| term.len() > 1)
        .map(str::to_lowercase)
        .collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(usize, CommittedWrite)> = committed_writes()
        .iter()
        .filter(|write| caller.is_none_or(|caller| caller.can_read(&write.scope)))
        .filter_map(|write| {
            let haystack = format!("{} {}", write.body, write.keywords.join(" ")).to_lowercase();
            let score = terms
                .iter()
                .filter(|term| haystack.contains(term.as_str()))
                .count();
            (score > 0).then(|| (score, write.clone()))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.revision.cmp(&a.1.revision)));
    hits.into_iter()
        .take(limit)
        .map(|(_, write)| write)
        .collect()
}

#[cfg(all(test, windows))]
mod outside_path_tests {
    use super::*;

    #[test]
    fn a_network_repo_root_is_refused_by_its_text() {
        let answer = canonical_repo_root(
            Path::new(r"\\name.invalid\share"),
            Path::new(env!("CARGO_MANIFEST_DIR")),
        );
        assert_eq!(answer, Err(crate::outside_path::REFUSED.to_owned()));
    }
}
