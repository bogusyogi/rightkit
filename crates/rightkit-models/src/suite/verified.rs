//! Installed means verified (RK-D23, rule S24). A model whose files verify is `Ready`; it is
//! installed on this machine only once one verification request has passed through the runtime
//! that already executes it, inside the machine's budget, on this hardware profile. The installer
//! runs no inference: the caller hands in the runtime's own call.
//!
//! Records live at `<models-root>/.verified/<id>.json`, which the store's GC skips.

use crate::suite::catalog::ModelSpec;
use crate::suite::manifest::VerifyMode;
use crate::suite::store::{status_at, EntryState, ModelStatus};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// One verification request and its result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerificationRecord {
    pub model_id: String,
    pub model_version: String,
    /// `Hardware::profile_id()` of the machine it ran on.
    pub hardware_profile: String,
    /// The runtime that executed the request, as the caller names it.
    pub runtime: String,
    pub elapsed_ms: u64,
    pub budget_ms: u64,
    pub passed: bool,
    /// Why it failed, when it did. Never model output.
    #[serde(default)]
    pub failure: Option<String>,
    pub at_unix: u64,
}

/// Whether a model is installed on this machine.
#[derive(Debug, Clone)]
pub enum InstallVerdict {
    /// The files are not `Ready`.
    NotReady(ModelStatus),
    /// The files verify and no passing request is recorded for this version and hardware.
    AwaitingVerification(ModelStatus),
    /// The last request on this version and hardware failed or ran over budget.
    FailedVerification(VerificationRecord),
    Installed(VerificationRecord),
}

impl InstallVerdict {
    pub fn is_installed(&self) -> bool {
        matches!(self, InstallVerdict::Installed(_))
    }
}

/// `<models-root>/.verified`.
pub fn verified_dir_at(models_root: &Path) -> PathBuf {
    models_root.join(".verified")
}

fn record_path(models_root: &Path, model_id: &str) -> Option<PathBuf> {
    let valid = !model_id.is_empty()
        && model_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !model_id.starts_with('.');
    valid.then(|| verified_dir_at(models_root).join(format!("{model_id}.json")))
}

/// The recorded verification for `model_id`, if any.
pub fn read_verification(
    models_root: &Path,
    model_id: &str,
) -> Result<Option<VerificationRecord>, String> {
    let Some(path) = record_path(models_root, model_id) else {
        return Err(format!("invalid model id {model_id:?}"));
    };
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|e| format!("read {}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("read {}: {e}", path.display())),
    }
}

/// Runs one verification request through `run` (the runtime's own call) and records the result.
/// The files must be `Ready` at full depth first; otherwise nothing runs. A request that passes
/// but takes longer than `budget` is recorded as failed.
pub fn verify_install(
    models_root: &Path,
    spec: &ModelSpec,
    hardware_profile: &str,
    runtime: &str,
    budget: Duration,
    run: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<InstallVerdict, String> {
    let status = status_at(models_root, spec, VerifyMode::Full);
    if status.state != EntryState::Ready {
        return Ok(InstallVerdict::NotReady(status));
    }
    let Some(path) = record_path(models_root, spec.id) else {
        return Err(format!("invalid model id {:?}", spec.id));
    };
    let started = Instant::now();
    let outcome = run(&status.dir);
    let elapsed = started.elapsed();
    let failure = match outcome {
        Err(e) => Some(e),
        Ok(()) if elapsed > budget => Some(format!(
            "took {} ms, over the {} ms budget",
            elapsed.as_millis(),
            budget.as_millis()
        )),
        Ok(()) => None,
    };
    let record = VerificationRecord {
        model_id: spec.id.to_string(),
        model_version: spec.version.to_string(),
        hardware_profile: hardware_profile.to_string(),
        runtime: runtime.to_string(),
        elapsed_ms: elapsed.as_millis() as u64,
        budget_ms: budget.as_millis() as u64,
        passed: failure.is_none(),
        failure,
        at_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    };
    let dir = verified_dir_at(models_root);
    fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let json = serde_json::to_vec_pretty(&record).map_err(|e| format!("serialize: {e}"))?;
    rightkit_fs::atomic_write(&path, &json)
        .map_err(|e| format!("write {}: {e}", path.display()))?;
    Ok(if record.passed {
        InstallVerdict::Installed(record)
    } else {
        InstallVerdict::FailedVerification(record)
    })
}

/// Whether `spec` is installed on the machine with `hardware_profile`: its files are `Ready`
/// at `mode` depth and a passing request is recorded for this version on this hardware. A
/// record for another version or hardware does not count.
pub fn install_verdict(
    models_root: &Path,
    spec: &ModelSpec,
    hardware_profile: &str,
    mode: VerifyMode,
) -> Result<InstallVerdict, String> {
    let status = status_at(models_root, spec, mode);
    if status.state != EntryState::Ready {
        return Ok(InstallVerdict::NotReady(status));
    }
    let record = read_verification(models_root, spec.id)?
        .filter(|r| r.model_version == spec.version && r.hardware_profile == hardware_profile);
    Ok(match record {
        Some(r) if r.passed => InstallVerdict::Installed(r),
        Some(r) => InstallVerdict::FailedVerification(r),
        None => InstallVerdict::AwaitingVerification(status),
    })
}
