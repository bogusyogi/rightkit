//! Portable project bundle: `bundle.export` and `bundle.import` move a project between
//! machines as a self-describing folder (no archive). Everything but the types a host fills in
//! needs the `bundle` feature.
//!
//! ```text
//! <bundle>/bundle.json        manifest (the host's `kind`, schema_version 2; 1 still imports)
//! <bundle>/project/...        the project's durable state, laid out as in the project folder
//! <bundle>/project/media/...  collected source files (`media: "collected"` only)
//! <bundle>/project/imports/generated-source-*.json  generated-source journal records
//! <bundle>/assets/...         fonts, LUTs and generated-source bound files, by absolute path
//! ```
//!
//! Durable state is everything in the project folder except regenerable, delivered, or
//! render-bound evidence: `.cache/`, `renders/`, `exports/` and `qa/` (and the project lock)
//! are left out. Source
//! media is handled on its own: `collected` copies each registered file into
//! `project/media/<id>.<ext>` and rewrites `project/project.json` so every record is an owned
//! copy; `referenced` copies nothing, rewrites every record to an in-place reference at its
//! original absolute path, and lists each file under `external` with its size and BLAKE3.
//! Every source is reverified against its registered BLAKE3 before it is bundled.
//!
//! Settings that name a font or LUT file by absolute path (any string value in settings.json
//! that is an absolute path to an existing `.ttf .otf .ttc .woff .woff2 .cube .3dl` file) have
//! that file copied to `assets/<blake3 prefix>-<name>`. The bundle keeps settings.json as
//! written and records `{member, original}` under `settings_assets`; import rewrites each
//! such value to the asset's new absolute path inside the imported project. A named file that
//! does not exist is listed under `external` (`kind: "asset"`) with `status: "missing"` and no
//! size or BLAKE3 (there were no bytes to hash), and the setting is left alone. The export
//! result lists those entries under `missing_assets` with `reason: "missing"`.
//!
//! Generated sources (`project/imports/generated-source-<job>.json`, a generation shot manifest
//! bound to its source file) are listed under `generated_sources`, sorted by job id. A bound
//! source that is present is copied to `assets/<blake3 prefix>-<name>` and its binding is
//! `{member, original, bytes, blake3, sha256}`; import rewrites the record's
//! `source_binding_path` to the imported copy and verifies it by SHA-256. A bound source that is
//! absent at export is `{external: true, original}` and an `external` entry with
//! `kind: "generated_source", status: "missing"`. On import, `missing_generated_sources` lists
//! those whose file is absent here, and `unverified_generated_sources` lists those present here
//! whose SHA-256 differs from the one the record was bound to. A bundle of schema 1 has no
//! `generated_sources` and imports as before.
//!
//! The manifest carries no timestamps and lists members sorted by path, so exporting an
//! unchanged project twice gives byte-identical `bundle.json`.
//!
//! A bundle being imported is untrusted. `bundle.import` refuses a manifest of another kind or
//! schema version, any member path that is not a plain relative path under `project/` or
//! `assets/`, members that are symbolic links, members export never writes, two members that
//! would be written to one file, source records that do not match the bundle's media mode, and
//! more or larger files than [`BundleLimits`] allows. It verifies size and BLAKE3 of every
//! member before the destination is created, so a tampered bundle writes nothing; a failure
//! while writing removes what was written. The destination must not exist or be empty. A file
//! the manifest names by a network path is never opened, because looking at it would hand the
//! person's sign-in to that server; it is reported as not checked. A bundle that would put such
//! a path into the imported project's source records, settings or generated-source records is
//! refused, and no staged file is ever replaced by a later member. The report lists
//! `missing_media`: referenced sources whose original file is absent or no longer hashes to its
//! BLAKE3 on this machine. Settings assets are copied into the bundle in both media modes
//! (verified as members). An `external` asset entry exists only for a file that was absent at
//! export and so records no size or BLAKE3; if an entry does carry them, import checks them.
//! `missing_assets` lists external assets that are absent or differ from the recorded
//! size/BLAKE3; `unverified_assets` lists those that are present but were not checked.
//!
//! Progress events are `{event: "bundle.progress", stage: verify|write, completed, total}`.

#[cfg(feature = "bundle")]
mod export;
#[cfg(feature = "bundle")]
mod import;
#[cfg(any(test, feature = "bundle"))]
mod rules;
#[cfg(feature = "bundle")]
mod staging;

use crate::error::ProjectError;

/// Serve method names handled here.
pub const METHODS: &[&str] = &["bundle.export", "bundle.import"];

/// What the app supplies: its names and its limits.
pub struct BundleHost<'a> {
    /// The manifest `kind` this app writes and reads.
    pub kind: &'a str,
    pub engine_version: &'a str,
    /// Name prefix of the private folder a bundle is staged in, beside its destination.
    pub staging_prefix: &'a str,
    pub limits: BundleLimits,
}

/// The most a bundle may hold. Export refuses what import would refuse.
#[derive(Debug, Clone, Copy)]
pub struct BundleLimits {
    /// Size of `bundle.json`.
    pub manifest_bytes: u64,
    /// Size of each JSON member that is read whole: project, timeline, settings and
    /// generated-source records.
    pub document_bytes: u64,
    /// Number of members, and of external entries.
    pub members: usize,
    /// Sum of all member sizes.
    pub total_bytes: u64,
}

#[derive(Debug)]
pub struct BundleError {
    pub code: String,
    pub message: String,
}

impl BundleError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
        }
    }

    pub fn bad(message: impl Into<String>) -> Self {
        Self::new("bad_input", message)
    }
}

impl std::fmt::Display for BundleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BundleError {}

impl From<ProjectError> for BundleError {
    fn from(error: ProjectError) -> Self {
        Self::new(error.code(), error.to_string())
    }
}

#[cfg(feature = "bundle")]
impl From<rightkit_media_gen_client::Error> for BundleError {
    fn from(error: rightkit_media_gen_client::Error) -> Self {
        use rightkit_media_gen_client::Error;
        let code = match &error {
            Error::BadOutput { command, .. } if command.contains("manifest") => "bad_input",
            Error::BadOutput { .. } => "import_failed",
            _ => "genright_error",
        };
        Self::new(code, error.to_string())
    }
}

#[cfg(feature = "bundle")]
const MANIFEST: &str = "bundle.json";

#[cfg(feature = "bundle")]
fn io(context: impl Into<String>, e: std::io::Error) -> BundleError {
    BundleError::new("io_error", format!("{}: {e}", context.into()))
}

#[cfg(feature = "bundle")]
fn write_bytes(path: &std::path::Path, bytes: &[u8]) -> Result<(), BundleError> {
    use std::io::Write;
    rightkit_fs::atomic_write_with(
        path,
        rightkit_fs::AtomicOptions {
            create_parents: true,
            ..Default::default()
        },
        |file| file.write_all(bytes),
    )
    .map_err(|e| ProjectError::io(format!("writing {}", path.display()), e.into()))?;
    Ok(())
}

/// Serve entry: `Some(result)` when `method` belongs to this module. Progress events
/// (`{"event":"bundle.progress",..}`) go to `progress`.
#[cfg(feature = "bundle")]
pub fn handle_method(
    host: &BundleHost<'_>,
    method: &str,
    params: &serde_json::Value,
    dry_run: bool,
    progress: &mut dyn FnMut(&serde_json::Value),
) -> Option<Result<serde_json::Value, BundleError>> {
    METHODS
        .contains(&method)
        .then(|| dispatch(host, method, params, dry_run, progress))
}

#[cfg(feature = "bundle")]
fn dispatch(
    host: &BundleHost<'_>,
    method: &str,
    params: &serde_json::Value,
    dry_run: bool,
    progress: &mut dyn FnMut(&serde_json::Value),
) -> Result<serde_json::Value, BundleError> {
    use std::path::PathBuf;

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct P {
        dir: Option<PathBuf>,
        out: Option<PathBuf>,
        media: Option<String>,
        bundle: Option<PathBuf>,
        dry_run: Option<bool>,
    }
    let p: P = serde_json::from_value(if params.is_null() {
        serde_json::json!({})
    } else {
        params.clone()
    })
    .map_err(|e| BundleError::bad(format!("invalid params: {e}")))?;
    let dry_run = dry_run || p.dry_run.unwrap_or(false);
    let dir = p
        .dir
        .ok_or_else(|| BundleError::bad("missing param: dir"))?;
    match method {
        "bundle.export" => {
            let out = p
                .out
                .ok_or_else(|| BundleError::bad("missing param: out"))?;
            export::export(
                host,
                &dir,
                &out,
                p.media.as_deref().unwrap_or("collected"),
                dry_run,
                progress,
            )
        }
        "bundle.import" => {
            let bundle = p
                .bundle
                .ok_or_else(|| BundleError::bad("missing param: bundle"))?;
            import::import(host, &bundle, &dir, dry_run, progress)
        }
        other => Err(BundleError::bad(format!("unknown method {other}"))),
    }
}
