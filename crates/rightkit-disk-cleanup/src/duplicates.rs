//! Explicit, bounded exact-content duplicate inspection.
//!
//! Normal scans never call this module.  Candidate selection is metadata-only;
//! bytes are opened and read only after this operation is explicitly invoked.

use crate::model::{EntryKind, FileIdentity, FileMetadata};
use crate::platform;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub const DEFAULT_MIN_DUPLICATE_BYTES: u64 = 100 * 1024;
pub const DEFAULT_MAX_FILES: usize = 100_000;
pub const DEFAULT_MAX_TOTAL_READ_BYTES: u64 = 1 << 30;
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(30);
const SAMPLE_BYTES: usize = 4096;
const READ_CHUNK_BYTES: usize = 64 * 1024;

/// Bounds for one explicit duplicate operation.  `deadline` is relative to
/// operation start, so callers cannot accidentally pass an already-expired
/// wall-clock value from another operation.
#[derive(Clone, Debug)]
pub struct DuplicateOptions {
    pub min_bytes: u64,
    pub max_files: usize,
    pub max_total_read_bytes: u64,
    pub deadline: Duration,
}

impl Default for DuplicateOptions {
    fn default() -> Self {
        Self {
            min_bytes: DEFAULT_MIN_DUPLICATE_BYTES,
            max_files: DEFAULT_MAX_FILES,
            max_total_read_bytes: DEFAULT_MAX_TOTAL_READ_BYTES,
            deadline: DEFAULT_DEADLINE,
        }
    }
}

/// Metadata returned by a pinned content handle.  Both identity and size are
/// checked before and after content reads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContentMetadata {
    pub file_id: FileIdentity,
    pub size: u64,
}

/// A content handle keeps one opened object pinned for the entire comparison.
/// `read_at` is used only for bounded sampling; `read_next` is used for the
/// complete byte-for-byte stream comparison.
pub trait ContentHandle {
    fn metadata(&self) -> Result<ContentMetadata, String>;
    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, String>;
    fn read_next(&mut self, buffer: &mut [u8]) -> Result<usize, String>;
}

/// Injectable content boundary for deterministic tests and platform adapters.
/// Implementations must refuse links/placeholders rather than hydrating them.
pub trait ContentReader {
    fn open(&self, path: &Path) -> Result<Box<dyn ContentHandle>, String>;
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DuplicateGroup {
    pub kept_path: PathBuf,
    pub extras: Vec<PathBuf>,
    pub size_bytes: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct DuplicateSkip {
    pub path: PathBuf,
    pub reason: String,
}

pub type SkippedDuplicate = DuplicateSkip;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct DuplicateReport {
    pub groups: Vec<DuplicateGroup>,
    pub skipped: Vec<DuplicateSkip>,
    pub diagnostics: Vec<String>,
    pub truncated: bool,
    pub files_considered: usize,
    pub bytes_read: u64,
}

impl DuplicateReport {
    fn skip(&mut self, path: impl Into<PathBuf>, reason: impl Into<String>) {
        self.skipped.push(DuplicateSkip {
            path: path.into(),
            reason: reason.into(),
        });
    }
}

/// Run exact duplicate inspection with the platform content adapter.
pub fn find_duplicates(paths: &[PathBuf], options: &DuplicateOptions) -> DuplicateReport {
    #[cfg(unix)]
    {
        find_duplicates_with_reader(paths, options, &UnixContentReader)
    }
    #[cfg(windows)]
    {
        find_duplicates_with_reader(paths, options, &WindowsContentReader)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let mut report = DuplicateReport::default();
        let _ = (paths, options);
        report
            .diagnostics
            .push("exact duplicate content reads are unsupported by this native adapter".into());
        report.truncated = true;
        report
    }
}

/// True for a UNC path (`\\server\share`, `//server/share`, `\\?\UNC\...`), a drive letter that is a
/// mapped network drive (Windows), or a network mount under `/Volumes` (Mac); false otherwise.
pub fn is_network_path(path: &Path) -> bool {
    if let Some(text) = path.to_str() {
        // Either slash spells the same Windows path.
        let text = text.replace('/', "\\");
        let unc = text.starts_with("\\\\");
        if unc && !text.starts_with("\\\\?\\") {
            return true;
        }
        if text.to_ascii_uppercase().starts_with("\\\\?\\UNC\\") {
            return true;
        }
    }
    is_network_volume(path)
}

#[cfg(windows)]
fn is_network_volume(path: &Path) -> bool {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Component, PathBuf, Prefix};
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::core::PCWSTR;
    const DRIVE_REMOTE: u32 = 4;
    // `Prefix` knows `\\?\` only with backslashes; it reads `//?/C:/x` as a server named `?`.
    let text: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .map(|unit| {
            if unit == u16::from(b'/') {
                u16::from(b'\\')
            } else {
                unit
            }
        })
        .collect();
    let path = PathBuf::from(std::ffi::OsString::from_wide(&text));
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    match prefix.kind() {
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) => true,
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            let root: Vec<u16> = std::ffi::OsString::from(format!("{}:\\", letter as char))
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            // SAFETY: `root` is a NUL-terminated wide string that outlives the call.
            unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_REMOTE }
        }
        _ => false,
    }
}

/// File system types a Mac mounts from a server.
#[cfg(unix)]
const NETWORK_FS_TYPES: [&str; 4] = ["smbfs", "afpfs", "nfs", "webdav"];

#[cfg(unix)]
fn is_network_volume(path: &Path) -> bool {
    let Some(text) = path.to_str() else {
        return false;
    };
    let Some(rest) = text.strip_prefix("/Volumes/") else {
        return false;
    };
    let name = rest.split('/').next().unwrap_or("");
    if name.is_empty() {
        return false;
    }
    mount_is_network(&format!("/Volumes/{name}"))
}

/// Whether `mount` lists `mount_point` as served by a network file system. The query is
/// bounded to 10 seconds; no answer counts as not a network volume.
#[cfg(unix)]
fn mount_is_network(mount_point: &str) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("rightkit-volume-query".into())
        .spawn(move || {
            let _ = tx.send(std::process::Command::new("/sbin/mount").output());
        });
    if spawned.is_err() {
        return false;
    }
    let Ok(Ok(output)) = rx.recv_timeout(Duration::from_secs(10)) else {
        return false;
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(|line| mount_line_is_network(line, mount_point))
}

/// One line of `mount`: `//user@nas/Media on /Volumes/Media (smbfs, nodev, nosuid)`.
#[cfg(unix)]
fn mount_line_is_network(line: &str, mount_point: &str) -> bool {
    let Some((_, rest)) = line.split_once(" on ") else {
        return false;
    };
    let Some((target, options)) = rest.rsplit_once(" (") else {
        return false;
    };
    if target != mount_point {
        return false;
    }
    options
        .trim_end_matches(')')
        .split(',')
        .next()
        .is_some_and(|kind| NETWORK_FS_TYPES.contains(&kind.trim()))
}

/// Whether the file system holding `path` is served from elsewhere. It asks the system about the
/// path itself, so every spelling of a mount answers alike.
#[cfg(target_os = "macos")]
fn on_remote_filesystem(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(name) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `name` is NUL-terminated and `stat` is read only after the call filled it.
    if unsafe { libc::statfs(name.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return false;
    }
    unsafe { stat.assume_init() }.f_flags & libc::MNT_LOCAL as u32 == 0
}

/// Windows reaches a share through a UNC path or a mapped letter (refused at the root) or a link
/// (never followed).
#[cfg(not(target_os = "macos"))]
fn on_remote_filesystem(_path: &Path) -> bool {
    false
}

#[cfg(not(any(windows, unix)))]
fn is_network_volume(_path: &Path) -> bool {
    false
}

/// Run duplicate inspection through an injected reader.  Candidate metadata
/// still comes from `symlink_metadata` and the native no-follow adapter.
pub fn find_duplicates_with_reader<R: ContentReader>(
    paths: &[PathBuf],
    options: &DuplicateOptions,
    reader: &R,
) -> DuplicateReport {
    find_on_local_filesystems(paths, options, reader, &on_remote_filesystem)
}

fn find_on_local_filesystems<R: ContentReader>(
    paths: &[PathBuf],
    options: &DuplicateOptions,
    reader: &R,
    is_remote: &dyn Fn(&Path) -> bool,
) -> DuplicateReport {
    let started = Instant::now();
    let mut state = OperationState {
        started,
        options,
        reader,
        is_remote,
        report: DuplicateReport::default(),
    };
    let mut candidates = Vec::new();
    let mut roots = paths.to_vec();
    roots.sort();
    roots.dedup();
    for root in roots {
        if state.expired() || candidates.len() >= options.max_files {
            state.truncated();
            break;
        }
        // A file can be a root itself, so the walk's own checks would not see its folders.
        if in_trash(&root) {
            state.report.skip(root.clone(), "Trash folder left out");
            continue;
        }
        if is_network_path(&root) || (state.is_remote)(&root) {
            state.report.skip(
                root.clone(),
                "network volume refused: duplicate scans never hash file content across the network",
            );
            continue;
        }
        collect_candidates(&mut state, &root, &mut candidates);
    }
    state.report.files_considered = candidates.len();
    candidates.sort_by(|a, b| a.path.cmp(&b.path));

    // Identity is deliberately deduplicated before any content read.  Two
    // names for one inode are hard links, not independent duplicate content.
    let mut identities = BTreeSet::new();
    candidates.retain(|candidate| {
        if !identities.insert(candidate.file_id.clone()) {
            state.report.skip(
                candidate.path.clone(),
                "hard link identity already considered",
            );
            false
        } else {
            true
        }
    });

    let mut by_size: BTreeMap<u64, Vec<Candidate>> = BTreeMap::new();
    for candidate in candidates {
        by_size.entry(candidate.size).or_default().push(candidate);
    }
    for (size, candidates) in by_size {
        if candidates.len() < 2 {
            continue;
        }
        let mut sampled: Vec<(Candidate, Vec<u8>)> = Vec::new();
        for candidate in candidates {
            if state.expired() {
                state.truncated();
                break;
            }
            match state.sample(&candidate) {
                Ok(sample) => sampled.push((candidate, sample)),
                Err(reason) => state.report.skip(candidate.path, reason),
            }
        }
        let mut by_sample: BTreeMap<Vec<u8>, Vec<Candidate>> = BTreeMap::new();
        for (candidate, sample) in sampled {
            by_sample.entry(sample).or_default().push(candidate);
        }
        for candidates in by_sample.into_values() {
            if candidates.len() < 2 {
                continue;
            }
            let mut groups: Vec<DuplicateGroup> = Vec::new();
            let mut representatives: Vec<Candidate> = Vec::new();
            for candidate in candidates {
                if state.expired() {
                    state.truncated();
                    break;
                }
                let mut matched = false;
                for (index, group) in groups.iter_mut().enumerate() {
                    match state.equal(&representatives[index], &candidate) {
                        Ok(true) => {
                            group.extras.push(candidate.path.clone());
                            matched = true;
                            break;
                        }
                        Ok(false) => {}
                        Err(reason) => {
                            state.report.skip(candidate.path.clone(), reason);
                            matched = true;
                            break;
                        }
                    }
                }
                if !matched {
                    representatives.push(candidate.clone());
                    groups.push(DuplicateGroup {
                        kept_path: candidate.path,
                        extras: Vec::new(),
                        size_bytes: size,
                    });
                }
            }
            state
                .report
                .groups
                .extend(groups.into_iter().filter(|group| !group.extras.is_empty()));
        }
    }
    state
        .report
        .groups
        .sort_by(|a, b| a.kept_path.cmp(&b.kept_path));
    state.report.skipped.sort_by(|a, b| a.path.cmp(&b.path));
    state.report
}

#[derive(Clone, Debug)]
struct Candidate {
    path: PathBuf,
    file_id: FileIdentity,
    size: u64,
}

struct OperationState<'a, R> {
    started: Instant,
    options: &'a DuplicateOptions,
    reader: &'a R,
    is_remote: &'a dyn Fn(&Path) -> bool,
    report: DuplicateReport,
}

impl<'a, R: ContentReader> OperationState<'a, R> {
    fn expired(&self) -> bool {
        self.started.elapsed() >= self.options.deadline
            || self.report.bytes_read >= self.options.max_total_read_bytes
    }

    fn truncated(&mut self) {
        self.report.truncated = true;
        if self.started.elapsed() >= self.options.deadline {
            self.report
                .diagnostics
                .push("duplicate operation deadline reached".into());
        } else if self.report.bytes_read >= self.options.max_total_read_bytes {
            self.report
                .diagnostics
                .push("duplicate content-read budget reached".into());
        } else {
            self.report
                .diagnostics
                .push("duplicate operation bound reached".into());
        }
    }

    fn open_checked(&mut self, candidate: &Candidate) -> Result<Box<dyn ContentHandle>, String> {
        if self.expired() {
            self.truncated();
            return Err("duplicate operation bound reached".into());
        }
        let handle = self
            .reader
            .open(&candidate.path)
            .map_err(|e| format!("content open failed: {e}"))?;
        let metadata = handle
            .metadata()
            .map_err(|e| format!("content metadata failed: {e}"))?;
        if metadata.file_id != candidate.file_id || metadata.size != candidate.size {
            return Err("identity or size changed before content read".into());
        }
        Ok(handle)
    }

    fn charge(&mut self, amount: usize) -> Result<(), String> {
        let amount = u64::try_from(amount).unwrap_or(u64::MAX);
        if self.started.elapsed() >= self.options.deadline {
            self.truncated();
            return Err("duplicate operation deadline reached".into());
        }
        let next = self.report.bytes_read.saturating_add(amount);
        if next > self.options.max_total_read_bytes {
            self.truncated();
            return Err("duplicate content-read budget reached".into());
        }
        self.report.bytes_read = next;
        Ok(())
    }

    fn ensure_read_budget(&mut self, amount: usize) -> Result<(), String> {
        if self.started.elapsed() >= self.options.deadline {
            self.truncated();
            return Err("duplicate operation deadline reached".into());
        }
        let amount = u64::try_from(amount).unwrap_or(u64::MAX);
        if amount
            > self
                .options
                .max_total_read_bytes
                .saturating_sub(self.report.bytes_read)
        {
            self.truncated();
            return Err("duplicate content-read budget reached".into());
        }
        Ok(())
    }

    fn sample(&mut self, candidate: &Candidate) -> Result<Vec<u8>, String> {
        let mut handle = self.open_checked(candidate)?;
        let length = usize::try_from(candidate.size.min(SAMPLE_BYTES as u64))
            .map_err(|_| "sample size does not fit platform usize".to_owned())?;
        let mut sample = vec![0u8; length];
        if length > 0 {
            self.ensure_read_budget(length)?;
            let count = handle
                .read_at(0, &mut sample)
                .map_err(|e| format!("sample read failed: {e}"))?;
            self.charge(count)?;
            if count != length {
                return Err("partial sample read".into());
            }
            if candidate.size > u64::try_from(length).unwrap_or(u64::MAX) {
                let tail_offset = candidate.size - u64::try_from(length).unwrap_or(u64::MAX);
                let mut tail = vec![0u8; length];
                self.ensure_read_budget(length)?;
                let count = handle
                    .read_at(tail_offset, &mut tail)
                    .map_err(|e| format!("sample read failed: {e}"))?;
                self.charge(count)?;
                if count != length {
                    return Err("partial sample read".into());
                }
                sample.extend(tail);
            }
        }
        let after = handle
            .metadata()
            .map_err(|e| format!("content metadata failed after sample: {e}"))?;
        if after.file_id != candidate.file_id || after.size != candidate.size {
            return Err("identity or size changed after sample read".into());
        }
        Ok(sample)
    }

    fn equal(&mut self, kept: &Candidate, candidate: &Candidate) -> Result<bool, String> {
        let mut left = self.open_checked(kept)?;
        let mut right = self.open_checked(candidate)?;
        let mut left_buf = vec![0u8; READ_CHUNK_BYTES];
        let mut right_buf = vec![0u8; READ_CHUNK_BYTES];
        loop {
            let pair_limit = self
                .options
                .max_total_read_bytes
                .saturating_sub(self.report.bytes_read)
                / 2;
            let request = READ_CHUNK_BYTES.min(usize::try_from(pair_limit).unwrap_or(usize::MAX));
            if request == 0 {
                self.truncated();
                return Err("duplicate content-read budget reached".into());
            }
            let left_count = left
                .read_next(&mut left_buf[..request])
                .map_err(|e| format!("content read failed: {e}"))?;
            let right_count = right
                .read_next(&mut right_buf[..request])
                .map_err(|e| format!("content read failed: {e}"))?;
            if left_count != right_count {
                return Ok(false);
            }
            self.charge(left_count.saturating_add(right_count))?;
            if left_count == 0 {
                break;
            }
            if left_buf[..left_count] != right_buf[..right_count] {
                return Ok(false);
            }
        }
        let left_after = left
            .metadata()
            .map_err(|e| format!("content metadata failed after read: {e}"))?;
        let right_after = right
            .metadata()
            .map_err(|e| format!("content metadata failed after read: {e}"))?;
        if left_after.file_id != kept.file_id
            || left_after.size != kept.size
            || right_after.file_id != candidate.file_id
            || right_after.size != candidate.size
        {
            return Err("identity or size changed after content read".into());
        }
        Ok(true)
    }
}

fn collect_candidates<R: ContentReader>(
    state: &mut OperationState<'_, R>,
    path: &Path,
    candidates: &mut Vec<Candidate>,
) {
    if state.expired() {
        state.truncated();
        return;
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) => {
            state.report.skip(path, format!("metadata failed: {error}"));
            return;
        }
    };
    if metadata.file_type().is_symlink() {
        state.report.skip(path, "symlink refused");
        return;
    }
    if metadata.is_file() {
        let native = platform::inspect(path, &metadata);
        let complete = native.volume_stable && native.file_id.is_some() && !native.is_placeholder;
        if !complete || native.allocation_size.is_none() {
            state.report.skip(
                path,
                if native.is_placeholder {
                    "placeholder refused"
                } else {
                    "unknown or incomplete native metadata"
                },
            );
            return;
        }
        let Some(file_id) = native.file_id else {
            state.report.skip(path, "file identity unavailable");
            return;
        };
        let size = metadata.len();
        if size < state.options.min_bytes {
            return;
        }
        if candidates.len() >= state.options.max_files {
            state.truncated();
            return;
        }
        // clone_id is currently unavailable from the native metadata adapter;
        // if a future adapter supplies it, this conservative path excludes it.
        let file_metadata = FileMetadata {
            kind: EntryKind::File,
            volume: native.volume,
            logical_size: Some(size),
            allocation_size: native.allocation_size,
            file_id: Some(file_id.clone()),
            clone_id: None,
            created_at: metadata
                .created()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs()),
            modified_at: metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_secs()),
            is_placeholder: native.is_placeholder,
            metadata_complete: complete,
        };
        if file_metadata.clone_id.is_some() {
            state
                .report
                .skip(path, "clone identity excluded conservatively");
            return;
        }
        candidates.push(Candidate {
            path: path.to_path_buf(),
            file_id,
            size,
        });
        return;
    }
    if !metadata.is_dir() {
        state.report.skip(path, "non-regular entry refused");
        return;
    }
    // The kept copy is the first by path, and a Trash folder sorts early: it would be offered
    // as the file to keep, and emptying the Trash would then lose both.
    if is_trash_folder(path) {
        state.report.skip(path, "Trash folder left out");
        return;
    }
    if (state.is_remote)(path) {
        state.report.skip(
            path,
            "network volume refused: duplicate scans never hash file content across the network",
        );
        return;
    }
    let native = platform::inspect(path, &metadata);
    if native.is_placeholder {
        state.report.skip(path, "placeholder directory refused");
        return;
    }
    let remaining = state.options.max_files.saturating_sub(candidates.len());
    if remaining == 0 {
        state.truncated();
        return;
    }
    let (children, listed_truncated) = match platform::children_bounded(path, remaining) {
        Ok(value) => value,
        Err(error) => {
            state.report.skip(
                path,
                format!("directory listing refused: {}", error.message),
            );
            return;
        }
    };
    if listed_truncated {
        state.truncated();
    }
    for child in children {
        if candidates.len() >= state.options.max_files || state.expired() {
            state.truncated();
            break;
        }
        collect_candidates(state, &child, candidates);
    }
}

/// A Mac, Linux or Windows Trash folder, by its name in any case.
fn is_trash_folder(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    [".Trash", ".Trashes", "$Recycle.Bin"]
        .iter()
        .any(|trash| name.eq_ignore_ascii_case(trash))
        // Linux keeps one per volume and user: `.Trash-1000`.
        || name
            .strip_prefix(".Trash-")
            .is_some_and(|uid| !uid.is_empty() && uid.bytes().all(|b| b.is_ascii_digit()))
        || (name.eq_ignore_ascii_case("Trash")
            && path.parent().is_some_and(|p| p.ends_with(".local/share")))
}

/// Whether `path` is in a Trash folder, as it is spelled or where its links lead.
fn in_trash(path: &Path) -> bool {
    path.ancestors().any(is_trash_folder)
        || fs::canonicalize(path).is_ok_and(|real| real.ancestors().any(is_trash_folder))
}

#[cfg(unix)]
pub struct UnixContentReader;

#[cfg(unix)]
impl ContentReader for UnixContentReader {
    fn open(&self, path: &Path) -> Result<Box<dyn ContentHandle>, String> {
        UnixContentHandle::open(path).map(|handle| Box::new(handle) as Box<dyn ContentHandle>)
    }
}

#[cfg(unix)]
struct UnixContentHandle {
    fd: libc::c_int,
    metadata: ContentMetadata,
    cursor: u64,
}

#[cfg(unix)]
impl UnixContentHandle {
    fn open(path: &Path) -> Result<Self, String> {
        use std::os::unix::ffi::OsStrExt;
        let before = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !before.is_file() || before.file_type().is_symlink() {
            return Err("content handle requires a regular non-link file".into());
        }
        let native = platform::inspect(path, &before);
        let file_id = native
            .file_id
            .ok_or_else(|| "file identity unavailable".to_owned())?;
        if !native.volume_stable || native.is_placeholder {
            return Err("native adapter cannot guarantee local content".into());
        }
        let fd = open_pinned(path)?;
        let stat = fstat(fd)?;
        let size = u64::try_from(stat.st_size).map_err(|_| "negative file size".to_owned())?;
        let actual_id = FileIdentity {
            volume: file_id.volume.clone(),
            id: format!("{}:{}", stat.st_dev, stat.st_ino),
        };
        if actual_id != file_id || size != before.len() {
            unsafe { libc::close(fd) };
            return Err("identity or size changed while opening content".into());
        }
        let _ = path.as_os_str().as_bytes();
        Ok(Self {
            fd,
            metadata: ContentMetadata { file_id, size },
            cursor: 0,
        })
    }
}

#[cfg(unix)]
impl ContentHandle for UnixContentHandle {
    fn metadata(&self) -> Result<ContentMetadata, String> {
        let stat = fstat(self.fd)?;
        let size = u64::try_from(stat.st_size).map_err(|_| "negative file size".to_owned())?;
        let id = format!("{}:{}", stat.st_dev, stat.st_ino);
        let mut metadata = self.metadata.clone();
        metadata.file_id.id = id;
        metadata.size = size;
        Ok(metadata)
    }

    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, String> {
        let offset = i64::try_from(offset).map_err(|_| "read offset overflow".to_owned())?;
        let count = unsafe {
            libc::pread(
                self.fd,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                offset as libc::off_t,
            )
        };
        if count < 0 {
            Err(std::io::Error::last_os_error().to_string())
        } else {
            usize::try_from(count).map_err(|_| "read count overflow".to_owned())
        }
    }

    fn read_next(&mut self, buffer: &mut [u8]) -> Result<usize, String> {
        let count = self.read_at(self.cursor, buffer)?;
        self.cursor = self
            .cursor
            .saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
        Ok(count)
    }
}

#[cfg(unix)]
impl Drop for UnixContentHandle {
    fn drop(&mut self) {
        unsafe { libc::close(self.fd) };
    }
}

#[cfg(unix)]
fn fstat(fd: libc::c_int) -> Result<libc::stat, String> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(unsafe { stat.assume_init() })
}

#[cfg(unix)]
fn open_pinned(path: &Path) -> Result<libc::c_int, String> {
    use std::os::unix::ffi::OsStrExt;
    let mut components = path.components();
    let absolute = path.is_absolute();
    let mut dir_fd = if absolute {
        open_component(libc::AT_FDCWD, b"/", true)?
    } else {
        open_component(libc::AT_FDCWD, b".", true)?
    };
    let mut names: Vec<Vec<u8>> = Vec::new();
    for component in components.by_ref() {
        use std::path::Component;
        match component {
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => names.push(b"..".to_vec()),
            Component::Normal(name) => names.push(name.as_bytes().to_vec()),
            Component::Prefix(_) => return Err("path prefix unsupported by Unix adapter".into()),
        }
    }
    let final_name = names
        .pop()
        .ok_or_else(|| "content path has no file component".to_owned())?;
    for name in names {
        let next = open_component(dir_fd, &name, true);
        unsafe { libc::close(dir_fd) };
        dir_fd = next?;
    }
    let fd = open_component(dir_fd, &final_name, false);
    unsafe { libc::close(dir_fd) };
    fd
}

#[cfg(unix)]
fn open_component(
    parent: libc::c_int,
    bytes: &[u8],
    directory: bool,
) -> Result<libc::c_int, String> {
    let name = std::ffi::CString::new(bytes).map_err(|_| "path contains NUL".to_owned())?;
    let mut flags = libc::O_CLOEXEC | libc::O_NOFOLLOW;
    flags |= if directory {
        libc::O_RDONLY | libc::O_DIRECTORY
    } else {
        libc::O_RDONLY
    };
    let fd = unsafe { libc::openat(parent, name.as_ptr(), flags) };
    if fd < 0 {
        Err(std::io::Error::last_os_error().to_string())
    } else {
        Ok(fd)
    }
}

/// Windows content adapter. Opens with `FILE_FLAG_OPEN_REPARSE_POINT` and
/// `FILE_FLAG_OPEN_NO_RECALL`, then refuses (from the opened handle's own
/// attributes) reparse points, offline and recall-on-access items, so a link
/// is never followed and a cloud placeholder is never hydrated. Identity is
/// the NTFS `FILE_ID_INFO` read from the handle, formatted exactly as
/// `platform::inspect` formats it, so hard links collapse before any read.
#[cfg(windows)]
pub struct WindowsContentReader;

#[cfg(windows)]
impl ContentReader for WindowsContentReader {
    fn open(&self, path: &Path) -> Result<Box<dyn ContentHandle>, String> {
        WindowsContentHandle::open(path).map(|handle| Box::new(handle) as Box<dyn ContentHandle>)
    }
}

#[cfg(windows)]
struct WindowsContentHandle {
    file: fs::File,
    cursor: u64,
}

#[cfg(windows)]
impl WindowsContentHandle {
    fn open(path: &Path) -> Result<Self, String> {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_NO_RECALL, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        let before = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !before.is_file() || before.file_type().is_symlink() {
            return Err("content handle requires a regular non-link file".into());
        }
        let native = platform::inspect(path, &before);
        if native.file_id.is_none() || !native.volume_stable || native.is_placeholder {
            return Err("native adapter cannot guarantee local content".into());
        }
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_OPEN_NO_RECALL.0)
            .open(path)
            .map_err(|e| e.to_string())?;
        let handle = Self { file, cursor: 0 };
        let (attributes, _) = handle.handle_facts()?;
        const REFUSED: u32 = 0x0000_0400 | 0x0000_1000 | 0x0004_0000 | 0x0040_0000;
        if attributes & (REFUSED | 0x0000_0010) != 0 {
            return Err("placeholder, reparse point or directory refused".into());
        }
        let opened = handle.metadata()?;
        if Some(&opened.file_id) != native.file_id.as_ref() || opened.size != before.len() {
            return Err("identity or size changed while opening content".into());
        }
        Ok(handle)
    }

    /// Attributes and the volume-qualified id of the opened object.
    fn handle_facts(&self) -> Result<(u32, FileIdentity), String> {
        use std::ffi::c_void;
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandle,
            GetFileInformationByHandleEx,
        };
        let handle = HANDLE(self.file.as_raw_handle());
        let mut basic = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(handle, &mut basic) }.map_err(|e| e.to_string())?;
        let mut id_info = FILE_ID_INFO::default();
        unsafe {
            GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                (&mut id_info as *mut FILE_ID_INFO).cast::<c_void>(),
                std::mem::size_of::<FILE_ID_INFO>() as u32,
            )
        }
        .map_err(|e| e.to_string())?;
        let hex: String = id_info
            .FileId
            .Identifier
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok((
            basic.dwFileAttributes,
            FileIdentity {
                volume: crate::model::VolumeIdentity::new(format!(
                    "serial:{:016x}",
                    id_info.VolumeSerialNumber
                )),
                id: hex,
            },
        ))
    }
}

#[cfg(windows)]
impl ContentHandle for WindowsContentHandle {
    fn metadata(&self) -> Result<ContentMetadata, String> {
        let (_, file_id) = self.handle_facts()?;
        let size = self.file.metadata().map_err(|e| e.to_string())?.len();
        Ok(ContentMetadata { file_id, size })
    }

    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, String> {
        use std::os::windows::fs::FileExt;
        self.file
            .seek_read(buffer, offset)
            .map_err(|e| e.to_string())
    }

    fn read_next(&mut self, buffer: &mut [u8]) -> Result<usize, String> {
        let count = self.read_at(self.cursor, buffer)?;
        self.cursor = self
            .cursor
            .saturating_add(u64::try_from(count).unwrap_or(u64::MAX));
        Ok(count)
    }
}

// ---- acting on a duplicate report (moved out of Pulse's `duplicates.rs`) -----------------------

/// One extra copy to move to the Trash, with the copy that stays.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct TrashItem {
    /// The copy that stays.
    pub kept: String,
    /// The extra copy to move to the Trash.
    pub path: String,
}

/// An extra copy that was moved, and the bytes it freed.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Moved {
    pub path: String,
    pub bytes: u64,
}

/// An extra copy that was left where it was, and why.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Skipped {
    pub path: String,
    pub reason: String,
}

/// The outcome of [`trash_extras`].
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct TrashResult {
    pub moved: Vec<Moved>,
    pub skipped: Vec<Skipped>,
    pub moved_bytes: u64,
}

/// [`scan_folder`] behind the host's switch; `off_words` is the refusal while it is off.
pub fn scan_folder_when(
    enabled: bool,
    off_words: &str,
    path: &str,
) -> Result<DuplicateReport, String> {
    if !enabled {
        return Err(off_words.to_string());
    }
    scan_folder(path)
}

/// Exact-content duplicates under one folder the person picked, with the default bounds. The folder
/// must be an absolute path to a real folder (not a file or a link) on this computer.
pub fn scan_folder(path: &str) -> Result<DuplicateReport, String> {
    let root = PathBuf::from(path);
    if !root.is_absolute() {
        return Err("Choose a folder by its full path.".into());
    }
    if is_network_path(&root) {
        return Err(
            "Duplicate scans are not run on network folders. Choose a folder on this computer."
                .into(),
        );
    }
    let metadata =
        fs::symlink_metadata(&root).map_err(|_| "That folder is not there.".to_string())?;
    if !metadata.is_dir() {
        return Err("Choose a folder, not a file or a link.".into());
    }
    Ok(find_duplicates(&[root], &DuplicateOptions::default()))
}

/// Move each extra copy to the Trash (`trash`, the host's effect) after checking it again: it is
/// still a regular file, not the kept file itself or a hard link to it, and still identical to the
/// kept copy. Anything that fails a check is skipped.
pub fn trash_extras(
    items: Vec<TrashItem>,
    trash: &dyn Fn(&Path) -> Result<(), String>,
) -> TrashResult {
    let mut result = TrashResult::default();
    for item in items {
        match verify_extra(&item) {
            Ok(bytes) => match trash(Path::new(&item.path)) {
                Ok(()) => {
                    result.moved_bytes += bytes;
                    result.moved.push(Moved {
                        path: item.path.clone(),
                        bytes,
                    });
                }
                Err(reason) => result.skipped.push(Skipped {
                    path: item.path.clone(),
                    reason,
                }),
            },
            Err(reason) => result.skipped.push(Skipped {
                path: item.path.clone(),
                reason,
            }),
        }
    }
    result
}

fn regular_file(path: &Path) -> Result<fs::Metadata, String> {
    let metadata = fs::symlink_metadata(path).map_err(|_| "Already gone.".to_string())?;
    if metadata.file_type().is_symlink() {
        return Err("Is a link now.".into());
    }
    if !metadata.is_file() {
        return Err("No longer a regular file.".into());
    }
    Ok(metadata)
}

/// Whether two paths are one file with two names. Windows: the same NTFS file id on the same
/// volume serial means a hard link; a drive that gives no stable file id cannot prove two paths
/// are different files, so the caller moves nothing.
fn same_file(
    a_path: &Path,
    a: &fs::Metadata,
    b_path: &Path,
    b: &fs::Metadata,
) -> Result<bool, String> {
    let first = crate::item_actions::ids(a_path, a)?;
    let second = crate::item_actions::ids(b_path, b)?;
    Ok(first == second)
}

/// Bytes the extra copy occupies, when it is safe to move it now.
fn verify_extra(item: &TrashItem) -> Result<u64, String> {
    verify_extra_comparing(item, &|pair| {
        find_duplicates(
            pair,
            &DuplicateOptions {
                min_bytes: 0,
                ..Default::default()
            },
        )
    })
}

/// What changes when a path is given another file, or its file is written.
type Stamp = ((u64, u64), u64, Option<std::time::SystemTime>);

fn stamp(path: &Path, metadata: &fs::Metadata) -> Result<Stamp, String> {
    let ids = crate::item_actions::ids(path, metadata)?;
    Ok((ids, metadata.len(), metadata.modified().ok()))
}

fn verify_extra_comparing(
    item: &TrashItem,
    compare: &dyn Fn(&[PathBuf]) -> DuplicateReport,
) -> Result<u64, String> {
    let kept = Path::new(&item.kept);
    let extra = Path::new(&item.path);
    if !kept.is_absolute() || !extra.is_absolute() {
        return Err("Paths must be absolute.".into());
    }
    if kept == extra {
        return Err("That is the copy being kept.".into());
    }
    if in_trash(kept) {
        return Err("The copy to keep is in the Trash.".into());
    }
    let extra_metadata = regular_file(extra)?;
    let kept_metadata = regular_file(kept)?;
    if same_file(extra, &extra_metadata, kept, &kept_metadata)? {
        return Err("A hard link to the kept copy; moving it frees no space.".into());
    }
    let before = [stamp(kept, &kept_metadata)?, stamp(extra, &extra_metadata)?];
    // Identical now, not just at scan time. Only files that can be read completely (no
    // placeholders) are grouped, so an unreadable pair is never grouped.
    let pair = [kept.to_path_buf(), extra.to_path_buf()];
    let report = compare(&pair);
    let together = report.groups.iter().any(|group| {
        let mut members = vec![group.kept_path.as_path()];
        members.extend(group.extras.iter().map(PathBuf::as_path));
        members.contains(&kept) && members.contains(&extra)
    });
    if !together {
        return Err("No longer an identical copy of the kept file.".into());
    }
    // The comparison takes as long as the files are big, and the move acts on the path.
    for (path, before) in pair.iter().zip(before) {
        if stamp(path, &regular_file(path)?)? != before {
            return Err("Changed while it was being compared.".into());
        }
    }
    Ok(extra_metadata.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::SystemTime;

    #[test]
    fn a_switched_off_scan_refuses_with_the_hosts_words() {
        assert_eq!(
            scan_folder_when(false, "off here", "relative").map(|_| ()),
            Err("off here".to_string())
        );
        assert_eq!(
            scan_folder_when(true, "off here", "relative").map(|_| ()),
            Err("Choose a folder by its full path.".to_string())
        );
    }

    #[test]
    fn a_unc_path_is_a_network_one_and_a_long_local_path_is_not() {
        for share in [
            r"\\server\share",
            r"\\server\share\folder",
            "//server/share",
            r"\\?\UNC\server\share",
            r"\\?\unc\server\share",
            "//?/UNC/server/share",
        ] {
            assert!(is_network_path(Path::new(share)), "{share}");
        }
        for local in [r"\\?\C:\x", "//?/C:/x", r"C:\x", "/home/x"] {
            assert!(!is_network_path(Path::new(local)), "{local}");
        }
    }

    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(0);

    /// A fresh scratch folder under the system temp dir, unique per call.
    fn fixture() -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sequence = NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed);
        let process = std::process::id();
        let path = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("rightkit-duplicates-{process}-{stamp}-{sequence}"));
        fs::create_dir(&path).unwrap();
        path
    }

    fn options() -> DuplicateOptions {
        DuplicateOptions {
            min_bytes: 1,
            max_files: 100,
            max_total_read_bytes: 10_000_000,
            deadline: Duration::from_secs(5),
        }
    }

    #[test]
    fn exact_bytes_form_group_and_changed_content_does_not() {
        let root = fixture();
        let first = root.join("first");
        let second = root.join("second");
        let changed = root.join("changed");
        fs::write(&first, b"same bytes").unwrap();
        fs::write(&second, b"same bytes").unwrap();
        fs::write(&changed, b"other bytes").unwrap();

        let report = find_duplicates(std::slice::from_ref(&root), &options());
        assert_eq!(report.groups.len(), 1);
        assert_eq!(report.groups[0].extras.len(), 1);
        assert!(!report.groups[0].extras.contains(&changed));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn hardlinks_are_skipped_by_identity_and_symlinks_are_refused() {
        let root = fixture();
        let original = root.join("original");
        let hardlink = root.join("hardlink");
        fs::write(&original, b"hardlink bytes").unwrap();
        fs::hard_link(&original, &hardlink).unwrap();
        // Windows symlink creation needs a privilege CI does not guarantee, so
        // the link refusal is exercised on Unix only.
        #[cfg(unix)]
        let link = root.join("symlink");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&original, &link).unwrap();

        let report = find_duplicates(std::slice::from_ref(&root), &options());
        assert!(report.groups.is_empty());
        assert!(report.skipped.iter().any(|skip| {
            (skip.path == hardlink || skip.path == original) && skip.reason.contains("hard link")
        }));
        #[cfg(unix)]
        assert!(
            report
                .skipped
                .iter()
                .any(|skip| skip.path == link && skip.reason.contains("symlink"))
        );
        fs::remove_dir_all(root).unwrap();
    }

    struct FixtureReader {
        partial: bool,
    }

    struct FixtureHandle {
        bytes: Vec<u8>,
        metadata: ContentMetadata,
        cursor: usize,
        partial: bool,
    }

    impl ContentReader for FixtureReader {
        fn open(&self, path: &Path) -> Result<Box<dyn ContentHandle>, String> {
            let metadata = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
            let native = crate::platform::inspect(path, &metadata);
            let file_id = native
                .file_id
                .ok_or_else(|| "missing identity".to_owned())?;
            let bytes = fs::read(path).map_err(|e| e.to_string())?;
            Ok(Box::new(FixtureHandle {
                metadata: ContentMetadata {
                    file_id,
                    size: bytes.len() as u64,
                },
                bytes,
                cursor: 0,
                partial: self.partial,
            }))
        }
    }

    impl ContentHandle for FixtureHandle {
        fn metadata(&self) -> Result<ContentMetadata, String> {
            Ok(self.metadata.clone())
        }

        fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> Result<usize, String> {
            let offset = offset as usize;
            let available = self.bytes.len().saturating_sub(offset);
            let count = available.min(buffer.len());
            buffer[..count].copy_from_slice(&self.bytes[offset..offset + count]);
            if self.partial && count > 1 {
                return Ok(1);
            }
            Ok(count)
        }

        fn read_next(&mut self, buffer: &mut [u8]) -> Result<usize, String> {
            let count = self.read_at(self.cursor as u64, buffer)?;
            self.cursor += count;
            Ok(count)
        }
    }

    #[test]
    fn injected_partial_reader_is_reported_without_group() {
        let root = fixture();
        fs::write(root.join("one"), b"same").unwrap();
        fs::write(root.join("two"), b"same").unwrap();
        let report = find_duplicates_with_reader(
            std::slice::from_ref(&root),
            &options(),
            &FixtureReader { partial: true },
        );
        assert!(report.groups.is_empty());
        assert!(
            report
                .skipped
                .iter()
                .any(|skip| skip.reason.contains("partial sample"))
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_budget_and_deadline_truncate_before_unbounded_content_reads() {
        let root = fixture();
        fs::write(root.join("one"), b"same").unwrap();
        fs::write(root.join("two"), b"same").unwrap();
        let mut bounded = options();
        bounded.max_total_read_bytes = 1;
        let budget = find_duplicates_with_reader(
            std::slice::from_ref(&root),
            &bounded,
            &FixtureReader { partial: false },
        );
        assert!(budget.truncated);
        assert!(budget.bytes_read <= 1);

        let mut expired = options();
        expired.deadline = Duration::ZERO;
        let deadline = find_duplicates_with_reader(
            std::slice::from_ref(&root),
            &expired,
            &FixtureReader { partial: false },
        );
        assert!(deadline.truncated);
        assert!(deadline.groups.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_trash_copy_is_never_offered_or_accepted_as_the_one_to_keep() {
        let root = fixture();
        fs::create_dir(root.join(".Trash")).unwrap();
        fs::create_dir(root.join("Documents")).unwrap();
        fs::write(root.join(".Trash/x"), b"same").unwrap();
        fs::write(root.join("Documents/x"), b"same").unwrap();
        let report = find_duplicates(std::slice::from_ref(&root), &options());
        assert!(report.groups.is_empty());
        let item = TrashItem {
            kept: root.join(".Trash/x").to_string_lossy().into_owned(),
            path: root.join("Documents/x").to_string_lossy().into_owned(),
        };
        assert!(verify_extra(&item).unwrap_err().contains("Trash"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_file_in_the_trash_given_as_a_root_is_not_the_copy_to_keep() {
        let root = fixture();
        fs::create_dir(root.join(".Trash")).unwrap();
        fs::write(root.join(".Trash/x"), b"same").unwrap();
        fs::write(root.join("x"), b"same").unwrap();
        let report = find_duplicates(&[root.join(".Trash/x"), root.join("x")], &options());
        assert!(report.groups.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_kept_copy_in_the_trash_is_refused_under_another_spelling() {
        let root = fixture();
        fs::create_dir(root.join(".Trash")).unwrap();
        fs::create_dir(root.join(".trash-lower")).unwrap();
        fs::write(root.join(".Trash/x"), b"same").unwrap();
        fs::write(root.join("x"), b"same").unwrap();
        std::os::unix::fs::symlink(root.join(".Trash"), root.join("alias")).unwrap();
        let item = TrashItem {
            kept: root.join("alias/x").to_string_lossy().into_owned(),
            path: root.join("x").to_string_lossy().into_owned(),
        };
        assert!(verify_extra(&item).unwrap_err().contains("Trash"));
        assert!(is_trash_folder(&root.join(".trash")));
        assert!(!is_trash_folder(&root.join(".trash-lower")));
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_network_mount_below_the_chosen_folder_is_not_read() {
        let root = fixture();
        fs::create_dir(root.join("nas")).unwrap();
        fs::write(root.join("nas/copy"), b"same").unwrap();
        fs::write(root.join("local"), b"same").unwrap();
        let report = find_on_local_filesystems(
            std::slice::from_ref(&root),
            &options(),
            &UnixContentReader,
            &|path| path.ends_with("nas"),
        );
        assert!(report.groups.is_empty());
        assert!(
            report
                .skipped
                .iter()
                .any(|skip| skip.reason.contains("network volume"))
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_on_this_computer_is_not_taken_for_a_network_one() {
        let root = fixture();
        assert!(!on_remote_filesystem(&root));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_file_replaced_while_it_is_compared_stays() {
        let root = fixture();
        let (kept, extra, other) = (root.join("kept"), root.join("extra"), root.join("other"));
        fs::write(&kept, b"same").unwrap();
        fs::write(&extra, b"same").unwrap();
        fs::write(&other, b"else").unwrap();
        let item = TrashItem {
            kept: kept.to_string_lossy().into_owned(),
            path: extra.to_string_lossy().into_owned(),
        };
        let answer = verify_extra_comparing(&item, &|pair| {
            let report = find_duplicates(
                pair,
                &DuplicateOptions {
                    min_bytes: 0,
                    ..Default::default()
                },
            );
            fs::rename(&other, &extra).unwrap();
            report
        });
        assert!(answer.unwrap_err().contains("while it was being compared"));
        fs::remove_dir_all(root).unwrap();
    }
}
