//! One content-free freshness verdict for every Membrane consumer.
//!
//! The evaluator uses an epoch sandwich: snapshot/skills epoch A, bounded overlay
//! evidence, then epoch B. A verdict is returned only when
//! both epochs match. This prevents callers from observing a commit, Blueprint
//! reindex, or skills ingest assembled from different moments in time.

use crate::digest::digest_bytes;
use crate::MemoryStore;
use rightkit_fs::digest::Sha256Hasher;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const FRESHNESS_SCHEMA_VERSION: u32 = 1;
pub const MAX_FRESHNESS_ATTEMPTS: usize = 3;
pub const MAX_RETURNED_OVERLAY_ENTRIES: usize = 64;
const BLUEPRINT_FRAME_BYTES: usize = 16 * 1024;
const BLUEPRINT_REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const FIRST_AFTER_IDLE_THRESHOLD: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FreshnessEpoch {
    pub head_commit: Option<String>,
    pub base_commit: Option<String>,
    pub manifest_digest: Option<String>,
    pub blueprint_generation: Option<String>,
    pub graph_manifest_generation: Option<String>,
    pub graph_body_generation: Option<String>,
    pub skills_generation: Option<String>,
    /// Commits HEAD is ahead of the sealed generation's base commit.
    ///
    /// `Some(0)` means the generation describes HEAD exactly. `None` means the
    /// distance could not be measured (shallow clone, unrelated histories, or
    /// a git failure) — callers must treat that as "unknown", not "current".
    pub commit_distance: Option<u32>,
}

impl FreshnessEpoch {}

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayEntry {
    pub path: String,
    pub status: String,
    pub content_hash: String,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayObservation {
    pub stable: bool,
    #[serde(default)]
    pub entries: Vec<OverlayEntry>,
    #[serde(default)]
    pub limit_exceeded: bool,
    #[serde(default)]
    pub stage_elapsed_ms: BTreeMap<String, u64>,
}

pub trait FreshnessProbe {
    fn read_epoch(&mut self) -> Result<FreshnessEpoch, String>;
    fn read_overlay(&mut self) -> Result<OverlayObservation, String>;
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphState {
    Clean,
    DirtyOverlay,
    StaleSnapshot,
    MissingSnapshot,
    PartialReindex,
    ConcurrentUpdate,
    Indeterminate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReindexState {
    Idle,
    Partial,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderVerdict {
    pub freshness_class: String,
    pub usable: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderVerdicts {
    pub blueprint: ProviderVerdict,
    pub dirty_overlay: ProviderVerdict,
    pub skills: ProviderVerdict,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FreshnessVerdict {
    pub schema_version: u32,
    pub checked_at: String,
    pub service_generation: String,
    pub release_generation: String,
    pub first_after_idle: bool,
    pub idle_gap_ms: Option<u64>,
    pub cache_age_ms: Option<u64>,
    pub refresh_in_flight: bool,
    pub stage_elapsed_ms: BTreeMap<String, u64>,
    pub snapshot_id: String,
    pub stable: bool,
    pub attempts: usize,
    pub graph_state: GraphState,
    pub head_commit: Option<String>,
    pub base_commit: Option<String>,
    pub blueprint_base_commit: Option<String>,
    pub manifest_digest: Option<String>,
    pub blueprint_generation: Option<String>,
    pub skills_generation: Option<String>,
    pub overlay_digest: String,
    pub overlay_count: usize,
    pub overlay_truncated: bool,
    pub reindex_state: ReindexState,
    pub overlay_entries: Vec<OverlayEntry>,
    pub providers: ProviderVerdicts,
    pub reasons: Vec<String>,
}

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

pub fn evaluate_freshness(
    probe: &mut impl FreshnessProbe,
    requested_attempts: usize,
) -> FreshnessVerdict {
    let attempts = requested_attempts.clamp(1, MAX_FRESHNESS_ATTEMPTS);
    let mut stage_elapsed_ms = BTreeMap::new();
    for attempt in 1..=attempts {
        let before = match probe.read_epoch() {
            Ok(epoch) => epoch,
            // The probe says why it could not read the epoch -- an endpoint
            // that would not answer, a status payload it could not parse.
            // Discarding it left `epoch_unavailable` as the whole story, and
            // a caller cannot act on that.
            Err(reason) => {
                let mut verdict = indeterminate(attempt, "epoch_unavailable", stage_elapsed_ms);
                verdict.reasons.push(reason);
                return verdict;
            }
        };
        let overlay = match probe.read_overlay() {
            Ok(overlay) => overlay,
            // The probe distinguishes an absent overlay from a malformed one.
            // Discarding the error here put both under one code again, which
            // is the whole reason a malformed overlay was undiagnosable.
            Err(reason) => {
                let mut verdict = indeterminate(attempt, "overlay_unavailable", stage_elapsed_ms);
                verdict.reasons.push(reason);
                return verdict;
            }
        };
        merge_stage_elapsed(&mut stage_elapsed_ms, &overlay.stage_elapsed_ms);
        let after = match probe.read_epoch() {
            Ok(epoch) => epoch,
            Err(reason) => {
                let mut verdict = indeterminate(attempt, "epoch_unavailable", stage_elapsed_ms);
                verdict.reasons.push(reason);
                return verdict;
            }
        };

        if overlay.limit_exceeded {
            return indeterminate(attempt, "overlay_limit_exceeded", stage_elapsed_ms);
        }
        if overlay.stable && before == after {
            return classify(before, overlay.entries, attempt, stage_elapsed_ms);
        }
    }
    unavailable(
        GraphState::ConcurrentUpdate,
        attempts,
        "concurrent_update",
        stage_elapsed_ms,
    )
}

fn classify(
    epoch: FreshnessEpoch,
    mut entries: Vec<OverlayEntry>,
    attempts: usize,
    stage_elapsed_ms: BTreeMap<String, u64>,
) -> FreshnessVerdict {
    entries.sort();
    let overlay_count = entries.len();
    let overlay_digest = digest_overlay(&entries);
    let overlay_truncated = overlay_count > MAX_RETURNED_OVERLAY_ENTRIES;
    let returned_entries = entries
        .into_iter()
        .take(MAX_RETURNED_OVERLAY_ENTRIES)
        .collect::<Vec<_>>();

    let generations = [
        epoch.blueprint_generation.as_ref(),
        epoch.graph_manifest_generation.as_ref(),
        epoch.graph_body_generation.as_ref(),
    ];
    let present_generations = generations.iter().filter(|value| value.is_some()).count();
    let generations_match = present_generations == generations.len()
        && generations.windows(2).all(|pair| pair[0] == pair[1]);
    let snapshot_present = epoch.manifest_digest.is_some() && present_generations > 0;

    let (graph_state, reindex_state, blueprint_class, blueprint_usable, mut reasons) =
        if !snapshot_present && present_generations == 0 {
            (
                GraphState::MissingSnapshot,
                ReindexState::Unknown,
                "unknown",
                false,
                vec!["snapshot_missing".to_string()],
            )
        } else if !generations_match || epoch.manifest_digest.is_none() {
            (
                GraphState::PartialReindex,
                ReindexState::Partial,
                "unknown",
                false,
                vec!["generation_mismatch".to_string()],
            )
        } else if epoch.head_commit.is_none() || epoch.base_commit.is_none() {
            (
                GraphState::Indeterminate,
                ReindexState::Unknown,
                "unknown",
                false,
                vec!["commit_epoch_missing".to_string()],
            )
        } else if epoch.head_commit != epoch.base_commit {
            // Report the sealed source basis honestly, including one-commit
            // drift. Stale graph availability is an admission concern; hiding
            // lag here cannot substitute for authorized background refresh.
            (
                GraphState::StaleSnapshot,
                ReindexState::Idle,
                "stale_snapshot",
                true,
                vec!["snapshot_base_differs_from_head".to_string()],
            )
        } else if overlay_count > 0 {
            // Plan 1.2: a dirty worktree is an informational observation, never
            // a staleness verdict. `DirtyOverlay` maps to the "current" class
            // (see freshness_class) and the reason below is what surfaces it.
            (
                GraphState::DirtyOverlay,
                ReindexState::Idle,
                "committed_snapshot",
                true,
                vec!["dirty_overlay_observed".to_string()],
            )
        } else {
            (
                GraphState::Clean,
                ReindexState::Idle,
                "committed_snapshot",
                true,
                Vec::new(),
            )
        };

    if epoch.skills_generation.is_none() {
        reasons.push("skills_generation_missing".to_string());
    }
    // Provider availability is lane-local once the sandwich itself is stable. A partial
    // Blueprint publish must not disable a verified Git overlay or a coherent skills snapshot.
    let skills_usable = epoch.skills_generation.is_some();
    let overlay_base_commit = epoch.head_commit.clone();
    let blueprint_base_commit = epoch.base_commit.clone();
    let overlay_usable = overlay_count > 0 && overlay_base_commit.is_some();
    let snapshot_id = digest_snapshot(&epoch, &overlay_digest);

    let (first_after_idle, idle_gap_ms) = idle_observation();
    FreshnessVerdict {
        schema_version: FRESHNESS_SCHEMA_VERSION,
        checked_at: crate::time::now_iso(),
        service_generation: crate::release_identity::service_generation().to_string(),
        release_generation: crate::release_identity::release_generation(),
        first_after_idle,
        idle_gap_ms,
        cache_age_ms: Some(0),
        refresh_in_flight: false,
        stage_elapsed_ms,
        snapshot_id,
        stable: graph_state != GraphState::Indeterminate,
        attempts,
        graph_state,
        head_commit: epoch.head_commit,
        base_commit: overlay_base_commit,
        blueprint_base_commit,
        manifest_digest: epoch.manifest_digest,
        blueprint_generation: epoch.blueprint_generation,
        skills_generation: epoch.skills_generation,
        overlay_digest,
        overlay_count,
        overlay_truncated,
        reindex_state,
        overlay_entries: returned_entries,
        providers: ProviderVerdicts {
            blueprint: ProviderVerdict {
                freshness_class: blueprint_class.to_string(),
                usable: blueprint_usable,
            },
            dirty_overlay: ProviderVerdict {
                freshness_class: if overlay_count == 0 {
                    "current"
                } else {
                    "dirty_overlay"
                }
                .to_string(),
                usable: overlay_usable,
            },
            skills: ProviderVerdict {
                freshness_class: if skills_usable { "current" } else { "unknown" }.to_string(),
                usable: skills_usable,
            },
        },
        reasons,
    }
}

fn indeterminate(
    attempts: usize,
    reason: &str,
    stage_elapsed_ms: BTreeMap<String, u64>,
) -> FreshnessVerdict {
    unavailable(
        GraphState::Indeterminate,
        attempts,
        reason,
        stage_elapsed_ms,
    )
}

fn unavailable(
    state: GraphState,
    attempts: usize,
    reason: &str,
    stage_elapsed_ms: BTreeMap<String, u64>,
) -> FreshnessVerdict {
    let class = "unknown";
    let empty_overlay_digest = digest_overlay(&[]);
    let (first_after_idle, idle_gap_ms) = idle_observation();
    FreshnessVerdict {
        schema_version: FRESHNESS_SCHEMA_VERSION,
        checked_at: crate::time::now_iso(),
        service_generation: crate::release_identity::service_generation().to_string(),
        release_generation: crate::release_identity::release_generation(),
        first_after_idle,
        idle_gap_ms,
        cache_age_ms: Some(0),
        refresh_in_flight: false,
        stage_elapsed_ms,
        snapshot_id: digest_bytes(format!("{class}:{attempts}").as_bytes()),
        stable: false,
        attempts,
        graph_state: state,
        head_commit: None,
        base_commit: None,
        blueprint_base_commit: None,
        manifest_digest: None,
        blueprint_generation: None,
        skills_generation: None,
        overlay_digest: empty_overlay_digest,
        overlay_count: 0,
        overlay_truncated: false,
        reindex_state: ReindexState::Unknown,
        overlay_entries: Vec::new(),
        providers: ProviderVerdicts {
            blueprint: ProviderVerdict {
                freshness_class: class.to_string(),
                usable: false,
            },
            dirty_overlay: ProviderVerdict {
                freshness_class: class.to_string(),
                usable: false,
            },
            skills: ProviderVerdict {
                freshness_class: class.to_string(),
                usable: false,
            },
        },
        reasons: vec![reason.to_string()],
    }
}

fn merge_stage_elapsed(target: &mut BTreeMap<String, u64>, source: &BTreeMap<String, u64>) {
    for (stage, elapsed_ms) in source {
        let total = target.entry(stage.clone()).or_default();
        *total = total.saturating_add(*elapsed_ms);
    }
}

fn idle_observation() -> (bool, Option<u64>) {
    static LAST_CHECK: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
    let now = Instant::now();
    let mut last = LAST_CHECK
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let gap = last.as_ref().map(|previous| now.duration_since(*previous));
    let first = gap.is_none_or(|elapsed| elapsed >= FIRST_AFTER_IDLE_THRESHOLD);
    *last = Some(now);
    (
        first,
        gap.map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64),
    )
}

fn digest_snapshot(epoch: &FreshnessEpoch, overlay_digest: &str) -> String {
    let encoded = serde_json::to_vec(&(epoch, overlay_digest)).unwrap_or_default();
    digest_bytes(&encoded)
}

fn digest_overlay(entries: &[OverlayEntry]) -> String {
    let mut hasher = Sha256Hasher::new();
    for entry in entries {
        update_field(&mut hasher, entry.path.as_bytes());
        update_field(&mut hasher, entry.status.as_bytes());
        update_field(&mut hasher, entry.content_hash.as_bytes());
    }
    format!("sha256:{}", hasher.finalize())
}

fn update_field(hasher: &mut Sha256Hasher, bytes: &[u8]) {
    hasher.update(&(bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

pub struct FilesystemFreshnessProbe<'a> {
    repo_root: PathBuf,
    store: &'a MemoryStore,
    blueprint_endpoint: Option<PathBuf>,
    deadline: Option<rightkit_context_federation::deadline::Deadline>,
    /// The overlay this epoch read, or why it could not be used. Holding the
    /// reason keeps a malformed overlay distinguishable from an absent one:
    /// discarding the deserialization error reported both as "unavailable".
    pending_overlay: Option<Result<OverlayObservation, String>>,
}

impl<'a> FilesystemFreshnessProbe<'a> {
    pub fn new(repo_root: PathBuf, store: &'a MemoryStore) -> Self {
        Self {
            repo_root,
            store,
            blueprint_endpoint: None,
            deadline: None,
            pending_overlay: None,
        }
    }

    /// Bind a Blueprint endpoint explicitly for isolated conformance tests.
    pub fn with_blueprint_endpoint(mut self, endpoint: PathBuf) -> Self {
        self.blueprint_endpoint = Some(endpoint);
        self
    }
}

impl FreshnessProbe for FilesystemFreshnessProbe<'_> {
    fn read_epoch(&mut self) -> Result<FreshnessEpoch, String> {
        if self
            .deadline
            .is_some_and(|deadline| deadline.is_exhausted_at(Instant::now()))
        {
            return Err("federation deadline exhausted during owner binding".to_owned());
        }
        let status = self
            .blueprint_endpoint
            .as_deref()
            .map(|endpoint| read_blueprint_status_at(endpoint, &self.repo_root))
            .unwrap_or_else(|| read_blueprint_status_resident(&self.repo_root, self.deadline))?;
        self.pending_overlay = status
            .get("result")
            .and_then(|value| value.get("overlay"))
            .filter(|value| {
                value.get("available").and_then(serde_json::Value::as_bool) == Some(true)
            })
            .cloned()
            .map(|value| {
                serde_json::from_value::<OverlayObservation>(value)
                    .map_err(|error| format!("Blueprint overlay evidence is malformed: {error}"))
            });
        let head_commit = json_string(&status, &[&["result", "repository", "revision"]]);
        let manifest = status.get("result").and_then(|value| value.get("manifest"));
        let blueprint_generation = json_string(
            &status,
            &[
                &["generation"],
                &["result", "generation"],
                &["result", "manifest", "generationId"],
            ],
        );
        let base_commit = manifest
            .and_then(|value| json_string(value, &[&["baseCommit"], &["repo", "baseCommit"]]));
        let manifest_digest = manifest.and_then(|value| {
            json_string(value, &[&["manifestDigest"]]).or_else(|| {
                serde_json::to_vec(value)
                    .ok()
                    .map(|bytes| digest_bytes(&bytes))
            })
        });
        let graph_manifest_generation = blueprint_generation.clone();
        let graph_body_generation = blueprint_generation.clone();

        Ok(FreshnessEpoch {
            head_commit,
            base_commit: base_commit.clone(),
            manifest_digest,
            blueprint_generation,
            graph_manifest_generation,
            graph_body_generation,
            commit_distance: status
                .get("result")
                .and_then(|value| value.get("overlay"))
                .and_then(|value| value.get("commitDistance"))
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok()),
            skills_generation: Some(self.store.skills_generation()?),
        })
    }

    fn read_overlay(&mut self) -> Result<OverlayObservation, String> {
        match self.pending_overlay.take() {
            Some(overlay) => overlay,
            None => Err("Blueprint overlay evidence unavailable".to_string()),
        }
    }
}

fn blueprint_status_request(repo_root: &Path) -> Result<Vec<u8>, String> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let request = serde_json::json!({
        "protocolVersion": 1,
        "requestId": format!("membrane-freshness-{}-{nonce}", std::process::id()),
        "repoId": serde_json::Value::Null,
        "generation": serde_json::Value::Null,
        "method": "status",
        "deadlineMs": 2000,
        "input": { "repoRoot": repo_root },
    });
    let mut bytes = serde_json::to_vec(&request).map_err(|error| error.to_string())?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn exchange_blueprint_status<T: Read + Write>(
    stream: &mut T,
    repo_root: &Path,
) -> Result<serde_json::Value, String> {
    let deadline = Instant::now() + BLUEPRINT_REQUEST_TIMEOUT;
    stream
        .write_all(&blueprint_status_request(repo_root)?)
        .map_err(|error| error.to_string())?;
    stream.flush().map_err(|error| error.to_string())?;
    let mut frame = Vec::new();
    let mut byte = [0_u8; 1];
    while frame.len() < BLUEPRINT_FRAME_BYTES {
        if Instant::now() >= deadline {
            return Err("Blueprint status request timed out".to_string());
        }
        let count = stream.read(&mut byte).map_err(|error| error.to_string())?;
        if count == 0 || byte[0] == b'\n' {
            break;
        }
        frame.push(byte[0]);
    }
    parse_blueprint_status_frame(&frame)
}

fn parse_blueprint_status_frame(frame: &[u8]) -> Result<serde_json::Value, String> {
    if frame.is_empty() {
        return Err("Blueprint daemon returned no status frame".to_string());
    }
    if frame.len() >= BLUEPRINT_FRAME_BYTES {
        return Err("Blueprint status frame exceeds limit".to_string());
    }
    let value: serde_json::Value =
        serde_json::from_slice(frame).map_err(|error| error.to_string())?;
    if value
        .get("protocolVersion")
        .and_then(serde_json::Value::as_u64)
        != Some(1)
    {
        return Err("Blueprint protocol version mismatch".to_string());
    }
    if value.get("ok").and_then(serde_json::Value::as_bool) != Some(true) {
        return Err(format!(
            "Blueprint status failed: {}",
            value.get("error").unwrap_or(&serde_json::Value::Null)
        ));
    }
    Ok(value)
}

#[cfg(unix)]
fn read_blueprint_status_at(
    endpoint: &Path,
    repo_root: &Path,
) -> Result<serde_json::Value, String> {
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(endpoint).map_err(|error| error.to_string())?;
    stream
        .set_read_timeout(Some(BLUEPRINT_REQUEST_TIMEOUT))
        .map_err(|error| error.to_string())?;
    stream
        .set_write_timeout(Some(BLUEPRINT_REQUEST_TIMEOUT))
        .map_err(|error| error.to_string())?;
    exchange_blueprint_status(&mut stream, repo_root)
}

#[cfg(windows)]
fn read_blueprint_status_at(
    endpoint: &Path,
    repo_root: &Path,
) -> Result<serde_json::Value, String> {
    let mut stream = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(endpoint)
        .map_err(|error| error.to_string())?;
    exchange_blueprint_status(&mut stream, repo_root)
}

/// Resident freshness read: the engine's resident Blueprint service already
/// owns watcher observation for enrolled roots, so the barrier receipt is the
/// trustworthy maintenance state — `source_clock` vs `applied_clock`,
/// `event_gap`, `generation_complete`. A caught-up watcher means the sealed
/// generation covers everything the watcher observed; HEAD itself is then
/// re-read cheaply (the watcher cannot see `.git` internals) and commit
/// distance is measured only when it moved. No whole-worktree fingerprint is
/// ever spawned on this path. `None` means no resident coverage — the caller
/// falls back to the bounded non-resident read.
pub(crate) fn read_blueprint_status_resident(
    repo_root: &Path,
    deadline: Option<rightkit_context_federation::deadline::Deadline>,
) -> Result<serde_json::Value, String> {
    let Some(service) = crate::service::resident_blueprint_service(repo_root) else {
        return read_blueprint_status_until(repo_root, deadline);
    };
    let remaining = || {
        deadline
            .map(|value| value.remaining_at(Instant::now()))
            .unwrap_or(Duration::from_secs(5))
    };
    // Bounded barrier wait: a healthy watcher answers instantly; a reconcile
    // in flight either lands quickly or reports Timeout (stale), never a
    // guessed verdict.
    let receipts = service.barrier_all(Some(remaining().min(Duration::from_millis(300))));
    let wanted = std::fs::canonicalize(repo_root)
        .map(|path| path.to_string_lossy().to_lowercase())
        .unwrap_or_else(|_| repo_root.to_string_lossy().to_lowercase());
    let receipt = receipts
        .iter()
        .find(|receipt| {
            receipt
                .repo_root
                .eq_ignore_ascii_case(repo_root.to_string_lossy().as_ref())
                || std::fs::canonicalize(&receipt.repo_root)
                    .map(|path| path.to_string_lossy().to_lowercase() == wanted)
                    .unwrap_or(false)
        })
        .ok_or_else(|| "resident Blueprint watcher does not cover repository".to_owned())?;
    if receipt.event_gap
        || receipt.barrier_result == rightkit_repo_graph::contracts::BarrierResult::GapBlocked
    {
        return Err("resident Blueprint watcher observation gap".to_owned());
    }
    if !receipt.generation_complete {
        return Err("resident Blueprint generation incomplete".to_owned());
    }
    let caught_up =
        receipt.barrier_result == rightkit_repo_graph::contracts::BarrierResult::CaughtUp;

    // Sealed-generation basis only — `liveObservation:false` keeps the status
    // read strictly on persisted envelope fields (no git spawns at all).
    let mut request = rightkit_repo_graph::BlueprintRequest::new(
        format!(
            "membrane-freshness-resident-{}-{}",
            std::process::id(),
            crate::time::now_millis()
        ),
        rightkit_repo_graph::Operation::Status,
        repo_root.to_string_lossy(),
    );
    request.deadline_ms = remaining().as_millis().clamp(10, 2_000) as u64;
    request.input["liveObservation"] = serde_json::Value::Bool(false);
    let response = service.dispatch_request(request, rightkit_repo_graph::CancellationToken::new());
    let result = response.result.ok_or_else(|| {
        response
            .error
            .map(|error| format!("{}: {}", error.code, error.message))
            .unwrap_or_else(|| "resident Blueprint status returned no result".to_owned())
    })?;
    let generation = result
        .get("generationId")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let source_hash = result
        .get("sourceHash")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let sealed_observation = result.get("sourceObservation");
    let sealed_head = sealed_observation
        .and_then(|value| value.get("head").or_else(|| value.get("baseCommit")))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .or_else(|| source_hash.clone());
    if generation.is_none() || sealed_head.is_none() {
        return Err("resident Blueprint sealed generation basis missing".to_owned());
    }

    let (state, head_revision, commit_distance) = if !caught_up {
        // The watcher observed changes not yet applied to this generation —
        // the snapshot is behind observed state. `stale` is the honest
        // direction; a transient reconcile resolves on the next read.
        (
            "stale",
            generation
                .as_deref()
                .map(|value| format!("pending:{value}")),
            Some(2),
        )
    } else {
        // Bounded HEAD validation: `git commit` moves HEAD without touching
        // watched files, so a caught-up watcher cannot prove head identity.
        // `rev-parse` is a cheap index read — still bounded, never unbounded.
        let head_budget = remaining().min(Duration::from_millis(400));
        match rightkit_repo_graph::git_source_observation::git_base_commit_bounded(
            &repo_root.to_string_lossy(),
            head_budget,
        ) {
            None => return Err("resident Blueprint head observation unavailable".to_owned()),
            Some(head) if Some(head.as_str()) == sealed_head.as_deref() => {
                ("fresh", Some(head), Some(0))
            }
            Some(head) => {
                // Committed drift the file watcher cannot observe. Measure the
                // lag honestly; an unmeasurable distance stays stale.
                let distance_budget = remaining().min(Duration::from_millis(400));
                let distance = sealed_head
                    .as_deref()
                    .and_then(|base| {
                        rightkit_repo_graph::git_source_observation::git_commit_distance_bounded(
                            &repo_root.to_string_lossy(),
                            base,
                            distance_budget,
                        )
                    })
                    .and_then(|value| u32::try_from(value).ok());
                ("stale", Some(head), distance.or(Some(u32::MAX)))
            }
        }
    };
    Ok(serde_json::json!({
        "protocolVersion": 1,
        "ok": true,
        "generation": generation,
        "result": {
            "repository": {"revision": head_revision},
            "manifest": {
                "generationId": generation,
                "baseCommit": sealed_head,
                "manifestDigest": source_hash,
            },
            "overlay": {
                // The watcher IS the overlay observation on this path: gap
                // and missing coverage already returned typed errors above.
                // `stable:false` when a barrier Timeout leaves observed
                // changes unapplied — the epoch sandwich then reports
                // concurrent_update rather than classifying a mid-reconcile
                // generation as fresh.
                "available": true,
                "stable": caught_up,
                "entries": [],
                "commitDistance": commit_distance,
            },
            "state": state,
            "observationMode": "resident_watcher",
            "watcherBarrier": receipt.barrier_result,
            "watcherSourceClock": receipt.source_clock,
            "watcherAppliedClock": receipt.applied_clock,
        },
    }))
}

fn read_blueprint_status_until(
    repo_root: &Path,
    deadline: Option<rightkit_context_federation::deadline::Deadline>,
) -> Result<serde_json::Value, String> {
    use rightkit_repo_graph::{BlueprintRequest, CancellationToken, Operation};
    let request_id = format!(
        "membrane-freshness-{}-{}",
        std::process::id(),
        crate::time::now_millis()
    );
    // Non-resident fallback: a bounded Status dispatch through the installed
    // operation. The operation itself now stages observation under the
    // request deadline (HEAD first, worktree fingerprint under what remains),
    // so the caller's remaining budget is the honest bound — no blanket
    // availability floor. Too little budget yields an `unavailable` state,
    // which maps to a typed epoch error, not a false stale/current claim.
    let remaining = deadline
        .map(|deadline| deadline.remaining_at(Instant::now()))
        .unwrap_or(Duration::from_secs(30))
        .min(Duration::from_millis(
            rightkit_repo_graph::model::MAX_BUILD_DEADLINE_MS,
        ));
    if remaining < Duration::from_millis(200) {
        return Err(format!(
            "freshness_budget_insufficient: {}ms remaining, cannot bound a Blueprint status read",
            remaining.as_millis()
        ));
    }
    let mut request =
        BlueprintRequest::new(request_id, Operation::Status, repo_root.to_string_lossy());
    request.deadline_ms = remaining.as_millis().clamp(10, 30_000) as u64;
    let response = crate::blueprint_one_shot::dispatch_native(request, CancellationToken::new());
    let result = response.result.ok_or_else(|| {
        response
            .error
            .map(|error| format!("{}: {}", error.code, error.message))
            .unwrap_or_else(|| "native Blueprint status returned no result".to_owned())
    })?;
    let state = result
        .get("state")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("corrupt");
    let generation = result
        .get("generationId")
        .and_then(serde_json::Value::as_str);
    let source_hash = result.get("sourceHash").and_then(serde_json::Value::as_str);
    match state {
        // Only an observed current state may claim head identity. `stale`
        // carries a marker that cannot equal the base commit, so the epoch
        // classifies `stale_snapshot`. `unknown`/`unavailable`/`corrupt`
        // surface as typed epoch errors — never as a guessed verdict.
        "fresh" | "stale" => {}
        "building" => {
            return Err(
                "Blueprint freshness observation building: the graph is rebuilding and is not current until it publishes"
                    .to_owned(),
            )
        }
        other => return Err(format!("Blueprint freshness observation {other}")),
    }
    let current = state == "fresh";
    let snapshot_available = generation.is_some() && source_hash.is_some();
    let head_revision = if current {
        source_hash.map(str::to_owned)
    } else {
        generation.map(|value| format!("stale:{value}"))
    };
    Ok(serde_json::json!({
        "protocolVersion": 1,
        "ok": true,
        "generation": generation,
        "result": {
            "repository": {"revision": head_revision},
            "manifest": {
                "generationId": generation,
                "baseCommit": source_hash,
                "manifestDigest": source_hash,
            },
            "overlay": {
                "available": snapshot_available,
                "stable": true,
                "entries": [],
                "commitDistance": if current { 0 } else { 2 },
            },
            "state": state,
        },
    }))
}

pub fn evaluate_repository_freshness(store: &MemoryStore, repo_root: PathBuf) -> FreshnessVerdict {
    evaluate_repository_freshness_until(store, repo_root, None)
}

pub(crate) fn evaluate_repository_freshness_until(
    store: &MemoryStore,
    repo_root: PathBuf,
    deadline: Option<rightkit_context_federation::deadline::Deadline>,
) -> FreshnessVerdict {
    let mut probe = FilesystemFreshnessProbe::new(repo_root, store);
    probe.deadline = deadline;
    evaluate_freshness(&mut probe, MAX_FRESHNESS_ATTEMPTS)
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

fn json_string(value: &serde_json::Value, paths: &[&[&str]]) -> Option<String> {
    paths.iter().find_map(|path| {
        let mut cursor = value;
        for component in *path {
            cursor = cursor.get(*component)?;
        }
        cursor.as_str().map(str::to_string)
    })
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[derive(Clone, Debug)]
pub struct CommittedWrite {
    pub id: String,
    pub body: String,
    pub keywords: Vec<String>,
    pub scope: rightkit_memory_store::scope::RowScopeV1,
    pub revision: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PacketRevisionsV1 {
    pub source_revision: Option<String>,
    pub grant_revision: u64,
    pub index_revision: Option<String>,
    pub overlay_revision: u64,
}

static COMMITTED_WRITES: OnceLock<Mutex<Vec<CommittedWrite>>> = OnceLock::new();
static COMMITTED_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn committed_writes() -> std::sync::MutexGuard<'static, Vec<CommittedWrite>> {
    COMMITTED_WRITES
        .get_or_init(|| Mutex::new(Vec::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn record_committed_write(
    id: &str,
    body: &str,
    keywords: &[String],
    scope: rightkit_memory_store::scope::RowScopeV1,
) -> u64 {
    let revision = COMMITTED_REVISION.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    let mut writes = committed_writes();
    writes.retain(|write| write.id != id);
    writes.push(CommittedWrite {
        id: id.to_owned(),
        body: body.to_owned(),
        keywords: keywords.to_vec(),
        scope,
        revision,
    });
    revision
}

pub fn committed_write_revision() -> u64 {
    COMMITTED_REVISION.load(std::sync::atomic::Ordering::SeqCst)
}

pub fn forget_committed_write(id: &str) {
    committed_writes().retain(|write| write.id != id);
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
