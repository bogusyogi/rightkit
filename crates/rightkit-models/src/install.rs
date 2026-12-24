//! Install / upgrade: disk preflight, resumable verified downloads into a
//! persistent staging dir (`<root>/.incoming/<id>.staging/<key>`), archive extraction, then the
//! suite `manifest.json` written into staging and one atomic swap onto the suite entry
//! `<root>/<id>`. Installing another revision *is* the upgrade and replaces the entry (the suite
//! layout keeps one revision per model).
//!
//! - **Pause vs cancel.** `InstallOptions::pause` stops at the next chunk and
//!   keeps staging (finished files and `.part`s) with a `paused.json` marker;
//!   installing the same revision again resumes (HTTP `Range` when the server
//!   proves continuity with a strong ETag, otherwise a clean restart of that
//!   file). `InstallOptions::cancel` stops and discards the staging.
//! - **Preflight credit.** Files already staged, already present in the
//!   same-key revision (hard-linked into staging, no copy), or already at
//!   their shared-runtime location with matching pins need no space; `.part`
//!   files are credited by their length.
//! - **Adoption.** [`Store::adopt`] records an existing install (verified
//!   against the pins) without downloading. [`Store::adopt_then_install`]
//!   adopts whatever verifies and downloads only the rest, in one swap.

use crate::archive;
use crate::disk;
use crate::download::{download_resumable_with_identity, DownloadRequest};
use crate::error::{Error, ErrorCode, Result};
use crate::hash::sha256_file;
use crate::http::ModelHttp;
use crate::ids::ModelId;
use crate::platform::Platform;
use crate::spec::{safe_rel_path, Extract, FileSpec, ModelSpec, RevisionSpec};
use crate::store::{
    is_link, manifest_for, remove_orphan_temps, remove_tree, write_atomic, AliasStatus, FileRecord,
    PausedInstall, State, Store, VerifyMode,
};
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// Bytes that need no new disk space: staged/installed files whose pins
    /// already match, plus resumable `.part` lengths. Sent before `Preflight`.
    PreflightCredit {
        credited_bytes: u64,
    },
    Preflight {
        needed_bytes: u64,
        free_bytes: Option<u64>,
    },
    /// A paused install picked up again.
    Resumed {
        key: String,
        staged_bytes: u64,
    },
    FileStart {
        path: String,
        index: usize,
        total_files: usize,
    },
    Progress {
        path: String,
        file_done: u64,
        file_total: u64,
        overall_done: u64,
        overall_total: u64,
    },
    FileVerified {
        path: String,
        sha256: String,
    },
    Extracted {
        path: String,
    },
    /// [`Store::adopt_with`]: an existing file was placed (hard link when
    /// `linked`, else a copy) and verified against its pins.
    Adopted {
        path: String,
        linked: bool,
    },
    AlreadyInstalled {
        key: String,
    },
    Activated {
        key: String,
        previous: Option<String>,
    },
    /// The previously installed revision `key` was replaced (one revision per model).
    Pruned {
        key: String,
    },
    /// The install stopped on `pause`; staging is kept.
    Paused {
        key: String,
        staged_bytes: u64,
    },
    /// Legacy flat alias maintenance (only when an alias root is configured).
    LegacyAlias {
        status: AliasStatus,
        path: Option<PathBuf>,
        target: Option<PathBuf>,
        message: Option<String>,
    },
}

#[derive(Clone)]
pub struct InstallOptions {
    /// `None` = newest.
    pub revision: Option<String>,
    /// `None` = any quantization.
    pub quant: Option<String>,
    pub platform: Platform,
    /// `Authorization` header value for gated hosts.
    pub authorization: Option<String>,
    /// When set, `authorization` is sent only to URLs whose host equals this one (case-insensitive,
    /// brackets and trailing dot ignored), so a mirror fallback never receives the token. `None`
    /// sends it on every URL of the install, as before.
    pub authorization_host: Option<String>,
    /// Stable immutable identity for rotating signed download URLs. Only used
    /// with SHA-256-pinned files; path & digest also bind resume metadata.
    pub resume_identity: Option<String>,
    /// Maximum download redirects. Zero keeps scoped capabilities on their origin.
    pub max_download_redirects: u32,
    /// Set to `true` from another thread to cancel: the install stops with
    /// `Cancelled` and its staging (including `.part` files) is discarded.
    pub cancel: Arc<AtomicBool>,
    /// Set to `true` from another thread to pause: the install stops with
    /// `Paused`, keeps staging and `.part` files, and records a
    /// [`PausedInstall`] marker. Installing the same revision again resumes.
    /// `cancel` wins when both are set.
    pub pause: Arc<AtomicBool>,
    /// Ignored since 0.7.0: the suite layout keeps one revision per model, so an install of
    /// another revision replaces the installed one. Kept so existing callers compile.
    pub keep_revisions: usize,
    /// Test/override hook for the free-space probe.
    pub free_bytes_override: Option<u64>,
    /// Trusted-catalog mode: refuse any file without a pinned sha256 and byte
    /// size (and, for archive members, pinned installed-payload hash/size).
    pub require_pinned: bool,
    /// How long to wait for another process holding the model lock.
    pub lock_wait: Duration,
    /// Test hook: simulate the process dying right after the named durable
    /// step of a same-key swap (no cleanup runs, exactly like a kill).
    #[doc(hidden)]
    pub crash_after: Option<CrashPoint>,
}

/// Durable steps of replacing an existing entry directory.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashPoint {
    /// Previous entry moved to the aside path, replacement not yet renamed in.
    AfterAside,
    /// Replacement (manifest included) renamed in, aside copy not yet deleted.
    AfterSwap,
    /// Same point as `AfterSwap` since 0.7.0 (the manifest is written before the swap).
    AfterState,
}

impl Default for InstallOptions {
    fn default() -> Self {
        Self {
            revision: None,
            quant: None,
            platform: Platform::current(),
            authorization: None,
            authorization_host: None,
            resume_identity: None,
            max_download_redirects: 10,
            cancel: Arc::new(AtomicBool::new(false)),
            pause: Arc::new(AtomicBool::new(false)),
            keep_revisions: 1,
            free_bytes_override: None,
            require_pinned: false,
            lock_wait: Duration::ZERO,
            crash_after: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallOutcome {
    pub key: String,
    pub dir: PathBuf,
    pub already_installed: bool,
    pub previous: Option<String>,
}

/// Where an existing install keeps a manifest file's payload (adoption).
type ExistingFn<'a> = dyn Fn(&FileSpec) -> Option<PathBuf> + 'a;

/// sha256 of files hashed during one locked operation, so preflight credit
/// and the fetch pass never hash the same multi-GB file twice.
#[derive(Default)]
struct HashCache(HashMap<PathBuf, String>);

impl HashCache {
    fn sha(&mut self, p: &Path) -> Result<String> {
        if let Some(h) = self.0.get(p) {
            return Ok(h.clone());
        }
        let h = sha256_file(p).map_err(|e| Error::new(ErrorCode::Io, e))?;
        self.0.insert(p.to_path_buf(), h.clone());
        Ok(h)
    }
    fn forget(&mut self, p: &Path) {
        self.0.remove(p);
    }
}

/// Size first (cheap), then the cached hash. At least one pin is required.
fn pins_match(path: &Path, bytes: Option<u64>, sha: Option<&str>, cache: &mut HashCache) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || bytes.is_some_and(|b| b != meta.len()) {
        return false;
    }
    if bytes.is_none() && sha.is_none() {
        return false;
    }
    sha.is_none_or(|s| cache.sha(path).is_ok_and(|h| h.eq_ignore_ascii_case(s)))
}

/// Pins of the payload as it sits on disk after install.
fn final_pins(f: &FileSpec) -> (Option<u64>, Option<&str>) {
    match f.extract {
        Some(Extract::Member(_)) => (f.installed_bytes, f.installed_sha256.as_deref()),
        _ => (f.bytes, f.sha256.as_deref()),
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Store {
    /// Revision + platform files for `opts`, validated.
    fn select_files<'a>(
        &self,
        spec: &'a ModelSpec,
        opts: &'a InstallOptions,
        require_pinned: bool,
    ) -> Result<(&'a RevisionSpec, Vec<&'a FileSpec>)> {
        let rev = spec
            .select(opts.revision.as_deref(), opts.quant.as_deref())
            .ok_or_else(|| {
                Error::new(
                    ErrorCode::NotFound,
                    format!("{}: no matching revision/quant", spec.id),
                )
            })?;
        let files: Vec<&FileSpec> = rev.files_for(&opts.platform).collect();
        if files.is_empty() {
            return Err(Error::new(
                ErrorCode::NoFiles,
                format!("{} {}: no files for this platform", spec.id, rev.key()),
            ));
        }
        for f in &files {
            if safe_rel_path(&f.path).is_none() {
                return Err(Error::new(
                    ErrorCode::InvalidSpec,
                    format!("unsafe file path {:?}", f.path),
                ));
            }
            if f.shared.is_none() && f.path.split('/').next() == Some("manifest.json") {
                return Err(Error::new(
                    ErrorCode::InvalidSpec,
                    format!(
                        "{}: {:?} is the store's own entry record name",
                        spec.id, f.path
                    ),
                ));
            }
            let archive_pinned = f.sha256.is_some() && f.bytes.is_some();
            let member_pinned = !matches!(f.extract, Some(Extract::Member(_)))
                || (f.installed_sha256.is_some() && f.installed_bytes.is_some());
            if let Some(kind) = &f.shared {
                self.shared_path(kind, &f.path)?;
                if matches!(f.extract, Some(Extract::TarGz)) {
                    return Err(Error::new(
                        ErrorCode::InvalidSpec,
                        format!(
                            "{}: shared file {:?} cannot be a TarGz tree",
                            spec.id, f.path
                        ),
                    ));
                }
                if !archive_pinned || !member_pinned {
                    return Err(Error::new(
                        ErrorCode::InvalidSpec,
                        format!(
                            "{}: shared file {:?} is not hash- and size-pinned",
                            spec.id, f.path
                        ),
                    ));
                }
            }
            if require_pinned && (!archive_pinned || !member_pinned) {
                return Err(Error::new(
                    ErrorCode::InvalidSpec,
                    format!(
                        "{}: file {:?} is not hash- and size-pinned",
                        spec.id, f.path
                    ),
                ));
            }
        }
        Ok((rev, files))
    }

    pub fn install(
        &self,
        spec: &ModelSpec,
        opts: &InstallOptions,
        sink: impl FnMut(Event),
    ) -> Result<InstallOutcome> {
        self.install_inner(spec, opts, None, sink)
    }

    /// Partial adoption: one locked install that first adopts every existing
    /// file whose pins match (hard link into staging, falling back to a
    /// copy), then downloads only the missing or mismatching ones, then does
    /// the one atomic swap + activation of [`Store::install`].
    ///
    /// - `existing` maps a manifest file to where its installed payload lives
    ///   today (`Extract::Member`: the extracted member). Returning `None`, a
    ///   missing path, or a file that fails its size/sha256 pins means
    ///   "download it"; a mismatching file is never linked or copied.
    /// - Fails closed like [`Store::adopt`]: every file must be hash- and
    ///   size-pinned (`require_pinned` is forced), and the revision is
    ///   recorded only after every file is verified. Adopted files wait in the
    ///   ordinary resumable staging dir, so a crash or pause at any point
    ///   leaves nothing recorded; the next call re-verifies and resumes.
    /// - Preflight counts only bytes still needed: hard-linked files need no
    ///   space, copies count their installed size, downloads their artifact.
    /// - `TarGz` trees are always downloaded (they have no per-file pins).
    ///
    /// Emits [`Event::Adopted`] per adopted file before the download events.
    pub fn adopt_then_install(
        &self,
        spec: &ModelSpec,
        opts: &InstallOptions,
        existing: impl Fn(&FileSpec) -> Option<PathBuf>,
        sink: impl FnMut(Event),
    ) -> Result<InstallOutcome> {
        let mut pinned = opts.clone();
        pinned.require_pinned = true;
        self.install_inner(spec, &pinned, Some(&existing), sink)
    }

    fn install_inner(
        &self,
        spec: &ModelSpec,
        opts: &InstallOptions,
        existing: Option<&ExistingFn>,
        mut sink: impl FnMut(Event),
    ) -> Result<InstallOutcome> {
        let (rev, files) = self.select_files(spec, opts, opts.require_pinned)?;
        let key = rev.checked_key()?.as_str().to_string();
        let id = ModelId::parse(&spec.id)?.as_str().to_string();
        let id = id.as_str();
        let _lock = self.acquire(id, opts.lock_wait)?;
        self.reject_links(id)?;
        // What a killed run left in any revision's staging, before space is counted.
        remove_orphan_temps(&self.staging_root(id)?, None, true)?;
        let mut state = self.state(id)?;
        state.id = id.to_string();

        if let Some(out) = self.reactivate_if_installed(&mut state, &key, opts, &mut sink)? {
            return Ok(out);
        }

        let staging = self.staging_dir(id, &key)?;
        let marker = staging.join(".dl").join("paused.json");
        if let Some(p) = fs::read(&marker)
            .ok()
            .and_then(|b| serde_json::from_slice::<PausedInstall>(&b).ok())
        {
            let _ = fs::remove_file(&marker);
            sink(Event::Resumed {
                key: key.clone(),
                staged_bytes: p.staged_bytes,
            });
        }
        fs::create_dir_all(staging.join(".dl")).map_err(|e| Error::io(staging.display(), e))?;
        let mut cache = HashCache::default();
        self.seed_from_installed(id, &key, &files, &staging, &mut cache);
        // Partial adoption: link verified existing files into staging now;
        // files that cannot be hard-linked are copied after preflight.
        let mut to_copy: Vec<(&FileSpec, PathBuf)> = Vec::new();
        if let Some(existing) = existing {
            for f in &files {
                let (fb, fsha) = final_pins(f);
                let shared_ready = f.shared.as_ref().is_some_and(|k| {
                    self.shared_path(k, &f.path)
                        .is_ok_and(|p| pins_match(&p, fb, fsha, &mut cache))
                });
                if shared_ready {
                    continue;
                }
                if let Some(src) = adoptable(f, &staging, existing, &mut cache) {
                    let dest = stage_dest(&staging, f);
                    match try_hard_link(&src, &dest) {
                        Ok(true) => {
                            if let Ok(h) = cache.sha(&src) {
                                cache.0.insert(dest, h);
                            }
                            sink(Event::Adopted {
                                path: f.path.clone(),
                                linked: true,
                            });
                        }
                        _ => to_copy.push((f, src)),
                    }
                }
            }
        }

        // Disk preflight: the most this run holds at once, and never less than
        // what stays + 10% headroom. A pending copy needs its installed size,
        // not its download.
        // (`adoptable` cleared their `.part`/archive, so preflight counted
        // the full download + unpack for each.)
        let (mut needed, credited, required) =
            self.preflight(&files, &to_copy, &staging, &mut cache);
        for (f, _) in &to_copy {
            let counted = f.bytes.unwrap_or(0) + f.installed_bytes.unwrap_or(0);
            needed = needed.saturating_sub(counted) + final_pins(f).0.unwrap_or(0);
        }
        let free = opts
            .free_bytes_override
            .or_else(|| disk::free_bytes(&self.root));
        sink(Event::PreflightCredit {
            credited_bytes: credited,
        });
        sink(Event::Preflight {
            needed_bytes: needed,
            free_bytes: free,
        });
        if let Some(free) = free {
            if (free as f64) < required {
                return Err(Error::new(
                    ErrorCode::DiskSpace,
                    format!(
                        "{id}: need ~{:.1} GB free, {:.1} GB available",
                        required / 1e9,
                        free as f64 / 1e9
                    ),
                ));
            }
        }

        let cancel = || opts.cancel.load(Ordering::Relaxed);
        let stop = || cancel() || opts.pause.load(Ordering::Relaxed);
        for (f, src) in to_copy {
            if stop() {
                return Err(self.interrupted(rev, &key, &staging, cancel(), &mut sink));
            }
            let dest = stage_dest(&staging, f);
            let (bytes, sha) = final_pins(f);
            let _ = fs::remove_file(&dest);
            // Best effort: a failed or mismatching copy is simply downloaded.
            if link_or_copy(&src, &dest).is_ok() {
                cache.forget(&dest);
                if pins_match(&dest, bytes, sha, &mut cache) {
                    sink(Event::Adopted {
                        path: f.path.clone(),
                        linked: false,
                    });
                } else {
                    let _ = fs::remove_file(&dest);
                    cache.forget(&dest);
                }
            }
        }
        let client = self.download_client(opts.max_download_redirects);
        let overall_total: u64 = files.iter().filter_map(|f| f.bytes).sum();
        let mut overall_base = 0u64;
        let mut records: Vec<FileRecord> = Vec::new();
        for (index, f) in files.iter().enumerate() {
            if stop() {
                return Err(self.interrupted(rev, &key, &staging, cancel(), &mut sink));
            }
            sink(Event::FileStart {
                path: f.path.clone(),
                index,
                total_files: files.len(),
            });
            let fetched = self.fetch_file(
                &client,
                f,
                &staging,
                opts,
                &stop,
                &mut cache,
                &mut |done, total| {
                    sink(Event::Progress {
                        path: f.path.clone(),
                        file_done: done,
                        file_total: total,
                        overall_done: overall_base + done,
                        overall_total,
                    });
                },
            );
            let recs = match fetched {
                Ok(r) => r,
                Err(e) if e.code == ErrorCode::Cancelled || stop() => {
                    return Err(self.interrupted(rev, &key, &staging, cancel(), &mut sink));
                }
                Err(e) => return Err(e),
            };
            for r in &recs {
                sink(Event::FileVerified {
                    path: r.path.clone(),
                    sha256: r.sha256.clone(),
                });
            }
            records.extend(recs);
            overall_base += f.bytes.unwrap_or(0);
        }
        self.place_shared(&files, &staging, &mut cache)?;
        self.commit_staged(&mut state, rev, &key, &staging, records, opts, &mut sink)
    }

    /// Verify an existing install (e.g. a pre-store flat directory) against
    /// the manifest pins and record it as installed, without downloading.
    /// `existing` maps each manifest file to where its installed payload lives
    /// today (`Extract::Member` files: the extracted member). Each file is
    /// hard-linked (same volume) or copied into a private
    /// `.incoming/<id>.adopt/<key>` tree, verified there (size + sha256), and the tree is swapped in and
    /// activated exactly like a download. Fails closed: every platform file
    /// must be supplied (shared-runtime files may instead already sit at their
    /// shared location) and pinned, `TarGz` trees cannot be adopted, and any
    /// mismatch aborts with nothing recorded.
    pub fn adopt(
        &self,
        spec: &ModelSpec,
        opts: &InstallOptions,
        existing: impl Fn(&FileSpec) -> Option<PathBuf>,
    ) -> Result<InstallOutcome> {
        self.adopt_with(spec, opts, existing, |_| {})
    }

    /// [`Store::adopt`] with progress events.
    pub fn adopt_with(
        &self,
        spec: &ModelSpec,
        opts: &InstallOptions,
        existing: impl Fn(&FileSpec) -> Option<PathBuf>,
        mut sink: impl FnMut(Event),
    ) -> Result<InstallOutcome> {
        let (rev, files) = self.select_files(spec, opts, true)?;
        if let Some(f) = files
            .iter()
            .find(|f| matches!(f.extract, Some(Extract::TarGz)))
        {
            return Err(Error::new(
                ErrorCode::InvalidSpec,
                format!(
                    "{}: {:?} is an unpacked archive tree with no per-file pins; it cannot be adopted",
                    spec.id, f.path
                ),
            ));
        }
        let key = rev.checked_key()?.as_str().to_string();
        let id = ModelId::parse(&spec.id)?.as_str().to_string();
        let id = id.as_str();
        let _lock = self.acquire(id, opts.lock_wait)?;
        self.reject_links(id)?;
        remove_orphan_temps(&self.staging_root(id)?, None, true)?;
        let mut state = self.state(id)?;
        state.id = id.to_string();

        if let Some(out) = self.reactivate_if_installed(&mut state, &key, opts, &mut sink)? {
            return Ok(out);
        }

        let work = self.adopt_root(id)?.join(&key);
        remove_tree(&work)?;
        fs::create_dir_all(&work).map_err(|e| Error::io(work.display(), e))?;
        let mut cache = HashCache::default();
        let assembled = (|| -> Result<Vec<FileRecord>> {
            let mut records = Vec::new();
            for f in &files {
                let (bytes, sha) = final_pins(f);
                if let Some(kind) = &f.shared {
                    let at = self.shared_path(kind, &f.path)?;
                    if pins_match(&at, bytes, sha, &mut cache) {
                        records.push(record(&at, &f.path, Some(kind), &mut cache)?);
                        continue;
                    }
                }
                let src = existing(f).ok_or_else(|| {
                    Error::new(
                        ErrorCode::NotFound,
                        format!("adopt {id}: no existing file for {:?}", f.path),
                    )
                })?;
                let dest = stage_dest(&work, f);
                let linked = link_or_copy(&src, &dest)?;
                let len = fs::metadata(&dest)
                    .map_err(|e| Error::io(dest.display(), e))?
                    .len();
                if bytes.is_some_and(|b| b != len) {
                    return Err(Error::new(
                        ErrorCode::SizeMismatch,
                        format!(
                            "adopt {id}: {} is {len} bytes, pinned {}",
                            src.display(),
                            bytes.unwrap_or(0)
                        ),
                    ));
                }
                if !pins_match(&dest, bytes, sha, &mut cache) {
                    return Err(Error::new(
                        ErrorCode::HashMismatch,
                        format!("adopt {id}: {} fails its sha256 pin", src.display()),
                    ));
                }
                records.push(record(&dest, &f.path, f.shared.as_deref(), &mut cache)?);
                sink(Event::Adopted {
                    path: f.path.clone(),
                    linked,
                });
            }
            self.place_shared(&files, &work, &mut cache)?;
            Ok(records)
        })();
        let adopt_root = self.adopt_root(id)?;
        let records = match assembled {
            Ok(r) => r,
            Err(e) => {
                let _ = remove_tree(&work);
                let _ = fs::remove_dir(&adopt_root);
                self.tidy_incoming(id);
                return Err(e);
            }
        };
        // A failure from here on leaves the adoption tree for the next lock holder's
        // recovery to discard; nothing is installed until the swap.
        let out = self.commit_staged(&mut state, rev, &key, &work, records, opts, &mut sink)?;
        let _ = fs::remove_dir(&adopt_root);
        self.tidy_incoming(id);
        Ok(out)
    }

    /// Adopt a model directory already laid out flat on disk: every manifest file sits at
    /// `<dir>/<FileSpec::path>` (the layout apps used before the store existed, or one staged
    /// and installed by hand). A convenience over [`Store::adopt`] with the `existing` mapping
    /// fixed to that layout.
    ///
    /// Nothing is trusted from the directory: each file is linked or copied into a private
    /// `.incoming/<id>.adopt/<key>` tree and verified there against the pinned size and sha256 (all files
    /// must be pinned; `require_pinned` is forced), and the revision is recorded only after
    /// every file verifies. The flat directory is left untouched. A missing file is
    /// `NotFound`, a symlink or non-regular file in the directory is refused (`InvalidSpec`),
    /// a wrong size is `SizeMismatch` and a wrong hash `HashMismatch`; on any failure nothing
    /// is recorded. `Extract::Member` files are the extracted member at `<dir>/<path>`;
    /// `Extract::TarGz` trees cannot be adopted (as with [`Store::adopt`]). A shared-runtime
    /// file already in place at its shared location need not exist in `dir`.
    pub fn adopt_flat_dir(
        &self,
        spec: &ModelSpec,
        opts: &InstallOptions,
        dir: &Path,
    ) -> Result<InstallOutcome> {
        self.adopt_flat_dir_with(spec, opts, dir, |_| {})
    }

    /// [`Store::adopt_flat_dir`] with progress events ([`Event::Adopted`] per file).
    pub fn adopt_flat_dir_with(
        &self,
        spec: &ModelSpec,
        opts: &InstallOptions,
        dir: &Path,
        sink: impl FnMut(Event),
    ) -> Result<InstallOutcome> {
        let meta = fs::symlink_metadata(dir).map_err(|e| Error::io(dir.display(), e))?;
        if !meta.is_dir() {
            return Err(Error::new(
                ErrorCode::InvalidSpec,
                format!("{} is not a directory", dir.display()),
            ));
        }
        let (_, files) = self.select_files(spec, opts, true)?;
        for f in &files {
            let Some(rel) = safe_rel_path(&f.path) else {
                continue;
            };
            let at = dir.join(&rel);
            let Ok(meta) = fs::symlink_metadata(&at) else {
                continue; // reported as NotFound by `adopt_with`
            };
            if !meta.is_file() {
                return Err(Error::new(
                    ErrorCode::InvalidSpec,
                    format!(
                        "adopt {}: {} is not a regular file (symlinks are refused)",
                        spec.id,
                        at.display()
                    ),
                ));
            }
        }
        self.adopt_with(
            spec,
            opts,
            |f| {
                safe_rel_path(&f.path)
                    .map(|rel| dir.join(rel))
                    .filter(|at| at.is_file())
            },
            sink,
        )
    }

    /// Already installed and intact: nothing to do.
    fn reactivate_if_installed(
        &self,
        state: &mut State,
        key: &str,
        _opts: &InstallOptions,
        sink: &mut impl FnMut(Event),
    ) -> Result<Option<InstallOutcome>> {
        let id = state.id.clone();
        if !(state.active.as_deref() == Some(key) && self.verify(&id, key, VerifyMode::Full)) {
            return Ok(None);
        }
        sink(Event::AlreadyInstalled { key: key.into() });
        sink(Event::Activated {
            key: key.into(),
            previous: None,
        });
        self.alias_event(state, sink);
        Ok(Some(InstallOutcome {
            dir: self.model_dir(&id)?,
            key: key.into(),
            already_installed: true,
            previous: None,
        }))
    }

    /// Stop on pause (keep staging + marker) or cancel (discard staging).
    fn interrupted(
        &self,
        rev: &RevisionSpec,
        key: &str,
        staging: &Path,
        cancelled: bool,
        sink: &mut impl FnMut(Event),
    ) -> Error {
        if cancelled {
            return match remove_tree(staging) {
                Ok(()) => Error::new(
                    ErrorCode::Cancelled,
                    "install cancelled; staged files discarded",
                ),
                Err(e) => Error::new(
                    ErrorCode::Cancelled,
                    format!("install cancelled; discarding staging failed: {e}"),
                ),
            };
        }
        let staged_bytes = tree_bytes(staging);
        let marker = PausedInstall {
            key: key.into(),
            revision: rev.revision.clone(),
            quant: rev.quant.clone(),
            staged_bytes,
            paused_at_unix: unix_now(),
        };
        let written = serde_json::to_vec_pretty(&marker)
            .map_err(|e| Error::io("serialize pause marker", e))
            .and_then(|b| write_atomic(&staging.join(".dl").join("paused.json"), &b));
        sink(Event::Paused {
            key: key.into(),
            staged_bytes,
        });
        match written {
            Ok(()) => Error::new(
                ErrorCode::Paused,
                "install paused; staged files kept for resume",
            ),
            Err(e) => Error::new(
                ErrorCode::Paused,
                format!("install paused; marker not written: {e}"),
            ),
        }
    }

    /// Hard-link files of the installed entry (a repair, or an upgrade that keeps some files)
    /// whose pins still match into staging, so they are neither downloaded nor
    /// counted against free space. Best effort: anything not linked is fetched.
    fn seed_from_installed(
        &self,
        id: &str,
        key: &str,
        files: &[&FileSpec],
        staging: &Path,
        cache: &mut HashCache,
    ) {
        let _ = key;
        let Ok(dir) = self.model_dir(id) else {
            return;
        };
        if !dir.is_dir() || crate::legacy_layout::is_legacy(&dir) {
            return;
        }
        for f in files {
            if f.shared.is_some() || matches!(f.extract, Some(Extract::TarGz)) {
                continue;
            }
            let Some(rel) = safe_rel_path(&f.path) else {
                continue;
            };
            let (src, dest) = (dir.join(&rel), staging.join(&rel));
            let (bytes, sha) = final_pins(f);
            if dest.exists() || is_link(&src) || !pins_match(&src, bytes, sha, cache) {
                continue;
            }
            if let Some(parent) = dest.parent() {
                if fs::create_dir_all(parent).is_err() {
                    continue;
                }
            }
            if fs::hard_link(&src, &dest).is_ok() {
                if let Ok(h) = cache.sha(&src) {
                    cache.0.insert(dest, h);
                }
            }
        }
    }

    /// (still needed, credited, must be free) bytes for the remaining work.
    ///
    /// The last follows the order of the run: the copies first, then one file at a time. A
    /// download is on disk twice until it commits (the `.part` and the atomic temp beside its
    /// destination), and an archive stays while it is unpacked.
    fn preflight(
        &self,
        files: &[&FileSpec],
        copies: &[(&FileSpec, PathBuf)],
        staging: &Path,
        cache: &mut HashCache,
    ) -> (u64, u64, f64) {
        let (mut needed, mut credited) = (0u64, 0u64);
        // Signed: a finished archive or `.part` gives its space back.
        let mut stays: i128 = copies
            .iter()
            .map(|(f, _)| i128::from(final_pins(f).0.unwrap_or(0)))
            .sum();
        let mut peak = stays;
        for f in files {
            let download = f.bytes.unwrap_or(0);
            let installed = f.installed_bytes.unwrap_or(0);
            let total = download + installed;
            let (fb, fs_) = final_pins(f);
            let shared_ready = f.shared.as_ref().is_some_and(|k| {
                self.shared_path(k, &f.path)
                    .is_ok_and(|p| pins_match(&p, fb, fs_, cache))
            });
            let dest = stage_dest(staging, f);
            let staged_ready = match f.extract {
                Some(Extract::TarGz) => dest.is_dir(),
                _ => pins_match(&dest, fb, fs_, cache),
            };
            if shared_ready || staged_ready {
                credited += total;
                continue;
            }
            let part = fs::metadata(partial_path(staging, f))
                .map(|m| m.len())
                .unwrap_or(0)
                .min(download);
            let archive_ready = f.extract.is_some()
                && pins_match(
                    &archive_path(staging, f),
                    f.bytes,
                    f.sha256.as_deref(),
                    cache,
                );
            let (need, credit) = if archive_ready {
                (installed, download)
            } else {
                (total - part, part)
            };
            needed += need;
            credited += credit;
            if copies.iter().any(|(c, _)| std::ptr::eq(*c, *f)) {
                continue;
            }
            let (download, installed, part) = (
                i128::from(download),
                i128::from(installed),
                i128::from(part),
            );
            let (at_once, kept) = if f.extract.is_none() {
                (download - part + download, download - part)
            } else if archive_ready {
                (installed, installed - download)
            } else {
                (download - part + download.max(installed), installed - part)
            };
            peak = peak.max(stays + at_once);
            stays += kept;
        }
        let required = (peak as f64).max(stays as f64 * 1.1);
        (needed, credited, required)
    }

    /// Move staged shared-runtime files to their shared location without ever
    /// clobbering an existing file: identical bytes are accepted, different
    /// bytes are a `Conflict` (staging is kept).
    fn place_shared(
        &self,
        files: &[&FileSpec],
        staging: &Path,
        cache: &mut HashCache,
    ) -> Result<()> {
        for f in files {
            let Some(kind) = &f.shared else { continue };
            let staged = stage_dest(staging, f);
            if !staged.is_file() {
                continue; // already in place (verified when recorded)
            }
            let (bytes, sha) = final_pins(f);
            let dst = self.shared_path(kind, &f.path)?;
            place_no_clobber(&staged, &dst, bytes, sha, cache)?;
        }
        let _ = remove_tree(&staging.join(".shared"));
        Ok(())
    }

    /// The suite's runtime-family leases (`<suite>/runtime/model-use/`, and the legacy suite root's
    /// when this is the suite's own store), held while an existing entry is replaced. `Busy`
    /// ("in use") while a running app holds one: a lease names a runtime family, not a model id,
    /// so, as the store's GC does, the replace waits for all of them.
    ///
    /// Only a store whose parent folder already has a lease folder is asked: that is the suite
    /// store, whose runtimes take leases. A store elsewhere (an app's own model folder) has no
    /// leases to honour, gets none created beside it, and is protected by the swap itself
    /// ([`in_use_or_io`]).
    fn lease_for_replace(&self, id: &str) -> Result<Option<crate::suite::lease::ModelLease>> {
        let suite_root = self.root.parent().unwrap_or(&self.root);
        let leases = suite_root.join("runtime").join("model-use");
        if !leases.is_dir() {
            return Ok(None);
        }
        match crate::suite::lease::try_acquire_for_gc(suite_root, &self.app) {
            Ok(Some(guard)) => Ok(Some(guard)),
            Ok(None) => Err(Error::new(
                ErrorCode::Busy,
                format!(
                    "{id} is in use: a running app holds a model loaded (a lease under {}), so the \
                     installed copy cannot be replaced now; close that app or unload the model and \
                     install again",
                    leases.display()
                ),
            )),
            Err(e) => Err(Error::new(ErrorCode::Io, e)),
        }
    }

    /// Write the suite manifest into `staging`, then swap it onto the entry `<root>/<id>`. The
    /// previous entry is never deleted before its replacement is in place: it is renamed to the
    /// suite's aside path, the new tree renamed in, anything the app kept in the old entry that
    /// the store does not own carried over, and only then the aside dropped.
    /// `Store::recover` (run under every lock acquisition) puts the aside back if a crash
    /// interrupted the swap.
    #[allow(clippy::too_many_arguments)]
    fn commit_staged(
        &self,
        state: &mut State,
        _rev: &RevisionSpec,
        key: &str,
        staging: &Path,
        records: Vec<FileRecord>,
        opts: &InstallOptions,
        sink: &mut impl FnMut(Event),
    ) -> Result<InstallOutcome> {
        let id = state.id.clone();
        let _ = fs::remove_dir_all(staging.join(".dl"));
        let _ = remove_tree(&staging.join(".shared"));
        crate::suite::manifest::write_manifest(staging, &manifest_for(&id, key, &records))
            .map_err(|e| Error::new(ErrorCode::Io, e))?;
        let dest = self.model_dir(&id)?;
        let crash = |p: CrashPoint| -> Result<()> {
            if opts.crash_after == Some(p) {
                return Err(Error::new(ErrorCode::Io, format!("injected crash {p:?}")));
            }
            Ok(())
        };
        let io = |e: String| Error::new(ErrorCode::Io, e);
        let aside = self.aside_dir(&id)?;
        let had_previous = fs::symlink_metadata(&dest).is_ok();
        // A running app may have the live entry loaded: replacing it then must not rename files
        // out from under the runtime. In the suite store, take every runtime-family lease for
        // the whole swap and refuse while any is held; in every store, a failed move of the live
        // entry because its files are open is "in use" too.
        let _in_use_guard = if had_previous {
            self.lease_for_replace(&id)?
        } else {
            None
        };
        if had_previous {
            // An earlier install may have carried a killed download's temp into the entry;
            // `carry_own_files` would take it for the app's own.
            let owned: Vec<String> = state
                .revisions
                .values()
                .flat_map(|revision| &revision.files)
                .chain(&records)
                .map(|record| record.path.clone())
                .collect();
            remove_orphan_temps(&dest, Some(&owned), true)?;
            crate::suite::archive::drop_aside(&aside).map_err(io)?;
            // Windows refuses to move a folder while a program has a file in it open: that is a
            // model in use, reported as such, with the installed entry exactly as it was.
            fs::rename(&dest, &aside).map_err(|e| in_use_or_io(&id, &dest, e))?;
            crash(CrashPoint::AfterAside)?;
        }
        if let Err(e) = fs::rename(staging, &dest) {
            if had_previous {
                let _ = fs::rename(&aside, &dest);
            }
            return Err(Error::io(format!("activate {}", dest.display()), e));
        }
        crash(CrashPoint::AfterSwap)?;
        crash(CrashPoint::AfterState)?;
        if had_previous {
            crate::suite::archive::carry_own_files(&aside, &dest, None).map_err(io)?;
            crate::suite::archive::drop_aside(&aside).map_err(io)?;
        }
        self.tidy_incoming(&id);
        let previous = state.active.clone().filter(|a| a != key);
        *state = self.state(&id)?;
        sink(Event::Activated {
            key: key.to_string(),
            previous: previous.clone(),
        });
        if let Some(p) = &previous {
            sink(Event::Pruned { key: p.clone() });
        }
        self.alias_event(state, sink);
        Ok(InstallOutcome {
            dir: dest,
            key: key.to_string(),
            already_installed: false,
            previous,
        })
    }

    fn alias_event(&self, state: &State, sink: &mut impl FnMut(Event)) {
        let a = self.sync_alias_locked(&state.id, state);
        if a.status != AliasStatus::Disabled {
            sink(Event::LegacyAlias {
                status: a.status,
                path: a.path,
                target: a.target,
                message: a.message,
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fetch_file(
        &self,
        client: &ModelHttp,
        f: &FileSpec,
        staging: &Path,
        opts: &InstallOptions,
        stop: &dyn Fn() -> bool,
        cache: &mut HashCache,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<Vec<FileRecord>> {
        let shared = f.shared.as_deref();
        if let Some(kind) = shared {
            let at = self.shared_path(kind, &f.path)?;
            let (bytes, sha) = final_pins(f);
            if pins_match(&at, bytes, sha, cache) {
                return Ok(vec![record(&at, &f.path, shared, cache)?]);
            }
        }
        let dest = stage_dest(staging, f);
        // Ordered mirrors, after the store's URL rewrite; identical rewritten URLs collapse.
        let mut urls: Vec<String> = Vec::new();
        for candidate in f.urls() {
            let candidate = self.download_url(&candidate);
            if !urls.contains(&candidate) {
                urls.push(candidate);
            }
        }
        let download = |dest_path: &Path,
                        part: &Path,
                        progress: &mut dyn FnMut(u64, u64),
                        cache: &mut HashCache|
         -> Result<String> {
            let identity = opts
                .resume_identity
                .as_ref()
                .zip(f.sha256.as_ref())
                .map(|(identity, sha)| format!("{identity}:{}:{sha}", f.path));
            let mut failures: Vec<String> = Vec::new();
            for (index, url) in urls.iter().enumerate() {
                if index > 0 && stop() {
                    return Err(Error::new(ErrorCode::Cancelled, "download cancelled"));
                }
                let attempt = download_resumable_with_identity(
                    client,
                    DownloadRequest {
                        url,
                        part_path: part,
                        dest_path,
                        expected_sha256: f.sha256.as_deref(),
                        authorization: opts.authorization.as_deref().filter(|_| {
                            authorization_host_matches(url, opts.authorization_host.as_deref())
                        }),
                        cancelled: stop,
                    },
                    identity.as_deref(),
                    &mut *progress,
                );
                let outcome = attempt.and_then(|res| {
                    cache.forget(dest_path);
                    let len = fs::metadata(dest_path).map(|m| m.len()).unwrap_or(0);
                    if f.bytes.is_some_and(|b| b != len) {
                        let _ = fs::remove_file(dest_path);
                        return Err(Error::new(
                            ErrorCode::SizeMismatch,
                            format!("{}: expected {} bytes, got {len}", f.path, f.bytes.unwrap()),
                        ));
                    }
                    Ok(res)
                });
                match outcome {
                    Ok(res) => {
                        cache.0.insert(dest_path.to_path_buf(), res.sha256.clone());
                        return Ok(res.sha256);
                    }
                    // One URL: report its error exactly as before mirrors existed.
                    Err(error) if urls.len() == 1 => return Err(error),
                    // This mirror failed; the next one is held to the same pins.
                    Err(error)
                        if matches!(
                            error.code,
                            ErrorCode::Download | ErrorCode::HashMismatch | ErrorCode::SizeMismatch
                        ) =>
                    {
                        let _ = fs::remove_file(dest_path);
                        failures.push(format!(
                            "mirror {}/{} {}: {}",
                            index + 1,
                            urls.len(),
                            redact_url(url),
                            error.message
                        ));
                    }
                    // Cancel, pause, disk and I/O failures are not the mirror's fault.
                    Err(error) => return Err(error),
                }
            }
            Err(Error::new(
                ErrorCode::AllMirrorsFailed,
                format!(
                    "{}: all {} mirrors failed: {}",
                    f.path,
                    urls.len(),
                    failures.join("; ")
                ),
            ))
        };

        match &f.extract {
            None => {
                if !pins_match(&dest, f.bytes, f.sha256.as_deref(), cache) {
                    download(&dest, &partial_path(staging, f), progress, cache)?;
                }
                Ok(vec![record(&dest, &f.path, shared, cache)?])
            }
            Some(Extract::Member(member)) => {
                if pins_match(
                    &dest,
                    f.installed_bytes,
                    f.installed_sha256.as_deref(),
                    cache,
                ) {
                    return Ok(vec![record(&dest, &f.path, shared, cache)?]);
                }
                let archive_path = archive_path(staging, f);
                if !pins_match(&archive_path, f.bytes, f.sha256.as_deref(), cache) {
                    download(&archive_path, &partial_path(staging, f), progress, cache)?;
                }
                archive::extract_member(&archive_path, member, &dest)?;
                cache.forget(&dest);
                if !pins_match(
                    &dest,
                    f.installed_bytes,
                    f.installed_sha256.as_deref(),
                    cache,
                ) {
                    let _ = fs::remove_file(&dest);
                    return Err(Error::new(
                        ErrorCode::HashMismatch,
                        format!("{}: extracted {member} fails its pins", f.path),
                    ));
                }
                let _ = fs::remove_file(&archive_path);
                Ok(vec![record(&dest, &f.path, shared, cache)?])
            }
            Some(Extract::TarGz) => {
                if !dest.is_dir() {
                    let archive_path = archive_path(staging, f);
                    if !pins_match(&archive_path, f.bytes, f.sha256.as_deref(), cache) {
                        download(&archive_path, &partial_path(staging, f), progress, cache)?;
                    }
                    let tmp = dest.with_extension("unpacking");
                    let _ = fs::remove_dir_all(&tmp);
                    archive::unpack_wrapped(&archive_path, &tmp)?;
                    fs::rename(&tmp, &dest).map_err(|e| Error::io(dest.display(), e))?;
                    let _ = fs::remove_file(&archive_path);
                }
                let mut out = Vec::new();
                walk(&dest, &dest, &mut out)?;
                out.into_iter()
                    .map(|(abs, rel)| record(&abs, &format!("{}/{rel}", f.path), None, cache))
                    .collect()
            }
        }
    }
}

/// `scheme://host[:port]/path` of a download URL: userinfo, query and fragment dropped, since a
/// signed or tokenised mirror URL must not land in an error message.
fn redact_url(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("", url));
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let rest = rest.rsplit_once('@').map_or(rest, |(_, host)| host);
    if scheme.is_empty() {
        rest.to_string()
    } else {
        format!("{scheme}://{rest}")
    }
}

fn record(
    path: &Path,
    rel: &str,
    shared: Option<&str>,
    cache: &mut HashCache,
) -> Result<FileRecord> {
    let sha256 = cache.sha(path)?;
    let bytes = fs::metadata(path)
        .map_err(|e| Error::io(path.display(), e))?
        .len();
    Ok(FileRecord {
        path: rel.to_string(),
        bytes,
        sha256,
        shared: shared.map(String::from),
    })
}

/// Where `f`'s installed payload sits in a staging (or adoption) tree:
/// `<staging>/<path>`, or `<staging>/.shared/<kind>/<path>` for shared files.
fn stage_dest(staging: &Path, f: &FileSpec) -> PathBuf {
    let rel = safe_rel_path(&f.path).unwrap_or_default();
    match &f.shared {
        Some(kind) => staging.join(".shared").join(kind).join(rel),
        None => staging.join(rel),
    }
}

fn archive_path(staging: &Path, f: &FileSpec) -> PathBuf {
    let name: String = f
        .path
        .chars()
        .map(|c| if c == '/' { '_' } else { c })
        .collect();
    match &f.shared {
        Some(kind) => staging.join(".dl").join("shared").join(kind).join(name),
        None => staging.join(".dl").join(name),
    }
}

/// `.part` location for the artifact of `f` (matches `download_resumable`'s
/// dest + ".part" convention).
fn partial_path(staging: &Path, f: &FileSpec) -> PathBuf {
    let dest = match f.extract {
        None => stage_dest(staging, f),
        Some(_) => archive_path(staging, f),
    };
    crate::download::part_path_for(&dest)
}

/// Partial adoption candidate: the existing file for `f` when it is a
/// regular file matching `f`'s final size + sha256 pins and the staged copy
/// does not already verify. A stale staged file (or `.part`) is cleared so the
/// verified source replaces it.
fn adoptable(
    f: &FileSpec,
    staging: &Path,
    existing: &ExistingFn,
    cache: &mut HashCache,
) -> Option<PathBuf> {
    if matches!(f.extract, Some(Extract::TarGz)) {
        return None;
    }
    let (bytes, sha) = final_pins(f);
    let (bytes, sha) = (bytes?, sha?);
    let dest = stage_dest(staging, f);
    if pins_match(&dest, Some(bytes), Some(sha), cache) {
        return None;
    }
    let src = fs::canonicalize(existing(f)?).ok()?;
    if !src.is_file() || !pins_match(&src, Some(bytes), Some(sha), cache) {
        return None;
    }
    let _ = fs::remove_file(&dest);
    cache.forget(&dest);
    crate::download::discard_partial(&partial_path(staging, f));
    if f.extract.is_some() {
        let _ = fs::remove_file(archive_path(staging, f));
    }
    Some(src)
}

/// Hard-link `src` to `dest` (creating parents); `Ok(false)` when the volume
/// does not allow it.
fn try_hard_link(src: &Path, dest: &Path) -> Result<bool> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io(parent.display(), e))?;
    }
    Ok(fs::hard_link(src, dest).is_ok())
}

/// Place `src` at `dest` (which must not exist): hard link when the volume
/// allows it, else a copy written beside `dest` and renamed in. Returns
/// whether a hard link was made.
fn link_or_copy(src: &Path, dest: &Path) -> Result<bool> {
    let src = fs::canonicalize(src).map_err(|e| {
        Error::new(
            ErrorCode::NotFound,
            format!("existing file {}: {e}", src.display()),
        )
    })?;
    if !src.is_file() {
        return Err(Error::new(
            ErrorCode::NotFound,
            format!("existing path {} is not a file", src.display()),
        ));
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io(parent.display(), e))?;
    }
    if fs::hard_link(&src, dest).is_ok() {
        return Ok(true);
    }
    let tmp = crate::download::part_path_for(dest);
    let copied = (|| -> std::io::Result<()> {
        fs::copy(&src, &tmp)?;
        // Opened for writing: Windows refuses to flush a read-only handle.
        fs::OpenOptions::new().write(true).open(&tmp)?.sync_all()?;
        fs::rename(&tmp, dest)
    })();
    if let Err(e) = copied {
        let _ = fs::remove_file(&tmp);
        return Err(Error::io(format!("copy {}", src.display()), e));
    }
    Ok(false)
}

/// Put verified `src` at `dst` without replacing anything already there.
fn place_no_clobber(
    src: &Path,
    dst: &Path,
    bytes: Option<u64>,
    sha: Option<&str>,
    cache: &mut HashCache,
) -> Result<()> {
    let existing_ok = |cache: &mut HashCache| -> Result<()> {
        if is_link(dst) {
            return Err(Error::new(
                ErrorCode::Io,
                format!("refusing to follow symlink at {}", dst.display()),
            ));
        }
        if pins_match(dst, bytes, sha, cache) {
            let _ = fs::remove_file(src);
            Ok(())
        } else {
            Err(Error::new(
                ErrorCode::Conflict,
                format!(
                    "shared runtime file {} exists with different bytes; not overwritten",
                    dst.display()
                ),
            ))
        }
    };
    if fs::symlink_metadata(dst).is_ok() {
        return existing_ok(cache);
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io(parent.display(), e))?;
    }
    match fs::hard_link(src, dst) {
        Ok(()) => {
            let _ = fs::remove_file(src);
            return Ok(());
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return existing_ok(cache),
        Err(_) => {}
    }
    // Different volume (or no hard links): copy beside the target, then link
    // or rename it in.
    let name = dst
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dst.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
    let copied = (|| -> std::io::Result<()> {
        fs::copy(src, &tmp)?;
        fs::File::open(&tmp)?.sync_all()
    })();
    if let Err(e) = copied {
        let _ = fs::remove_file(&tmp);
        return Err(Error::io(format!("copy to {}", dst.display()), e));
    }
    if !pins_match(&tmp, bytes, sha, cache) {
        let _ = fs::remove_file(&tmp);
        return Err(Error::new(
            ErrorCode::HashMismatch,
            format!("copy to {} fails its pins", dst.display()),
        ));
    }
    let placed = match fs::hard_link(&tmp, dst) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = fs::remove_file(&tmp);
            return existing_ok(cache);
        }
        Err(_) => fs::rename(&tmp, dst),
    };
    let _ = fs::remove_file(&tmp);
    placed.map_err(|e| Error::io(format!("place {}", dst.display()), e))?;
    let _ = fs::remove_file(src);
    Ok(())
}

/// Bytes of every file under `dir` (staged files and `.part`s).
fn tree_bytes(dir: &Path) -> u64 {
    let mut out = Vec::new();
    if walk(dir, dir, &mut out).is_err() {
        return 0;
    }
    out.iter()
        .filter(|(_, rel)| !rel.ends_with("paused.json") && !rel.ends_with(".meta"))
        .filter_map(|(abs, _)| fs::metadata(abs).ok().map(|m| m.len()))
        .sum()
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<(PathBuf, String)>) -> Result<()> {
    for entry in fs::read_dir(dir).map_err(|e| Error::io(dir.display(), e))? {
        let p = entry.map_err(|e| Error::io(dir.display(), e))?.path();
        if p.is_dir() {
            walk(root, &p, out)?;
        } else if p.is_file() {
            let rel = p
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push((p.clone(), rel));
        }
    }
    Ok(())
}

/// Whether `authorization` may be sent to `url`: always when no host is pinned, otherwise only
/// when the URL's host is that host.
fn authorization_host_matches(url: &str, pinned: Option<&str>) -> bool {
    let Some(pinned) = pinned else {
        return true;
    };
    let pinned = pinned.trim_matches(['[', ']']).trim_end_matches('.');
    crate::http::url_host_port(url).is_some_and(|(host, _)| host.eq_ignore_ascii_case(pinned))
}

/// The error for a failed move of the live entry `dest` out of the way: `Busy` ("in use") when the
/// system refused because a program has its files open (Windows: access denied, sharing or lock
/// violation), else the I/O error.
fn in_use_or_io(id: &str, dest: &Path, err: std::io::Error) -> Error {
    // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION.
    let open_elsewhere = cfg!(windows) && matches!(err.raw_os_error(), Some(5 | 32 | 33));
    if open_elsewhere {
        Error::new(
            ErrorCode::Busy,
            format!(
                "{id} is in use: a running program has files of the installed copy open ({}), so \
                 it cannot be replaced now; close that program or unload the model and install \
                 again ({err})",
                dest.display()
            ),
        )
    } else {
        Error::io(format!("move aside {}", dest.display()), err)
    }
}
