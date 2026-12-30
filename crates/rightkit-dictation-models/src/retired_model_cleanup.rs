//! Reclaim of retired speech model revisions.
//!
//! This is deliberately NOT wired into the uninstaller: uninstallers frequently
//! do not run at all, and reclaiming disk as the user leaves is the least useful
//! moment to do it. Instead we reclaim on launch, but only once it is provably
//! safe: the replacement must already be verified and active, so a failure here
//! can never leave the user with no working model.
//!
//! Every delete in this module is confined to the verified app-data models directory
//! (`confined_remove`): the directory is opened one component at a time without following a
//! link, the retired directory or marker is removed relative to that handle, and a link inside a
//! tree is removed as the link itself. No path-based `remove_dir_all` or `remove_file` remains.

use crate::confined_remove::ConfinedDir;
use std::path::Path;
#[cfg(not(target_os = "macos"))]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(not(target_os = "macos"))]
const WINDOWS_TDT_MARKER: &str = "windows-tdt-retired-reclaimed-20261230";
/// Reclaim markers of earlier switches; removed once this one completes.
#[cfg(not(target_os = "macos"))]
const WINDOWS_TDT_PREVIOUS_RECLAIM_MARKERS: [&str; 3] = [
    "windows-tdt-retired-reclaimed-20261022",
    "windows-tdt-retired-reclaimed-20260722",
    "windows-tdt-legacy-reclaimed-20260720",
];
#[cfg(target_os = "macos")]
const MACOS_TDT_MARKER: &str = "macos-tdt-retired-reclaimed-20261022";

static REPLACEMENT_DOWNLOAD_REQUESTED: AtomicBool = AtomicBool::new(false);

pub fn request_replacement_download() {
    REPLACEMENT_DOWNLOAD_REQUESTED.store(true, Ordering::SeqCst);
}

/// Consumed by the Settings renderer after it is visible. Keeping the request
/// natively means a newly-created macOS hub cannot miss the navigate event
/// while its webview is still mounting.
pub fn take_replacement_download_request() -> bool {
    REPLACEMENT_DOWNLOAD_REQUESTED.swap(false, Ordering::SeqCst)
}

#[cfg(not(target_os = "macos"))]
fn windows_tdt_marker_path() -> PathBuf {
    crate::app_paths::app_data_file(WINDOWS_TDT_MARKER)
}

#[cfg(not(target_os = "macos"))]
fn retired_windows_tdt_dirs(models_root: &Path) -> Vec<(PathBuf, &'static str)> {
    crate::model_paths::RETIRED_TDT_MODELS
        .iter()
        .map(|(subdir, _)| (models_root.join(subdir), *subdir))
        .collect()
}

/// Parakeet Ultra is mandatory for any Windows install that carries a retired
/// TDT revision. A historical activation marker cannot satisfy this gate; the
/// Ultra directory and the Ultra activation marker must agree.
#[cfg(not(target_os = "macos"))]
pub fn windows_tdt_replacement_pending_for_root(models_root: &Path) -> bool {
    let retired_ready = retired_windows_tdt_dirs(models_root)
        .iter()
        .any(|(dir, subdir)| crate::model_paths::local_asr_ready(dir, subdir));
    let current = models_root.join(crate::model_paths::WINDOWS_TDT_CURRENT_SUBDIR);
    let current_activated = crate::model_paths::local_asr_ready(
        &current,
        crate::model_paths::WINDOWS_TDT_CURRENT_SUBDIR,
    ) && models_root
        .join(crate::model_paths::WINDOWS_TDT_ACTIVATED_MARKER)
        .is_file();
    retired_ready && !current_activated
}

/// macOS: a complete retired CoreML bundle under the app-data models root.
/// Ultra's own state is the shared store's activation, checked by the caller.
pub fn macos_tdt_replacement_pending_for_root(models_root: &Path) -> bool {
    crate::model_paths::local_asr_ready(
        &models_root.join(crate::model_paths::MACOS_TDT_PREVIOUS_SUBDIR),
        crate::model_paths::MACOS_TDT_PREVIOUS_SUBDIR,
    )
}

/// True when a retired TDT model (app-data or shared store) is still the model
/// in use and a verified Ultra is on offer. False while Ultra cannot be
/// downloaded (placeholder checksum, or a catalog that does not offer it), so
/// no prompt appears for a download that would fail closed.
pub fn tdt_replacement_pending() -> bool {
    if !crate::shared::ultra_downloadable() {
        return false;
    }
    if crate::shared::resolve(crate::shared::legacy_subdir()).is_some() {
        return false;
    }
    let models = crate::model_paths::install_base();
    #[cfg(not(target_os = "macos"))]
    let local = windows_tdt_replacement_pending_for_root(&models);
    #[cfg(target_os = "macos")]
    let local = macos_tdt_replacement_pending_for_root(&models);
    local || crate::shared::retired_subdir_in_store().is_some()
}

/// Roll back a transaction that was interrupted before the new activation
/// marker was durable. This runs before any engine resolution at launch, so a
/// stale `.activating` file can never select an unverified revision forever.
#[cfg(not(target_os = "macos"))]
pub fn recover_interrupted_windows_tdt_activation_for_root(models_root: &Path) -> bool {
    // An absent or refused models directory (a link in its path) has nothing to recover.
    let Ok(Some(models)) = ConfinedDir::open(models_root) else {
        return false;
    };
    if !matches!(
        models.is_regular_file(crate::model_paths::WINDOWS_TDT_ACTIVATING_MARKER),
        Ok(true)
    ) {
        return false;
    }
    let activated = matches!(
        models.is_regular_file(crate::model_paths::WINDOWS_TDT_ACTIVATED_MARKER),
        Ok(true)
    );
    let _ = models.remove_regular_file(crate::model_paths::WINDOWS_TDT_ACTIVATING_MARKER);
    if !activated {
        // A compatibility junction may point at a model used by other apps. Old private
        // activation metadata never authorizes shared deletion: a link at the name is refused
        // here, and a link inside the tree is removed as the link, never entered.
        match models.remove_dir_tree(crate::model_paths::WINDOWS_TDT_CURRENT_SUBDIR, None) {
            Ok(report) if report.retained == 0 => {}
            Ok(_) => crate::telemetry::log_message(
                "windows_tdt_activation_rollback_incomplete",
                "some entries were left in place",
            ),
            Err(reason) => {
                crate::telemetry::log_message("windows_tdt_activation_rollback_skipped", reason)
            }
        }
    }
    true
}

#[cfg(not(target_os = "macos"))]
pub fn recover_interrupted_windows_tdt_activation() -> bool {
    let models = crate::model_paths::install_base();
    let recovered = recover_interrupted_windows_tdt_activation_for_root(&models);
    if recovered {
        crate::telemetry::log_message(
            "windows_tdt_activation_recovered",
            "cleared interrupted Parakeet Ultra activation",
        );
    }
    recovered
}

/// Remove every retired Windows TDT directory under `models_root` only after
/// Ultra is complete and activated by the app-data transaction (activated
/// marker). Path-scoped; leaves the current directory untouched on every
/// failure path.
#[cfg(not(target_os = "macos"))]
pub fn reclaim_superseded_windows_tdt_for_root(models_root: &Path) -> Option<u64> {
    let current = models_root.join(crate::model_paths::WINDOWS_TDT_CURRENT_SUBDIR);
    if !crate::model_paths::local_asr_ready(
        &current,
        crate::model_paths::WINDOWS_TDT_CURRENT_SUBDIR,
    ) || !models_root
        .join(crate::model_paths::WINDOWS_TDT_ACTIVATED_MARKER)
        .is_file()
    {
        return None;
    }
    remove_retired_windows_tdt_dirs(models_root)
}

/// Deletion half of the reclaim; callers have already proven Ultra active
/// (activated marker, or the shared store's verified activation).
#[cfg(not(target_os = "macos"))]
fn remove_retired_windows_tdt_dirs(models_root: &Path) -> Option<u64> {
    let models = match ConfinedDir::open(models_root) {
        Ok(Some(models)) => models,
        Ok(None) => return None,
        Err(reason) => {
            crate::telemetry::log_message("windows_tdt_retired_reclaim_failed", reason);
            return None;
        }
    };
    let mut freed = 0u64;
    let mut removed_any = false;
    let mut failed = false;
    for (_, subdir) in retired_windows_tdt_dirs(models_root) {
        // A compatibility link at a retired name is removed as the link; its target (a shared
        // store entry) is never entered or touched here.
        match models.remove_tree_or_link(subdir, None) {
            Ok(report) => {
                freed = freed.saturating_add(report.bytes_freed);
                removed_any |= report.removed > 0;
                if report.retained > 0 {
                    failed = true;
                    crate::telemetry::log_message(
                        "windows_tdt_retired_reclaim_failed",
                        "some entries were left in place",
                    );
                }
            }
            Err(reason) => {
                failed = true;
                crate::telemetry::log_message("windows_tdt_retired_reclaim_failed", reason);
            }
        }
    }
    (!failed && removed_any).then_some(freed)
}

#[cfg(not(target_os = "macos"))]
pub fn reclaim_superseded_windows_tdt() -> Option<u64> {
    let marker = windows_tdt_marker_path();
    if marker.exists() {
        return None;
    }
    let models = crate::model_paths::install_base();
    // The shared store's activation (native load of the pinned Ultra entry
    // under the idle guard) proves Ultra just as the app-data marker does. Only a prepare that
    // verified it in THIS process counts: the persisted activation record alone never deletes.
    let result = if crate::shared::is_verified_active() {
        remove_retired_windows_tdt_dirs(&models)
    } else {
        reclaim_superseded_windows_tdt_for_root(&models)
    };
    let retired_absent = retired_windows_tdt_dirs(&models)
        .iter()
        .all(|(dir, _)| !dir.exists());
    if retired_absent {
        let marker_value = result
            .map(|freed| format!("freed {freed}\n"))
            .unwrap_or_else(|| "absent\n".to_string());
        let _ = rightkit_fs::atomic_write(&marker, marker_value.as_bytes());
        for old_marker in [
            crate::model_paths::WINDOWS_TDT_PREVIOUS_ACTIVATED_MARKER,
            crate::model_paths::WINDOWS_TDT_PREVIOUS_ACTIVATING_MARKER,
            crate::model_paths::WINDOWS_TDT_V3_STATIC_ACTIVATED_MARKER,
            crate::model_paths::WINDOWS_TDT_V3_STATIC_ACTIVATING_MARKER,
            crate::model_paths::WINDOWS_TDT_OLDER_ACTIVATED_MARKER,
            crate::model_paths::WINDOWS_TDT_OLDER_ACTIVATING_MARKER,
        ] {
            let _ = crate::confined_remove::remove_file_at(&models.join(old_marker));
        }
        for old_reclaim_marker in WINDOWS_TDT_PREVIOUS_RECLAIM_MARKERS {
            let _ = crate::confined_remove::remove_file_at(&crate::app_paths::app_data_file(
                old_reclaim_marker,
            ));
        }
        if let Some(freed) = result {
            crate::telemetry::log_message(
                "windows_tdt_retired_reclaimed",
                &format!("removed retired Windows TDT revisions ({freed} bytes)"),
            );
        }
    }
    result
}

/// macOS reclaim of the retired CoreML TDT v3 bundle under app-data. Runs only
/// after Ultra is proven (`ultra_verified`: the shared store activated it).
/// Never follows a symlink and leaves the bundle on every failure path.
pub fn reclaim_superseded_macos_tdt_for_root(
    models_root: &Path,
    ultra_verified: bool,
) -> Option<u64> {
    if !ultra_verified {
        return None;
    }
    // A link at the bundle's name is refused (never followed); a link inside it is removed as the
    // link. An absent models directory or bundle has nothing to reclaim.
    let models = match ConfinedDir::open(models_root) {
        Ok(Some(models)) => models,
        Ok(None) => return None,
        Err(reason) => {
            crate::telemetry::log_message("macos_tdt_retired_reclaim_failed", reason);
            return None;
        }
    };
    match models.remove_dir_tree(crate::model_paths::MACOS_TDT_PREVIOUS_SUBDIR, None) {
        Ok(report) if report.retained == 0 && report.removed > 0 => Some(report.bytes_freed),
        Ok(report) if report.retained > 0 => {
            crate::telemetry::log_message(
                "macos_tdt_retired_reclaim_failed",
                "some entries were left in place",
            );
            None
        }
        Ok(_) => None,
        Err("link refused") => None,
        Err(reason) => {
            crate::telemetry::log_message("macos_tdt_retired_reclaim_failed", reason);
            None
        }
    }
}

#[cfg(target_os = "macos")]
pub fn reclaim_superseded_macos_tdt() -> Option<u64> {
    let marker = crate::app_paths::app_data_file(MACOS_TDT_MARKER);
    if marker.exists() {
        return None;
    }
    // Verified in this process by `prepare`; never the persisted record alone.
    let verified = crate::shared::is_verified_active();
    let models = crate::model_paths::install_base();
    let result = reclaim_superseded_macos_tdt_for_root(&models, verified);
    // Marker only once the retired directory is verifiably gone after Ultra.
    if verified
        && !models
            .join(crate::model_paths::MACOS_TDT_PREVIOUS_SUBDIR)
            .exists()
    {
        let value = result
            .map(|freed| format!("freed {freed}\n"))
            .unwrap_or_else(|| "absent\n".to_string());
        let _ = rightkit_fs::atomic_write(&marker, value.as_bytes());
        if let Some(freed) = result {
            crate::telemetry::log_message(
                "macos_tdt_retired_reclaimed",
                &format!("removed retired CoreML TDT v3 ({freed} bytes)"),
            );
        }
    }
    result
}

/// Leftovers a retired model leaves in the app-data models folder once its directory is gone: the
/// zero-byte `<subdir>.operation.lock` and the `.<subdir>.symlink-aside` link an older install swap
/// left behind (seen on a Mac that moved to Ultra, pointing at the retired CoreML bundle). Only the
/// link itself is removed, never what it points at, and nothing is touched while the retired
/// directory still exists. Idempotent; returns how many entries it removed.
pub fn remove_retired_model_leftovers_for_root(models_root: &Path, retired: &[&str]) -> usize {
    // An absent or refused models directory (a link in its path) has nothing to remove.
    let Ok(Some(models)) = ConfinedDir::open(models_root) else {
        return 0;
    };
    let mut removed = 0;
    for subdir in retired {
        // Names are single path components checked by the pinned directory: one with a
        // separator or a `..` is refused there and never reaches a path. Unknown counts as
        // present.
        if models.exists(subdir).unwrap_or(true) {
            continue;
        }
        if models
            .remove_regular_file(&format!("{subdir}.operation.lock"))
            .unwrap_or(false)
        {
            removed += 1;
        }
        // Only a link is removed, as the link itself, never what it points at.
        if models
            .remove_link(&format!(".{subdir}.symlink-aside"))
            .unwrap_or(false)
        {
            removed += 1;
        }
    }
    removed
}

/// [`remove_retired_model_leftovers_for_root`] for this install: every retired TDT revision and
/// the retired Unified model.
pub fn remove_retired_model_leftovers() -> usize {
    let mut retired: Vec<&str> = crate::model_paths::RETIRED_TDT_MODELS
        .iter()
        .map(|(subdir, _)| *subdir)
        .collect();
    retired.push(crate::local_model_status::local_asr_subdir(
        crate::local_model_status::BACKEND_RETIRED,
    ));
    let removed =
        remove_retired_model_leftovers_for_root(&crate::model_paths::install_base(), &retired);
    if removed > 0 {
        crate::telemetry::log_message(
            "retired_model_leftovers_removed",
            &format!("entries={removed}"),
        );
    }
    removed
}

/// Platform dispatcher for the post-activation reclaim of retired TDT models.
pub fn reclaim_superseded_tdt() -> Option<u64> {
    #[cfg(not(target_os = "macos"))]
    {
        reclaim_superseded_windows_tdt()
    }
    #[cfg(target_os = "macos")]
    {
        reclaim_superseded_macos_tdt()
    }
}

/// Whether the TDT model is installed and resolvable (path selection: the settings layer keeps a
/// retired-Unified selection running until this is true). It may rest on the persisted activation
/// record; a gate that deletes uses [`tdt_installed_verified`] instead.
pub fn tdt_installed() -> bool {
    let subdir = crate::model_paths::subdir_for_backend("parakeet-tdt");
    crate::model_paths::resolve_model_dir(subdir).is_some()
}

/// [`tdt_installed`] for gates that delete or finalize: the shared copy counts only once a
/// prepare verified it in this process, never on the persisted activation record alone (the
/// record is written by an earlier launch, and the copy may have rotted since).
pub fn tdt_installed_verified() -> bool {
    let subdir = crate::model_paths::subdir_for_backend("parakeet-tdt");
    crate::model_paths::resolve_model_dir_verified(subdir).is_some()
}

/// Whether a stored selection still names the retired backend with no replacement on disk.
/// `replacement_installed` is asked only for the retired selection.
fn retired_selection_pending(
    selected: Option<&str>,
    replacement_installed: impl FnOnce() -> bool,
) -> bool {
    selected == Some(crate::local_model_status::BACKEND_RETIRED) && !replacement_installed()
}

/// True when this install is still carrying the retired Unified model as its selected backend and
/// has not yet downloaded its replacement. Drives the in-app "model replaced" notice.
pub fn unified_replacement_pending() -> bool {
    retired_selection_pending(
        crate::settings::snapshot_asr_backend_raw().as_deref(),
        tdt_installed,
    )
}

/// Whether a replacement download is owed: a retired selection or a retired TDT revision.
pub fn replacement_pending() -> bool {
    unified_replacement_pending() || tdt_replacement_pending()
}

/// The launch-time reclaim of an app at `app_version`: nothing while older installs still need the
/// shared store's legacy layout, otherwise the superseded TDT model (reported on stderr under
/// `log_prefix`) and the retired model leftovers.
pub fn reclaim_after_upgrade(app_version: &str, log_prefix: &str) {
    if crate::shared::legacy_compatibility_required(app_version) {
        return;
    }
    if let Some(freed) = reclaim_superseded_tdt() {
        eprintln!(
            "{log_prefix}: reclaimed {} MB from the superseded TDT model",
            freed / 1_048_576
        );
    }
    remove_retired_model_leftovers();
}

#[cfg(test)]
mod leftover_tests {
    use super::remove_retired_model_leftovers_for_root;

    #[test]
    fn leftovers_of_a_gone_model_are_removed_and_a_present_model_is_left_alone() {
        let root = tempfile::tempdir().expect("models root");
        // macOS reaches its temp folder through a link, which the confined helpers refuse.
        let models = if cfg!(unix) {
            root.path().canonicalize().unwrap()
        } else {
            root.path().to_path_buf()
        };
        let models = models.as_path();
        let target = tempfile::tempdir().expect("link target");
        std::fs::write(models.join("gone.operation.lock"), b"").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(target.path(), models.join(".gone.symlink-aside")).unwrap();
        std::fs::create_dir(models.join("present")).unwrap();
        std::fs::write(models.join("present.operation.lock"), b"").unwrap();

        let removed = remove_retired_model_leftovers_for_root(models, &["gone", "present"]);

        assert_eq!(removed, if cfg!(unix) { 2 } else { 1 });
        assert!(!models.join("gone.operation.lock").exists());
        assert!(models
            .join(".gone.symlink-aside")
            .symlink_metadata()
            .is_err());
        assert!(target.path().is_dir(), "the link's target is never touched");
        assert!(
            models.join("present.operation.lock").exists(),
            "a present model keeps its lock"
        );
        assert_eq!(
            remove_retired_model_leftovers_for_root(models, &["gone"]),
            0,
            "idempotent"
        );
    }
}

#[cfg(test)]
mod replacement_tests {
    use super::*;

    #[test]
    fn a_retired_selection_without_the_replacement_is_owed_a_download() {
        assert!(retired_selection_pending(Some("parakeet-unified"), || {
            false
        }));
    }

    #[test]
    fn a_retired_selection_with_the_replacement_is_owed_nothing() {
        assert!(!retired_selection_pending(Some("parakeet-unified"), || {
            true
        }));
        assert!(!retired_selection_pending(Some("parakeet-tdt"), || panic!(
            "not asked"
        )));
        assert!(!retired_selection_pending(None, || panic!("not asked")));
    }

    #[test]
    fn a_retired_tdt_revision_is_owed_the_replacement() {
        let models = tempfile::tempdir().expect("models root");
        #[cfg(not(target_os = "macos"))]
        {
            assert!(!windows_tdt_replacement_pending_for_root(models.path()));
            let retired = models
                .path()
                .join(crate::model_paths::WINDOWS_TDT_OLDEST_SUBDIR);
            std::fs::create_dir(&retired).expect("retired dir");
            for file in [
                "config.json",
                "encoder-model.onnx",
                "decoder_joint-model.onnx",
                "vocab.txt",
            ] {
                std::fs::write(retired.join(file), b"x").expect("retired file");
            }
            assert!(windows_tdt_replacement_pending_for_root(models.path()));
        }
        #[cfg(target_os = "macos")]
        {
            assert!(!macos_tdt_replacement_pending_for_root(models.path()));
            let retired = models
                .path()
                .join(crate::model_paths::MACOS_TDT_PREVIOUS_SUBDIR);
            for stage in ["MelSpectrogram", "AudioEncoder", "TextDecoder", "Joint"] {
                std::fs::create_dir_all(retired.join(format!("{stage}.mlmodelc")))
                    .expect("retired stage");
            }
            for file in ["pipeline.json", "vocab.txt"] {
                std::fs::write(retired.join(file), b"x").expect("retired file");
            }
            assert!(macos_tdt_replacement_pending_for_root(models.path()));
        }
    }
}
