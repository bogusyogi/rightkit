//! Store status as the frontend sees it. The engine builds `ModelStoreStatusDto`;
//! the shell's onboarding gate reuses the per-model mapping and the
//! effective-directory lookup, so there is one definition of each.
//!
//! Store mechanics (layout, verification, leases, refs) are RightKit's
//! `rightkit_models::suite`; this module is the app's view of them. the app holds no
//! speech model (speech runs in HeardRight), so the catalog here is the OCR model only.

use rightkit_ingest_protocol::{ModelStatusDto, ModelStoreStatusDto};
use rightkit_models::suite::catalog::{self, ModelSpec};
use rightkit_models::suite::paths;
use rightkit_models::suite::store::{status_at, EntryState, ModelStatus};
use rightkit_models::suite::VerifyMode;
use std::path::PathBuf;

/// The shared models root. A test process never resolves the real store: its root is injected
/// by `rightkit_ingest_protocol::models_root_override` (the per-process temp root).
pub fn models_root() -> PathBuf {
    rightkit_ingest_protocol::models_root_override().unwrap_or_else(paths::models_root)
}

pub fn status_dto(status: &ModelStatus) -> ModelStatusDto {
    ModelStatusDto {
        id: status.id.clone(),
        label: status.label.clone(),
        version: status.version.clone(),
        state: match status.state {
            EntryState::Ready => "ready",
            EntryState::Partial => "partial",
            EntryState::Missing => "missing",
            EntryState::InProgress => "in_progress",
        }
        .to_string(),
        dir: status.dir.to_string_lossy().to_string(),
        files_ok: status.files_ok,
        files_total: status.files_total,
        needed: status.needed.clone(),
        bytes_on_disk: status.bytes_on_disk,
        size_hint_bytes: status.size_hint_bytes,
        can_download: status.can_download,
        requires_auth: status.requires_auth,
        // Gated model downloads use an ephemeral per-device grant acquired at
        // ensure time; no release bearer is required in process startup.
        download_configured: status.can_download,
        in_progress: status.in_progress,
    }
}

/// Status of every catalog model (the OCR model on Windows; none on macOS). `deep` upgrades the
/// verify pass to full SHA-256; the default is the size-check fast path. No model is an ASR
/// model, so there is no effective model directory: `effective_model_dir` is absent and
/// `effective_source` is `"none"`.
pub fn collect_status(deep: bool) -> ModelStoreStatusDto {
    let root = models_root();
    let mode = if deep {
        VerifyMode::Full
    } else {
        VerifyMode::Size
    };
    ModelStoreStatusDto {
        store_root: root.to_string_lossy().to_string(),
        effective_model_dir: None,
        effective_source: "none".to_string(),
        found_in: None,
        models: catalog::catalog()
            .iter()
            .map(|spec| status_dto(&status_at(&root, spec, mode)))
            .collect(),
    }
}

/// The models an ensure request covers: every catalog model when `model_id` is
/// `None`, else the one named. Rejects any id outside the catalog, with the
/// user-facing text.
pub fn ensure_targets(model_id: Option<&str>) -> Result<Vec<ModelSpec>, String> {
    match model_id {
        None => Ok(catalog::catalog()),
        Some(id) => catalog::catalog()
            .into_iter()
            .find(|s| s.id == id)
            .map(|spec| vec![spec])
            .ok_or_else(|| format!("unknown model id {id:?}")),
    }
}
