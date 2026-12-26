//! The frontend <-> Rust contract. Wire types are owned by `rightkit-ingest-protocol`
//! (single source of truth across the Tauri shell and the resident engine sidecar);
//! this module re-exports them so the rest of the shell keeps its `use
//! crate::contract::*` ergonomics. `app_data_root` also now lives in
//! `rightkit-ingest-protocol` (re-exported below) — it is the one canonical chain
//! shared by the shell, the engine sidecar, and the OCR runtime.
//! The remaining helper functions (sensitive-data guards, path accessors) stay here because
//! they are Tauri-runtime specific — the engine binary reimplements the env-var-driven
//! equivalents on its side.

use std::path::PathBuf;

// Re-export the wire types from rightkit-ingest-protocol. Existing shell code keeps
// `use crate::contract::*` and sees the same types. The TS mirror in
// `src/contract.ts` mirrors these names; do not rename. Foreign-type `From<…>`
// impls (Kind ← rightkit_media_fetch::detect::JobKind, HistoryRow ← HistoryRecord) live
// in `rightkit_ingest_protocol::conversions` per Rust coherence rules.
pub use rightkit_ingest_protocol::{
    AudioQuality, AuthStatus, DoctorReport, ErrorKind, HistoryRow, JobEvent, JobInfo, JobKindEvent,
    Kind, LicenseTier, MediaAction, MediaSpec, Settings, Stage, TranscriptDetail, VideoQuality,
    WhisperRuntimeStatus,
};
// `app_data_root` itself now lives in `rightkit_ingest_protocol::paths` (the single
// implementation shared by the shell, the engine sidecar, and
// the OCR runtime — see its doc comment for the five-drifting-copies
// history). Re-exported here so existing `crate::contract::app_data_root()`
// call sites throughout the shell keep compiling unchanged.
pub use rightkit_ingest_protocol::app_data_root;
// For a program that needs the data root before `startup::start`, which calls this itself.
pub use rightkit_ingest_protocol::use_real_user_folders;

// AuthStatus is the React-facing shape from the shell. The engine has its own
// `AuthStateSnapshot` (in rightkit_ingest_protocol) which is the gate-side mirror.

/// Best-effort canonicalization: resolves symlinks and normalizes `path`
/// against the nearest existing ancestor, then rejoins any trailing
/// components that don't exist yet (e.g. a not-yet-created output subfolder).
/// `path_exposes_sensitive_data` uses this on both sides of every
/// comparison so a symlink or (on Windows) a `subst`-mounted `output_dir`
/// that resolves into a sensitive directory can't slip past a raw
/// string/prefix comparison.
///
/// Walking up to the nearest existing ancestor (rather than only
/// canonicalizing when the FULL path exists) matters on Windows:
/// `std::fs::canonicalize` returns the `\\?\`-prefixed extended-length form,
/// so comparing an uncanonicalized non-existent path (e.g.
/// `<root>/auth/tokens` before `tokens/` is created) against a canonicalized
/// existing ancestor (e.g. `<root>/auth`) would spuriously fail
/// `starts_with` even though they denote the same location. Rejoining the
/// non-existent tail onto the canonicalized ancestor keeps both sides in the
/// same normalized form.
fn canonicalize_or_self(path: &std::path::Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    // Walk up until we find an ancestor that exists (or run out of
    // ancestors), canonicalize that, then rejoin the components we stripped.
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut ancestor = path;
    while let Some(parent) = ancestor.parent() {
        if let Some(name) = ancestor.file_name() {
            tail.push(name.to_os_string());
        }
        ancestor = parent;
        if let Ok(canon) = std::fs::canonicalize(ancestor) {
            let mut result = canon;
            for component in tail.iter().rev() {
                result.push(component);
            }
            return result;
        }
    }
    path.to_path_buf()
}

/// Whether a folder must not be the output or downloads folder, or be shown to the web view.
pub fn output_dir_exposes_sensitive_data(path: &std::path::Path) -> bool {
    output_dir_exposes_sensitive_data_under(path, &app_data_root())
}

fn output_dir_exposes_sensitive_data_under(path: &std::path::Path, root: &std::path::Path) -> bool {
    is_undecided(path)
        || (!is_default_library(path, root) && path_exposes_sensitive_data_under(path, root))
}

/// Whether a path cannot be judged yet: it leads through a link to nothing, or a `..` through a
/// folder that does not exist. Either could lead into the private data once the target is there.
fn is_undecided(path: &std::path::Path) -> bool {
    if std::fs::canonicalize(path).is_ok() {
        return false;
    }
    path.components()
        .any(|part| part == std::path::Component::ParentDir)
        || path.ancestors().any(|part| {
            std::fs::symlink_metadata(part).is_ok_and(|meta| meta.file_type().is_symlink())
                && std::fs::canonicalize(part).is_err()
        })
}

/// The default library folder, `<root>/transcripts`, or a folder in it. It holds what the user
/// reads, so it is no secret, although it lies inside the root. A link in its place that leads
/// elsewhere resolves to that other folder and does not count.
fn is_default_library(path: &std::path::Path, root: &std::path::Path) -> bool {
    canonicalize_or_self(path).starts_with(canonicalize_or_self(root).join("transcripts"))
}

/// Whether a path is, contains or lies inside the app's private data. The strict rule: the default
/// library folder counts too, so that nothing is written over the files the app keeps there.
pub fn path_exposes_sensitive_data(path: &std::path::Path) -> bool {
    path_exposes_sensitive_data_under(path, &app_data_root())
}

/// Same check as [`path_exposes_sensitive_data`], with the data root
/// injected as a parameter instead of read live via `app_data_root()`. Exists
/// so tests can point the "sensitive" directories at a throwaway temp root
/// without touching the process-wide pinned data root.
fn path_exposes_sensitive_data_under(path: &std::path::Path, root: &std::path::Path) -> bool {
    if is_undecided(path) {
        return true;
    }
    let sensitive = [
        root.to_path_buf(),
        root.join("auth"),
        root.join("runtime"),
        root.join("models"),
    ];
    // Canonicalize both the candidate `path` and each sensitive directory
    // before comparing. Three-arm logic per comparison, all needed:
    //   - `path == dir`          — the candidate IS the sensitive dir exactly.
    //   - `path.starts_with(dir)` — the candidate is nested inside it (e.g.
    //                                picking `<root>/auth/tokens` as output).
    //   - `dir.starts_with(path)` — the candidate is an ANCESTOR of it (e.g.
    //                                picking `<root>` itself, or a symlink
    //                                target one level up from `auth/`, as
    //                                output — would let extraction write
    //                                artifacts alongside/over sensitive data).
    // Without canonicalizing first, a symlink (or Windows `subst`/junction)
    // whose raw path string doesn't textually match `root`/`auth`/`runtime`/
    // `models` but resolves onto one of them would pass all three checks
    // undetected.
    let candidate = canonicalize_or_self(path);
    sensitive.iter().any(|dir| {
        let dir = canonicalize_or_self(dir);
        candidate == dir || candidate.starts_with(&dir) || dir.starts_with(&candidate)
    })
}

pub fn existing_path(path: PathBuf) -> Option<String> {
    path.exists().then(|| path.to_string_lossy().to_string())
}

/// Where a data folder holds the user's work, as `(folders, files)`: the folder whose entries are
/// the saved transcripts and the files of the engine's job queue. `root` is a data root or a copy
/// of one. A private tester entry point compares their change times to tell whether a session made
/// new work; a library folder chosen outside the data root is not covered.
pub fn work_paths(root: &std::path::Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    (
        vec![root.join("transcripts")],
        vec![root.join("jobs.sqlite"), root.join("jobs.sqlite-wal")],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_work_paths_name_the_default_library_and_the_queue_files() {
        let root = std::path::Path::new("data");
        let (folders, files) = work_paths(root);
        let library = rightkit_ingest_protocol::default_settings(root, None).output_dir;
        assert_eq!(folders, [PathBuf::from(library)]);
        assert_eq!(
            files,
            [root.join("jobs.sqlite"), root.join("jobs.sqlite-wal")]
        );
    }

    #[test]
    fn the_default_library_folder_is_allowed_and_the_private_folders_are_not() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("App");
        std::fs::create_dir_all(root.join("auth")).expect("auth folder");
        let refused = |path: &std::path::Path| output_dir_exposes_sensitive_data_under(path, &root);

        // The folder a new installation starts with, before and after it exists.
        let default =
            PathBuf::from(rightkit_ingest_protocol::default_settings(&root, None).output_dir);
        assert!(!refused(&default));
        std::fs::create_dir_all(default.join("slides")).expect("library folder");
        assert!(!refused(&default));
        assert!(!refused(&default.join("slides")));

        for private in [
            root.clone(),
            root.join("auth"),
            root.join("auth/tokens"),
            root.join("models"),
            root.join("transcripts-old"),
            default.join("../auth"),
            default.join("missing/../../auth"),
            temp.path().to_path_buf(),
        ] {
            assert!(refused(&private), "{}", private.display());
        }
        assert!(!refused(&temp.path().join("Elsewhere")));
        // The missing folder could be made later, so this is judged by neither rule.
        let detour = temp.path().join("missing/../App/auth");
        assert!(refused(&detour) && path_exposes_sensitive_data_under(&detour, &root));
        // Save As keeps the strict rule.
        assert!(path_exposes_sensitive_data_under(&default, &root));
    }

    #[cfg(unix)]
    #[test]
    fn a_library_link_to_a_folder_that_does_not_exist_yet_is_refused() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("App");
        std::fs::create_dir_all(&root).expect("root");
        std::os::unix::fs::symlink(root.join("auth"), root.join("transcripts")).expect("link");
        let outside = temp.path().join("Outside");
        std::os::unix::fs::symlink(root.join("auth"), &outside).expect("link");
        for path in [
            root.join("transcripts"),
            root.join("transcripts/slides"),
            outside,
        ] {
            assert!(output_dir_exposes_sensitive_data_under(&path, &root));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_from_the_library_folder_to_a_private_one_is_refused() {
        let temp = tempfile::tempdir().expect("temp dir");
        let root = temp.path().join("App");
        std::fs::create_dir_all(root.join("auth")).expect("auth folder");
        std::os::unix::fs::symlink(root.join("auth"), root.join("transcripts")).expect("link");
        assert!(output_dir_exposes_sensitive_data_under(
            &root.join("transcripts"),
            &root
        ));
    }
}
