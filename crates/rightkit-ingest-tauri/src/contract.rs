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
/// `output_dir_exposes_sensitive_data` uses this on both sides of every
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

pub fn output_dir_exposes_sensitive_data(path: &std::path::Path) -> bool {
    output_dir_exposes_sensitive_data_under(path, &app_data_root())
}

/// Same check as [`output_dir_exposes_sensitive_data`], with the data root
/// injected as a parameter instead of read live via `app_data_root()`. Exists
/// so tests can point the "sensitive" directories at a throwaway temp root
/// without touching the process-wide pinned data root.
fn output_dir_exposes_sensitive_data_under(path: &std::path::Path, root: &std::path::Path) -> bool {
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
