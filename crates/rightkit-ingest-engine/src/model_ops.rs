//! Shared model-store operations. The shell is the window; downloads, repair,
//! install and uninstall run here, in the engine. Progress leaves as engine
//! events, which the shell re-emits unchanged as `model-store://progress`.
//!
//! The app holds no speech model: speech runs only in HeardRight. The store carries the
//! OCR model alone (Windows PP-OCRv6 fallback; nothing on macOS).

use crate::model_report::{collect_status, ensure_targets, models_root};
use rightkit_ingest_protocol::{EngineError, EngineEvent, ModelProgressEvent, ModelStoreStatusDto};
use rightkit_models::http::http_client;
use rightkit_models::suite::catalog::ModelSpec;
use rightkit_models::suite::paths as store_paths;
use rightkit_models::suite::refs;
use rightkit_models::suite::store::{ensure_ready, prune_unref_entries, EnsureOptions, Progress};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, TryLockError};

/// Where progress and error events go. The engine passes a sink that writes the
/// event frame to stdout on the calling thread, so every event of a request is
/// on the wire before the request's own response.
pub type EventSink<'a> = &'a dyn Fn(EngineEvent);

/// Single-flight across every download in this process.
static DOWNLOAD_IN_FLIGHT: Mutex<()> = Mutex::new(());

fn fail(message: impl Into<String>) -> EngineError {
    EngineError::new("model_store", message)
}

fn single_flight() -> Result<MutexGuard<'static, ()>, EngineError> {
    match DOWNLOAD_IN_FLIGHT.try_lock() {
        Ok(guard) => Ok(guard),
        // The guard protects no data, so a panicked earlier holder leaves nothing to repair.
        Err(TryLockError::Poisoned(poisoned)) => Ok(poisoned.into_inner()),
        Err(TryLockError::WouldBlock) => Err(fail(crate::text().engine.model_download_running)),
    }
}

fn emit_progress(events: EventSink<'_>, model_id: &str, progress: &Progress) {
    let (phase, file, received, total) = match progress {
        Progress::Verify => ("verify", None, 0, 0),
        Progress::Download {
            file,
            received,
            total,
        } => ("download", Some(file.clone()), *received, *total),
        Progress::Install => ("install", None, 0, 0),
        Progress::Done => ("done", None, 0, 0),
    };
    events(EngineEvent::ModelStoreProgress(ModelProgressEvent {
        model_id: model_id.to_string(),
        phase: phase.to_string(),
        file,
        received,
        total,
    }));
}

fn emit_error(events: EventSink<'_>, model_id: &str) {
    events(EngineEvent::ModelStoreError {
        model_id: model_id.to_string(),
    });
}

/// Seed dir for OCR metadata. Only tiny dict/config files live in the app
/// runtime; ONNX weights are always downloaded into shared model store.
fn bundled_seed_dir(resource_dir: &str) -> Option<PathBuf> {
    let dir = Path::new(resource_dir).join("runtime").join("ocr-metadata");
    dir.is_dir().then_some(dir)
}

fn run_ensure(events: EventSink<'_>, resource_dir: &str, spec: &ModelSpec) -> Result<(), String> {
    let client = http_client();
    let id = spec.id.to_string();
    let seed = bundled_seed_dir(resource_dir);
    ensure_ready(
        &client,
        &models_root(),
        spec,
        &EnsureOptions {
            seed_dir: seed.as_deref(),
            authorization: None,
            app_id: rightkit_ingest_protocol::host::host().licence.app_key,
        },
        |progress| emit_progress(events, &id, &progress),
    )
    .map(|_| ())
    .inspect_err(|_| emit_error(events, &id))
}

/// Download/repair one model (or every catalog model when `model_id` is
/// `None`) into the shared store. Single-flight: a second call while a
/// download runs fails fast.
pub fn ensure(
    events: EventSink<'_>,
    resource_dir: &str,
    model_id: Option<&str>,
) -> Result<ModelStoreStatusDto, EngineError> {
    let targets = ensure_targets(model_id).map_err(fail)?;
    if !targets.iter().all(|s| s.can_download()) {
        let missing: Vec<&str> = targets
            .iter()
            .filter(|s| !s.can_download())
            .map(|s| s.label)
            .collect();
        return Err(fail(
            crate::text()
                .engine
                .model_not_offered
                .replace("{models}", &missing.join(", ")),
        ));
    }
    let _single_flight = single_flight()?;
    for spec in &targets {
        // Already-ready specs skip cleanly inside ensure_ready.
        run_ensure(events, resource_dir, spec).map_err(fail)?;
    }
    Ok(collect_status(false))
}

/// Uninstall hook: drop this app's ref file and delete models no remaining
/// app references. Returns the removed model ids.
pub fn unregister() -> Result<Vec<String>, EngineError> {
    let root = models_root();
    let _orphaned = refs::unregister(
        &store_paths::model_refs_dir_at(&root),
        rightkit_ingest_protocol::host::host().licence.app_key,
    )
    .map_err(fail)?;
    prune_unref_entries(&root, &[]).map_err(fail)
}
