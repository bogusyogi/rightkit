//! The grant half of `blueprint/src/lib/receipt-store.mjs` that belongs to the graph:
//! `grant issue` and `grant check`.
//!
//! A scope grant names a task, a repository, a generation and path globs for a bounded time and
//! is signed with an HMAC-SHA256 key kept beside the graph store (`grant.key`, grants in
//! `grants/<receiptId>.json`). Checking runs [`crate::security::validate_scope_grant`] over each
//! stored grant with this module's signature verifier. The key lives where the repository's agent
//! can read it, as in the legacy module, so a grant proves only that Blueprint issued it under
//! this store: the trusted host's own verifier stays the authority for admission. The receipt
//! store of orientation receipts and its revocation remain host-owned.

use crate::api::BlueprintError;
use crate::contracts::ScopeGrantV1;
use crate::run_ledger::hmac_sha256_hex;
use crate::security::{canonical_root, validate_scope_grant, verify_session_token};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const GRANT_KEY_NAME: &str = "grant.key";
const GRANT_DIR_NAME: &str = "grants";
const DEFAULT_TTL_MINUTES: u64 = 120;

fn grant_root(root: &Path) -> PathBuf {
    crate::graph_dir::graph_dir(root)
}

fn key_path(root: &Path) -> PathBuf {
    grant_root(root).join(GRANT_KEY_NAME)
}

fn grants_dir(root: &Path) -> PathBuf {
    grant_root(root).join(GRANT_DIR_NAME)
}

fn failed(error: std::io::Error) -> BlueprintError {
    BlueprintError::new("grant_store_failed", error.to_string())
}

fn ensure_key(root: &Path) -> Result<String, BlueprintError> {
    let path = key_path(root);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(failed)?;
    }
    if !path.exists() {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes)
            .map_err(|error| BlueprintError::new("grant_key_failed", error.to_string()))?;
        fs::write(&path, rightkit_fs::digest::hex(&bytes)).map_err(failed)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }
    }
    Ok(fs::read_to_string(&path).map_err(failed)?.trim().to_owned())
}

/// The signed payload JSON, in the legacy key order.
fn payload_text(grant: &ScopeGrantV1) -> String {
    format!(
        "{{\"taskId\":{},\"repoRoot\":{},\"generationId\":{},\"receiptId\":{},\"paths\":{},\"issuedMs\":{},\"ttlMs\":{}}}",
        Value::String(grant.task_id.clone()),
        Value::String(grant.repo_root.clone()),
        json!(grant.generation_id),
        Value::String(grant.receipt_id.clone()),
        json!(grant.paths),
        grant.issued_ms,
        grant.ttl_ms,
    )
}

fn sign(grant: &ScopeGrantV1, key: &str) -> String {
    hmac_sha256_hex(key.as_bytes(), payload_text(grant).as_bytes())
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Issue a grant for `task_id` over `paths` (globs: `**`, `*`, `?`) of the generation
/// `generation_id`, valid for `ttl_minutes` (120 by default). Answers the grant and the path it
/// was written to.
pub fn issue_scope_grant(
    root: &Path,
    generation_id: Option<&str>,
    task_id: &str,
    paths: &[String],
    ttl_minutes: Option<u64>,
    issued_ms: Option<u64>,
) -> Result<Value, BlueprintError> {
    let normalized: BTreeSet<String> = paths
        .iter()
        .map(|path| {
            let replaced = path.replace('\\', "/");
            replaced.strip_prefix("./").unwrap_or(&replaced).to_owned()
        })
        .filter(|path| !path.is_empty())
        .collect();
    if task_id.trim().is_empty() {
        return Err(BlueprintError::new(
            "grant_task_required",
            "grant taskId is required",
        ));
    }
    if normalized.is_empty() {
        return Err(BlueprintError::new(
            "grant_paths_required",
            "grant paths are required",
        ));
    }
    let canonical = canonical_root(root)
        .map_err(|_| BlueprintError::new("root_escape", "repository root is unavailable"))?;
    let mut grant = ScopeGrantV1 {
        task_id: task_id.to_owned(),
        repo_root: canonical.to_string_lossy().into_owned(),
        generation_id: generation_id.map(str::to_owned),
        receipt_id: crate::freshness_barrier::random_uuid(),
        paths: normalized.into_iter().collect(),
        issued_ms: issued_ms.unwrap_or_else(now_ms),
        ttl_ms: ttl_minutes
            .unwrap_or(DEFAULT_TTL_MINUTES)
            .saturating_mul(60_000)
            .max(1),
        signature: String::new(),
    };
    let key = ensure_key(root)?;
    grant.signature = sign(&grant, &key);
    let path = grants_dir(root).join(format!("{}.json", grant.receipt_id));
    let value = serde_json::to_value(&grant)
        .map_err(|error| BlueprintError::new("grant_store_failed", error.to_string()))?;
    crate::incremental_phase2::write_json_atomic(&path, &value)?;
    Ok(json!({"grant": value, "path": path.to_string_lossy()}))
}

/// Check whether a stored, correctly signed, unexpired grant of `task_id` (and of
/// `generation_id` when given) covers `requested_path`. Answers `{ allowed, reason }` with
/// `grant_match`, `grant_key_missing`, `grant_missing` or `grant_miss`, and the grant on a match.
pub fn check_scope_grant(
    root: &Path,
    generation_id: Option<&str>,
    task_id: &str,
    requested_path: &str,
    now: Option<u64>,
) -> Value {
    let key_file = key_path(root);
    let Ok(key) = fs::read_to_string(&key_file) else {
        return json!({"allowed": false, "reason": "grant_key_missing"});
    };
    let key = key.trim().to_owned();
    let Ok(entries) = fs::read_dir(grants_dir(root)) else {
        return json!({"allowed": false, "reason": "grant_missing"});
    };
    let now_ms = now.unwrap_or_else(now_ms);
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    for file in files {
        let Some(grant) = fs::read_to_string(&file)
            .ok()
            .and_then(|text| serde_json::from_str::<ScopeGrantV1>(&text).ok())
        else {
            continue;
        };
        let verifier = |candidate: &ScopeGrantV1| {
            verify_session_token(
                sign(candidate, &key).as_bytes(),
                candidate.signature.as_bytes(),
            )
        };
        let wanted_generation = generation_id.or(grant.generation_id.as_deref());
        if validate_scope_grant(
            &grant,
            task_id,
            root,
            wanted_generation,
            requested_path,
            now_ms,
            &verifier,
        )
        .is_ok()
        {
            return json!({"allowed": true, "reason": "grant_match", "grant": grant});
        }
    }
    json!({"allowed": false, "reason": "grant_miss"})
}
