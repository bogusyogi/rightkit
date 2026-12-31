//! Backend for the explorer sidebar: system locations, one-level directory listings,
//! per-folder change watches, and OS-level reveal.
//!
//! SECURITY MODEL (mirrors `list_sibling_images` in `document_io.rs`): the renderer may
//! enumerate directory *metadata* freely — names, kinds, sizes, mtimes — and listing grants
//! NOTHING. File *content* only flows through a `PathGrants` grant, which
//! [`explorer_open_file`] mints when the user opens a file row. Folders and every file, supported
//! or not, come back as a bare canonical path. A supported file can be read by `read_document`
//! only after it has been opened through `explorer_open_file`. Unsupported files are `kind:
//! "other"` and no explorer command ever grants them, so they can be revealed or have their path
//! copied but never read. Every entry is canonicalized and dropped if its real path escapes the
//! listed directory, so a symlink can never point the user at a file outside the folder they opened.
//!
//! NETWORK PATHS: looking at `\\server\share` on Windows contacts the server and can send it the
//! user's login, so a network or device path from the page is checked by its text before the disk
//! is touched. A folder is listed or watched only when it is at or above a granted file; a file is
//! opened or revealed only when it lies directly in such a folder; a `..` is refused. A pinned
//! folder (as the [`Db`] stores it) and the user's home, Desktop, Documents, Downloads and
//! OneDrive folders, which an organisation may keep on a share, pass with all they hold. Local
//! paths are not restricted, and what lies on a mapped drive keeps its drive spelling. A link (or
//! junction) to a network place is read, never followed, unless that place passes the same check:
//! it is listed as `kind: "other"`, and neither opens nor reveals.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::document_io::natural_cmp;
use crate::documents::DocumentBackend;
use crate::error::{broker_error, WorkspaceError};
use crate::grants::PathGrants;
use crate::path_text::{climbs, read_text, same_folder, text_below};
use crate::store::Db;
use crate::watch::WorkspaceWatcher;
use rightkit_fs::links_allowed;

/// Refuse, by text alone, a network folder the user has not opened a file in or below, pinned, or
/// got from the system as their own.
pub(crate) fn require_opened_folder(
    db: &Db,
    grants: &dyn PathGrants,
    dir: &str,
) -> Result<(), WorkspaceError> {
    let (network, parts) = read_text(dir);
    if !network {
        return Ok(());
    }
    // Bare slashes name no server, and would read as a folder above every granted file.
    let named = parts.get(2).is_some_and(|server| !server.is_empty());
    if named
        && !parts.iter().any(|c| climbs(c))
        && (grants.granted_at_or_above_by_text(dir)
            || within(&user_folders(), dir)
            || within(&pinned_folders(db), dir))
    {
        return Ok(());
    }
    Err(not_opened())
}

/// Refuse a path with a link on its way to a network place that is not open. Ask it before the path
/// is resolved (see [`links_allowed`]).
pub(crate) fn require_open_links(
    db: &Db,
    grants: &dyn PathGrants,
    path: &str,
) -> Result<(), WorkspaceError> {
    if open_links(db, grants, Path::new(path)) {
        return Ok(());
    }
    Err(not_opened())
}

fn open_links(db: &Db, grants: &dyn PathGrants, path: &Path) -> bool {
    links_allowed(path, &|target| {
        require_in_opened_folder(db, grants, target).is_ok()
            // One of the user's own folders may itself be a link to where a share keeps it.
            || within(&resolved(user_folders()), target)
    })
}

fn resolved(folders: Vec<String>) -> Vec<String> {
    folders
        .iter()
        .filter_map(|folder| std::fs::canonicalize(folder).ok())
        .map(|folder| path_to_string(&folder))
        .collect()
}

/// The user's own folders as the system names them, never as the page does.
fn user_folders() -> Vec<String> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let known = [
        dirs::desktop_dir(),
        dirs::document_dir(),
        dirs::download_dir(),
    ];
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let known: [Option<PathBuf>; 0] = [];
    let mut folders = vec![dirs::home_dir()];
    folders.extend(known);
    #[cfg(target_os = "windows")]
    folders.push(one_drive());
    folders
        .iter()
        .flatten()
        .map(|f| path_to_string(f))
        .collect()
}

#[cfg(target_os = "windows")]
fn one_drive() -> Option<PathBuf> {
    std::env::var_os("OneDrive").map(PathBuf::from)
}

/// The folders the user pinned, from the store. An unreadable store pins nothing.
fn pinned_folders(db: &Db) -> Vec<String> {
    db.list_pins()
        .unwrap_or_default()
        .into_iter()
        .filter(|pin| pin.kind == "dir")
        .map(|pin| pin.path)
        .collect()
}

/// Whether `dir` is one of the network `folders` or lies below one, by text alone. A local folder
/// never counts: `/` would otherwise hold every network path.
fn within(folders: &[String], dir: &str) -> bool {
    folders
        .iter()
        .filter(|folder| read_text(folder).0)
        .any(|folder| same_folder(folder, dir) || text_below(folder, dir).is_some())
}

/// The spelling an entry of `dir` is handed out in: its real path, but on a mapped drive, whose real
/// path is the share behind it, the drive's own spelling, so that the folder below can be opened.
pub(crate) fn entry_path(dir: &str, name: &str, real: String) -> String {
    if read_text(&real).0 && !read_text(dir).0 {
        return Path::new(dir).join(name).to_string_lossy().into_owned();
    }
    real
}

/// Refuse, by text alone, a network item that is neither a folder that [`require_opened_folder`]
/// accepts nor lies directly in one.
fn require_in_opened_folder(
    db: &Db,
    grants: &dyn PathGrants,
    path: &str,
) -> Result<(), WorkspaceError> {
    let (network, parts) = read_text(path);
    if !network || require_opened_folder(db, grants, path).is_ok() {
        return Ok(());
    }
    // Two empty components, the server, then the item: a server alone lies in no folder.
    if parts.len() < 4 || parts.iter().any(|c| climbs(c)) {
        return Err(not_opened());
    }
    require_opened_folder(db, grants, &parts[..parts.len() - 1].join("\\"))
}

fn not_opened() -> WorkspaceError {
    WorkspaceError::BrokerDenied(
        "this network folder is not open; open a file in it through the app first".into(),
    )
}

/// The display spelling of a path: lossy UTF-8, without the Windows verbatim (`\\?\`) prefix.
pub fn path_to_string(path: &Path) -> String {
    let raw = path.to_string_lossy();
    #[cfg(windows)]
    {
        if let Some(stripped) = raw.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{stripped}");
        }
        if let Some(stripped) = raw.strip_prefix(r"\\?\") {
            return stripped.to_string();
        }
    }
    raw.into_owned()
}

/// Max entries returned per folder; `truncated` tells the UI the listing was cut rather
/// than that the folder simply ended.
const LIST_DIR_CAP: usize = 5000;

/// Names that are never listed (any case): Finder/Explorer droppings and the recycle
/// bin. Dot-prefixed names are filtered separately — they're already hidden by
/// convention — but `$RECYCLE.BIN` and `desktop.ini` don't start with a dot on Windows.
const JUNK_NAMES: [&str; 3] = [".ds_store", "desktop.ini", "$recycle.bin"];

#[derive(Debug, Serialize, Clone)]
pub struct ExplorerLocation {
    /// Stable, unique id ("home", "desktop", "volume:/Volumes/X", "root", ...).
    pub id: String,
    pub label: String,
    /// "home" | "desktop" | "documents" | "downloads" | "icloud" | "onedrive" |
    /// "volume" | "root".
    pub kind: String,
    /// Display path of the location's root directory.
    pub dir: String,
}

#[derive(Debug, Serialize, Clone)]
pub struct ExplorerEntry {
    /// The name as it appears in the directory (a symlink keeps its own name even though
    /// `path` is the resolved target).
    pub name: String,
    /// "dir" | a supported format id from `DocumentBackend::format_of` | "other".
    pub kind: String,
    /// Unix epoch millis of the target's mtime; null when the FS won't report one.
    pub modified: Option<i64>,
    /// Byte size for files; null for directories.
    pub size: Option<i64>,
    /// Dirs and files: bare canonical path with NO grant. A supported file must be opened
    /// through `explorer_open_file` before it can be read (see module doc).
    pub path: String,
}

#[derive(Debug, Serialize)]
pub struct ExplorerListing {
    pub entries: Vec<ExplorerEntry>,
    pub truncated: bool,
}

/// Map a filesystem error on `path` to the typed envelope: ENOENT → `FileNotFound`,
/// EACCES → `PermissionDenied` (with the TCC-style hint the UI surfaces), else `Io`.
/// `app_name` names the product in the permission hint. Public so `library::toggle_pin_dir`
/// reports identical error classes.
pub fn fs_io_error(app_name: &str, path: &str, e: std::io::Error) -> WorkspaceError {
    match e.kind() {
        std::io::ErrorKind::NotFound => {
            WorkspaceError::FileNotFound(format!("folder not found: {path}"))
        }
        std::io::ErrorKind::PermissionDenied => {
            WorkspaceError::PermissionDenied(permission_denied_message(app_name, path))
        }
        _ => WorkspaceError::Io(e.to_string()),
    }
}

/// User-facing permission hint naming the folder. On macOS an EACCES here is usually a
/// TCC (Files and Folders) denial, so the message points at the System Settings pane
/// where the user grants it; other platforms get a permissions phrasing.
fn permission_denied_message(app_name: &str, path: &str) -> String {
    let name = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| path.to_string());
    #[cfg(target_os = "macos")]
    {
        format!("{app_name} needs access to {name} — allow in System Settings ▸ Privacy & Security ▸ Files and Folders")
    }
    #[cfg(not(target_os = "macos"))]
    {
        format!("{app_name} needs access to {name} — check the folder's permissions")
    }
}

/// A sidebar location the OS offers that isn't currently on disk is skipped — the list
/// only advertises folders that actually exist (an empty %OneDrive% var, an unmounted
/// share, a missing ~/Desktop on a server account all drop out here).
fn push_location(
    out: &mut Vec<ExplorerLocation>,
    id: String,
    label: &str,
    kind: &str,
    dir: PathBuf,
) {
    if dir.is_dir() {
        out.push(ExplorerLocation {
            id,
            label: label.to_string(),
            kind: kind.to_string(),
            dir: path_to_string(&dir),
        });
    }
}

/// The home folder a listing starts from, as the host resolves it (so test and QA builds never
/// list the real home).
#[derive(Debug, Clone, Default)]
pub struct HomeLocation {
    /// The home directory, when known.
    pub home: Option<PathBuf>,
    /// True when `home` is an isolated stand-in; the real known folders (Desktop, Documents,
    /// Downloads) are then never asked for, since they would point at the user's own folders.
    pub isolated: bool,
}

/// The sidebar locations the OS offers that exist on disk.
pub fn explorer_locations(location: &HomeLocation) -> Vec<ExplorerLocation> {
    collect_locations(location)
}

fn collect_locations(location: &HomeLocation) -> Vec<ExplorerLocation> {
    let mut out = Vec::new();
    let home = location.home.clone();
    if let Some(home) = &home {
        push_location(&mut out, "home".into(), "Home", "home", home.clone());
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        // dirs::* resolves the platform-correct (possibly localized/redirected)
        // folder; the conventional subfolder under home is the fallback when it doesn't
        // answer (e.g. a Windows account with no known-folder mapping).
        // An isolated home (tests, real-app QA) never asks for the real known folders: they
        // would point back at the user's own Desktop, Documents and Downloads.
        let known = |real: fn() -> Option<PathBuf>| {
            if location.isolated {
                None
            } else {
                real()
            }
        };
        for (id, label, resolved, fallback) in [
            ("desktop", "Desktop", known(dirs::desktop_dir), "Desktop"),
            (
                "documents",
                "Documents",
                known(dirs::document_dir),
                "Documents",
            ),
            (
                "downloads",
                "Downloads",
                known(dirs::download_dir),
                "Downloads",
            ),
        ] {
            let dir = resolved.or_else(|| home.as_ref().map(|h| h.join(fallback)));
            if let Some(dir) = dir {
                push_location(&mut out, id.into(), label, id, dir);
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        // iCloud Drive only exists once the user signs in / enables Desktop & Documents
        // sync — `push_location` drops it otherwise.
        if let Some(home) = &home {
            let icloud = home.join("Library/Mobile Documents/com~apple~CloudDocs");
            push_location(&mut out, "icloud".into(), "iCloud Drive", "icloud", icloud);
        }
        // Every real volume mounted under /Volumes. The boot volume appears here as a
        // symlink to "/" (e.g. "Macintosh HD" -> /) — skip it: Home already covers the
        // startup disk, and a second entry pointing at "/" would duplicate the whole
        // drive in the tree.
        if let Ok(volumes) = std::fs::read_dir("/Volumes") {
            for entry in volumes.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                let Ok(canon) = std::fs::canonicalize(entry.path()) else {
                    continue;
                };
                if !canon.is_dir() || canon == Path::new("/") || mac_volume_not_browsable(&canon) {
                    continue;
                }
                push_location(
                    &mut out,
                    format!("volume:{}", path_to_string(&canon)),
                    &name,
                    "volume",
                    canon,
                );
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(one) = one_drive() {
            push_location(&mut out, "onedrive".into(), "OneDrive", "onedrive", one);
        }
        // GetLogicalDrives bitmask + GetDriveTypeW avoid probing every letter with
        // `is_dir()`, which can stall on disconnected network drives. Network drives
        // (DRIVE_REMOTE) are intentionally not listed as locations.
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
        const DRIVE_NO_ROOT_DIR: u32 = 1;
        const DRIVE_REMOTE: u32 = 4;
        // SAFETY: GetLogicalDrives takes no arguments and has no preconditions.
        let mask = unsafe { GetLogicalDrives() };
        for (bit, letter) in (b'A'..=b'Z').enumerate() {
            if mask & (1u32 << bit) == 0 {
                continue;
            }
            let spec = format!("{}:\\", letter as char);
            let wide: Vec<u16> = spec.encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: `wide` is a NUL-terminated UTF-16 string that outlives the call.
            let kind = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
            if kind == DRIVE_NO_ROOT_DIR || kind == DRIVE_REMOTE {
                continue;
            }
            let dir = PathBuf::from(&spec);
            if dir.is_dir() {
                push_location(&mut out, format!("volume:{spec}"), &spec, "volume", dir);
            }
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        push_location(&mut out, "root".into(), "/", "root", PathBuf::from("/"));
    }

    out
}

/// Volumes macOS mounts with `nobrowse` (Recovery, Time Machine local snapshots, installer
/// and helper disk images) are hidden from Finder's sidebar; hide them here too.
#[cfg(target_os = "macos")]
fn mac_volume_not_browsable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    const MNT_DONTBROWSE: u32 = 0x0010_0000;
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return true;
    };
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: `c_path` is NUL-terminated and `info` is a valid out-pointer for statfs.
    if unsafe { libc::statfs(c_path.as_ptr(), info.as_mut_ptr()) } != 0 {
        return true;
    }
    // SAFETY: statfs returned 0, so it fully initialized `info`.
    let info = unsafe { info.assume_init() };
    info.f_flags & MNT_DONTBROWSE != 0
}

/// Everything [`scan_dir`] knows about one directory entry, pre-grant. `canon` is the
/// resolved (symlink-free) path — the only form the broker and the renderer ever see.
struct RawEntry {
    name: String,
    is_dir: bool,
    canon: PathBuf,
    modified: Option<i64>,
    size: Option<i64>,
    /// A link to a network place that is not open: `canon` is the link's own path.
    closed_link: bool,
}

/// A `keep` value is one child NAME. Empty values, and values that could name a path (a
/// separator, or `..`), are ignored, so a kept name can only select an entry the listing
/// already has after every filter.
fn child_name(keep: Option<&str>) -> Option<&str> {
    keep.filter(|n| !n.is_empty() && !n.contains("..") && !n.contains(['/', '\\']))
}

/// The canonical path and metadata of one entry of the canonical folder `canon_dir`.
///
/// An entry that is no link already has its canonical path, the folder's plus its name, and the
/// folder read returned its metadata (on Windows without another disk call). Resolving each entry
/// instead made a folder of 1,700 entries take most of a second. Only a link is resolved; on Windows
/// that is every reparse point, whatever its kind. Opening resolves and checks the path again, so an
/// entry swapped for a link after the listing gains nothing.
fn resolve_entry(
    entry: &std::fs::DirEntry,
    canon_dir: &Path,
) -> Option<(PathBuf, std::fs::Metadata)> {
    let meta = entry.metadata().ok()?;
    #[cfg(windows)]
    let link = {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    };
    #[cfg(not(windows))]
    let link = meta.file_type().is_symlink();
    if !link {
        return Some((canon_dir.join(entry.file_name()), meta));
    }
    let canon = std::fs::canonicalize(entry.path()).ok()?;
    let meta = std::fs::metadata(&canon).ok()?;
    Some((canon, meta))
}

/// Read ONE level of `dir` (canonicalized first): hidden names and OS junk skipped,
/// dirs-then-files each natural-sorted, capped at `cap` entries (`truncated` reports the
/// cut). `keep` names one child that stays listed even when the cap would cut it (the
/// sidebar passes the next segment of the file it is revealing). Entries whose canonical
/// path escapes the listed directory — symlinks pointing outside it — are dropped here so
/// nothing downstream can grant them (the `list_sibling_images` containment rule). A link that
/// `open_link` refuses is kept without being followed.
fn scan_dir_keeping(
    app_name: &str,
    dir: &str,
    cap: usize,
    keep: Option<&str>,
    open_link: &dyn Fn(&Path) -> bool,
) -> Result<(Vec<RawEntry>, bool), WorkspaceError> {
    let canon_dir = std::fs::canonicalize(dir).map_err(|e| fs_io_error(app_name, dir, e))?;
    if !canon_dir.is_dir() {
        return Err(WorkspaceError::FileNotFound(format!("not a folder: {dir}")));
    }
    let read = std::fs::read_dir(&canon_dir).map_err(|e| fs_io_error(app_name, dir, e))?;
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in read.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || JUNK_NAMES.contains(&name.to_ascii_lowercase().as_str()) {
            continue;
        }
        if entry.file_type().is_ok_and(|kind| kind.is_symlink()) && !open_link(&entry.path()) {
            files.push(RawEntry {
                name,
                is_dir: false,
                canon: entry.path(),
                modified: None,
                size: None,
                closed_link: true,
            });
            continue;
        }
        let Some((canon, meta)) = resolve_entry(&entry, &canon_dir) else {
            continue;
        };
        // Canonical containment: a link is followed, so without this check a symlink in the
        // folder pointing elsewhere on disk would surface — and, once opened, be readable —
        // for a file outside the folder the user actually listed. Dropped entries never reach
        // `finish_listing`, so they are never shown.
        if !canon.starts_with(&canon_dir) {
            continue;
        }
        // A link that resolves to the listed folder itself (Windows' legacy
        // `AppData\Local\Application Data` junction, or `ln -s . loop`) would be returned
        // with the folder's own path: an expanded folder would then contain itself, and
        // the tree would recurse without end.
        if canon == canon_dir {
            continue;
        }
        let is_dir = meta.is_dir();
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64);
        let raw = RawEntry {
            name,
            is_dir,
            canon,
            modified,
            size: (!is_dir).then_some(meta.len() as i64),
            closed_link: false,
        };
        if is_dir {
            dirs.push(raw);
        } else {
            files.push(raw);
        }
    }
    dirs.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    files.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    let truncated = dirs.len() + files.len() > cap;
    let mut all = dirs;
    all.extend(files);
    // The kept child is appended after the cut rather than swapped in for an entry. Every
    // entry that survives the cut sorts before it (its index is past `cap`), so the result
    // stays in listing order; a dir can only sit past the cap when every kept entry is a dir,
    // so the dirs-then-files grouping holds too. At most `cap + 1` entries are returned, and
    // without a kept child the cut is unchanged.
    let kept = child_name(keep)
        .and_then(|name| all.iter().position(|e| e.name == name))
        .filter(|&i| i >= cap)
        .map(|i| all.remove(i));
    all.truncate(cap);
    all.extend(kept);
    Ok((all, truncated))
}

/// Turn raw entries into the wire shape. Every entry carries its bare canonical path and no grant;
/// `kind` is the format for a supported file, `"other"` for anything the backend cannot open.
fn finish_listing(
    dir: &str,
    raws: Vec<RawEntry>,
    truncated: bool,
    docs: &dyn DocumentBackend,
) -> ExplorerListing {
    let mut entries = Vec::with_capacity(raws.len());
    for raw in raws {
        let kind = if raw.is_dir {
            "dir"
        } else if raw.closed_link {
            "other"
        } else {
            match docs.format_of(&path_to_string(&raw.canon)) {
                "unknown" | "other" => "other",
                supported => supported,
            }
        };
        let path = entry_path(dir, &raw.name, path_to_string(&raw.canon));
        entries.push(ExplorerEntry {
            name: raw.name,
            kind: kind.to_string(),
            modified: raw.modified,
            size: raw.size,
            path,
        });
    }
    ExplorerListing { entries, truncated }
}

/// List one level of a directory for the explorer tree. Listing grants nothing: every entry is a
/// bare canonical path, and a supported file gets its read grant only when the user opens it
/// through [`explorer_open_file`] (see the module doc). `keep` is the NAME of one child to list
/// even past the cap (see `scan_dir_keeping`). A network `dir` must be at or above a granted file
/// (see the module doc).
///
/// `on_timing` receives the JSON detail record for the listing (entry count, truncation and
/// duration) so the host can log it.
pub fn explorer_list_dir(
    app_name: &str,
    db: &Db,
    grants: &dyn PathGrants,
    docs: &dyn DocumentBackend,
    dir: &str,
    keep: Option<&str>,
    on_timing: &dyn Fn(&str),
) -> Result<ExplorerListing, WorkspaceError> {
    require_opened_folder(db, grants, dir)?;
    require_open_links(db, grants, dir)?;
    let started = std::time::Instant::now();
    let open_link = |link: &Path| open_links(db, grants, link);
    let (raws, truncated) =
        scan_dir_keeping(app_name, dir, LIST_DIR_CAP, child_name(keep), &open_link)?;
    let listing = finish_listing(dir, raws, truncated, docs);
    on_timing(
        &serde_json::json!({
            "entries": listing.entries.len(),
            "truncated": listing.truncated,
            "durationMs": started.elapsed().as_millis() as u64,
        })
        .to_string(),
    );
    Ok(listing)
}

/// Grant read access to one file the user opened from the explorer and return the granted path,
/// which is the path every later read uses. Only a regular file of a supported format qualifies;
/// anything else is refused before a grant is minted. The path is canonicalized first, so the grant
/// covers the same real file the listing showed.
pub fn explorer_open_file(
    app_name: &str,
    db: &Db,
    grants: &dyn PathGrants,
    docs: &dyn DocumentBackend,
    path: &str,
) -> Result<String, WorkspaceError> {
    require_in_opened_folder(db, grants, path)?;
    require_open_links(db, grants, path)?;
    let canon = std::fs::canonicalize(path).map_err(|e| fs_io_error(app_name, path, e))?;
    if !canon.is_file() {
        return Err(WorkspaceError::FileNotFound(format!("not a file: {path}")));
    }
    if matches!(docs.format_of(&path_to_string(&canon)), "unknown" | "other") {
        return Err(WorkspaceError::UnsupportedFormat(path.to_string()));
    }
    grants
        .grant_existing_file_path(&canon)
        .map_err(broker_error)
}

/// Watch a folder for changes; the host's watcher emits the change event carrying the string
/// passed here after its debounce. Idempotent on the canonical dir; the host caps concurrent
/// watches.
pub fn explorer_watch_dir(
    app_name: &str,
    db: &Db,
    grants: &dyn PathGrants,
    watcher: &dyn WorkspaceWatcher,
    dir: &str,
) -> Result<(), WorkspaceError> {
    require_opened_folder(db, grants, dir)?;
    require_open_links(db, grants, dir)?;
    let canon = std::fs::canonicalize(dir).map_err(|e| fs_io_error(app_name, dir, e))?;
    if !canon.is_dir() {
        return Err(WorkspaceError::FileNotFound(format!("not a folder: {dir}")));
    }
    watcher
        .watch_dir(&canon, dir)
        .map_err(WorkspaceError::Watch)
}

/// Stop watching a folder. Idempotent: unwatching an unwatched (or deleted) folder is a no-op, so
/// the frontend can fire this on collapse without tracking state.
pub fn explorer_unwatch_dir(
    db: &Db,
    grants: &dyn PathGrants,
    watcher: &dyn WorkspaceWatcher,
    dir: &str,
) {
    // The watch is keyed by the canonical dir string, but the folder may have been deleted since
    // it was armed: pass the raw string too so the entry is found either way. A network folder
    // that is not open (any more) is never looked at; its raw string still stops the watch.
    let mut keys = vec![dir.to_string()];
    if require_opened_folder(db, grants, dir).is_ok() && require_open_links(db, grants, dir).is_ok()
    {
        if let Ok(canon) = std::fs::canonicalize(dir) {
            keys.insert(0, path_to_string(&canon));
        }
    }
    watcher.unwatch_dirs(&keys);
}

/// Reveal a folder or an unsupported file in the OS file manager. No grant is required: this only
/// *displays* the path in Finder/Explorer, it reads no file content. Canonicalize still runs so
/// the revealed path is the real, unambiguous one. A network path must lie directly in an opened
/// folder (see the module doc).
pub fn explorer_reveal(
    app_name: &str,
    db: &Db,
    grants: &dyn PathGrants,
    path: &str,
) -> Result<(), WorkspaceError> {
    require_in_opened_folder(db, grants, path)?;
    require_open_links(db, grants, path)?;
    let canon = std::fs::canonicalize(path).map_err(|e| fs_io_error(app_name, path, e))?;
    // Selects the item in its parent window (a folder too); the scope is the one path.
    let scope = rightkit_child_process::reveal::PathScope::new([&canon])
        .map_err(|e| WorkspaceError::Other(e.to_string()))?;
    rightkit_child_process::reveal::reveal(&canon, &scope)
        .map_err(|e| WorkspaceError::Other(e.to_string()))
}

#[cfg(test)]
mod network_folder_tests {
    use super::*;
    use crate::documents::{FileFingerprint, RawDocument, WriteDocumentResult};
    use crate::folder_search::{run_folder_search, FolderSearchRequest};
    use crate::grants::authorize_existing_for_read;
    #[cfg(unix)]
    use crate::library::list_pins;
    use crate::library::toggle_pin_dir;
    use crate::path_text::text_below;
    use std::cell::RefCell;

    const GRANTED: &str = r"\\server\share\docs\a.md";

    /// Grants by text: the named files and nothing else.
    struct Grants(&'static [&'static str]);

    impl PathGrants for Grants {
        fn normalize_existing_file(&self, _: &str) -> Result<PathBuf, String> {
            unimplemented!()
        }
        fn path_to_string(&self, path: &Path) -> String {
            path_to_string(path)
        }
        fn require_granted_normalized(&self, _: &Path, _: &str) -> Result<(), String> {
            unimplemented!()
        }
        fn require_existing_file(&self, _: &str) -> Result<String, String> {
            unimplemented!()
        }
        fn require_write_target(&self, _: &str) -> Result<String, String> {
            unimplemented!()
        }
        fn record_write_target(&self, _: &Path) -> Result<(), String> {
            unimplemented!()
        }
        fn grant_existing_file_path(&self, path: &Path) -> Result<String, String> {
            Ok(path_to_string(path))
        }
        fn register_known_stored_path(&self, _: &str) -> Result<String, String> {
            unimplemented!()
        }
        fn grant_stream_token(&self, _: &str) -> Result<String, String> {
            unimplemented!()
        }
        fn revoke_path(&self, _: &str) -> Result<(), String> {
            unimplemented!()
        }
        fn granted_at_or_above_by_text(&self, path: &str) -> bool {
            self.0.iter().any(|granted| {
                read_text(granted).1 == read_text(path).1 || text_below(path, granted).is_some()
            })
        }
    }

    /// Knows Markdown by name; the listing asks for nothing else.
    struct Docs;

    impl DocumentBackend for Docs {
        fn format_of(&self, path: &str) -> &'static str {
            if path.ends_with(".md") {
                "md"
            } else {
                "unknown"
            }
        }
        fn read(&self, _: &str) -> Result<RawDocument, String> {
            unimplemented!()
        }
        fn write(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: Option<&str>,
        ) -> Result<WriteDocumentResult, String> {
            unimplemented!()
        }
        fn write_bytes(&self, _: &str, _: &str) -> Result<(), String> {
            unimplemented!()
        }
        fn write_raw_bytes(&self, _: &str, _: &[u8]) -> Result<(), String> {
            unimplemented!()
        }
        fn copy_document(&self, _: &str, _: &str) -> Result<(), String> {
            unimplemented!()
        }
        fn fingerprint(&self, _: &str) -> Result<FileFingerprint, String> {
            unimplemented!()
        }
    }

    #[derive(Default)]
    struct Watcher {
        watched: RefCell<Vec<String>>,
        unwatched: RefCell<Vec<String>>,
    }

    impl WorkspaceWatcher for Watcher {
        fn watch_files(&self, _: &[String]) -> Result<(), String> {
            unimplemented!()
        }
        fn clear_files(&self) {
            unimplemented!()
        }
        fn watch_dir(&self, _: &Path, display_dir: &str) -> Result<(), String> {
            self.watched.borrow_mut().push(display_dir.to_string());
            Ok(())
        }
        fn unwatch_dirs(&self, keys: &[String]) {
            self.unwatched.borrow_mut().extend_from_slice(keys);
        }
    }

    fn denied<T>(result: Result<T, WorkspaceError>) -> bool {
        matches!(result, Err(WorkspaceError::BrokerDenied(_)))
    }

    fn store() -> (tempfile::TempDir, Db) {
        let temp = tempfile::tempdir().unwrap();
        let (db, _) = Db::open_path(&temp.path().join("w.db")).unwrap();
        (temp, db)
    }

    #[test]
    fn a_pinned_network_folder_opens_what_is_below_it_and_unpins_by_text() {
        let (_temp, db) = store();
        let grants = Grants(&[]);
        let pin = |path| toggle_pin_dir(&db, &grants, "App", path, "docs");
        assert!(denied(pin(r"\\gone\share\docs")));
        db.toggle_pin_dir(r"\\gone\share\docs", "docs").unwrap();
        let below = r"\\gone\share\docs\sub";
        assert!(require_opened_folder(&db, &grants, below).is_ok());
        let beside = r"\\gone\share\docs2";
        assert!(denied(require_opened_folder(&db, &grants, beside)));
        assert!(!pin("//gone/share/docs/").unwrap());
        assert!(denied(require_opened_folder(&db, &grants, below)));
    }

    #[cfg(unix)]
    #[test]
    fn a_pin_behind_a_new_link_to_another_computer_is_left_out() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        let (_store, db) = store();
        let (kept, link) = (root.join("kept"), root.join("link"));
        std::fs::create_dir(&kept).unwrap();
        // By its text the link names a share; here it leads to the folder, so following it would work.
        std::os::unix::fs::symlink(format!("/{}", kept.display()), &link).unwrap();
        for dir in [&kept, &link] {
            db.toggle_pin_dir(dir.to_str().unwrap(), "docs").unwrap();
        }
        let pins = list_pins(&db, &Grants(&[])).unwrap();
        let paths: Vec<&str> = pins.iter().map(|pin| pin.path.as_str()).collect();
        assert_eq!(paths, [kept.to_str().unwrap()]);
    }

    #[test]
    fn a_search_of_an_unopened_network_folder_is_refused_before_the_disk() {
        let (_temp, db) = store();
        let request = FolderSearchRequest {
            root: r"\\evil\share".into(),
            query: "x".into(),
            match_case: false,
            whole_word: false,
            pattern: false,
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let searched = run_folder_search(&request, &db, &Grants(&[]), &cancel, &mut |_| true);
        assert!(denied(searched));
    }

    #[test]
    fn a_local_folder_is_searched_without_asking_the_host_for_a_file() {
        // `Grants::normalize_existing_file` panics; a real host refuses a folder there.
        let (_temp, db) = store();
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("a.md"), "one needle").unwrap();
        std::fs::write(folder.path().join("b.md"), "nothing").unwrap();
        let request = FolderSearchRequest {
            root: folder.path().to_str().unwrap().into(),
            query: "needle".into(),
            match_case: false,
            whole_word: false,
            pattern: false,
        };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let mut hits = Vec::new();
        run_folder_search(&request, &db, &Grants(&[]), &cancel, &mut |batch| {
            hits.extend(batch.hits);
            true
        })
        .unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].path.ends_with("a.md"));
    }

    #[test]
    fn an_unopened_network_file_is_not_authorized_for_reading_before_the_disk() {
        // `Grants::normalize_existing_file` panics, so reaching the disk step fails the test.
        let error = authorize_existing_for_read(r"\\evil\share\a.md", &Grants(&[GRANTED]))
            .expect_err("refused");
        assert!(error.contains("not authorized"), "{error}");
    }

    #[test]
    fn a_folder_swapped_for_a_link_after_the_listing_opens_as_the_file_it_leads_to() {
        let (_temp, db) = store();
        let root = tempfile::tempdir().unwrap();
        let (listed, outside) = (root.path().join("listed"), root.path().join("outside"));
        for dir in [&listed.join("sub"), &outside] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("a.md"), "text").unwrap();
        }
        let open = |path: &Path| {
            explorer_open_file("test", &db, &Grants(&[]), &Docs, &path_to_string(path)).unwrap()
        };
        let entry = listed.join("sub").join("a.md");
        let resolved = |path: &Path| path_to_string(&std::fs::canonicalize(path).unwrap());
        assert_eq!(open(&entry), resolved(&entry));

        std::fs::remove_dir_all(listed.join("sub")).unwrap();
        explorer_tests::link_dir(&outside, &listed.join("sub"));

        // The grant names the file really opened, never the listed path that now leads elsewhere.
        assert_eq!(open(&entry), resolved(&outside.join("a.md")));
    }

    #[test]
    fn unopened_network_paths_are_refused_before_the_disk() {
        let grants = Grants(&[GRANTED]);
        let watcher = Watcher::default();
        let (_temp, db) = store();
        for dir in [
            r"\\evil\share",
            "//evil/share",
            r"\/evil/share",
            r"/\evil\share",
            r"\\?\UNC\evil\share",
            "//?/UNC/evil/share",
            "//?/C:/../UNC/evil/share",
            r"\\?\::{208D2C60-3AEA-1069-A2D7-08002B30309D}\\\evil\share",
            r"\??\UNC\evil\share",
            r"\\.\pipe\x",
            r"\\server\share\docs2",
            r"\\server\share\docs\sub",
            r"\\server\share\docs\..",
            r"\\server\share\docs\.. \docs",
            r"\\",
        ] {
            let file = format!(r"{dir}\b.md");
            let listed = explorer_list_dir("App", &db, &grants, &Docs, dir, None, &|_| {});
            assert!(denied(listed), "list {dir}");
            let watched = explorer_watch_dir("App", &db, &grants, &watcher, dir);
            assert!(denied(watched), "watch {dir}");
            let opened = explorer_open_file("App", &db, &grants, &Docs, &file);
            assert!(denied(opened), "open {file}");
            assert!(
                denied(explorer_reveal("App", &db, &grants, &file)),
                "reveal {file}"
            );
            explorer_unwatch_dir(&db, &grants, &watcher, dir);
            assert_eq!(watcher.unwatched.take(), [dir], "unwatch {dir}");
        }
        assert!(watcher.watched.borrow().is_empty());
    }

    #[test]
    fn the_folders_of_a_granted_network_file_pass_the_text_check() {
        let grants = Grants(&[GRANTED]);
        let (_temp, db) = store();
        for dir in [
            r"\\server\share\docs",
            "//server/share/docs/",
            r"\\?\UNC\server\share\docs",
            r"\\server\share",
        ] {
            assert!(require_opened_folder(&db, &grants, dir).is_ok(), "{dir}");
        }
        for item in [
            GRANTED,
            r"\\server\share\docs\b.md",
            r"\\server\share\other.md",
        ] {
            assert!(
                require_in_opened_folder(&db, &grants, item).is_ok(),
                "{item}"
            );
        }
    }

    #[test]
    fn the_users_own_folders_on_a_share_pass_with_what_they_hold() {
        let own = [r"\\files\home\ann\Documents".to_string()];
        assert!(within(&own, "//files/home/ann/Documents"));
        assert!(within(&own, r"\\files\home\ann\Documents\2026\q3"));
        for other in [r"\\files\home\ann", r"\\files\home\ann\Documents2"] {
            assert!(!within(&own, other), "{other}");
        }
    }

    #[test]
    fn an_entry_of_a_mapped_drive_keeps_the_drive() {
        let real = r"\\server\share\sub".to_string();
        let mapped = entry_path("Z:", "sub", real.clone());
        assert!(
            mapped.starts_with("Z:") && mapped.ends_with("sub"),
            "{mapped}"
        );
        assert_eq!(entry_path(r"\\server\share", "sub", real.clone()), real);
        assert_eq!(entry_path("/tmp", "sub", "/tmp/sub".into()), "/tmp/sub");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_an_unopened_share_is_listed_but_leads_nowhere() {
        let temp = tempfile::tempdir().unwrap();
        // The listing answers real paths, and macOS keeps its temporary folder behind a link.
        let root = std::fs::canonicalize(temp.path()).unwrap();
        std::os::unix::fs::symlink("//evil/share/x.md", root.join("x.md")).unwrap();
        std::os::unix::fs::symlink("//evil/share", root.join("team")).unwrap();
        let (_store, db) = store();
        let grants = Grants(&[GRANTED]);
        let text = |path: PathBuf| path.to_string_lossy().into_owned();
        let dir = text(root.clone());
        let listing = explorer_list_dir("App", &db, &grants, &Docs, &dir, None, &|_| {}).unwrap();
        let rows: Vec<(&str, &str)> = listing
            .entries
            .iter()
            .map(|e| (e.path.as_str(), e.kind.as_str()))
            .collect();
        let (team, file) = (text(root.join("team")), text(root.join("x.md")));
        assert_eq!(rows, [(team.as_str(), "other"), (file.as_str(), "other")]);

        let opened = explorer_open_file("App", &db, &grants, &Docs, &file);
        assert!(denied(opened));
        assert!(denied(explorer_reveal("App", &db, &grants, &team)));
        let listed = explorer_list_dir("App", &db, &grants, &Docs, &team, None, &|_| {});
        assert!(denied(listed));
        assert!(denied(toggle_pin_dir(&db, &grants, "App", &team, "team")));
        assert!(authorize_existing_for_read(&file, &grants).is_err());
    }

    #[test]
    fn a_local_folder_lists_as_before() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("sub")).unwrap();
        std::fs::write(temp.path().join("a.md"), "x").unwrap();
        std::fs::write(temp.path().join("b.bin"), "x").unwrap();
        let dir = temp.path().to_string_lossy().into_owned();
        let (_store, db) = store();
        let grants = Grants(&[]);
        let listing = explorer_list_dir("App", &db, &grants, &Docs, &dir, None, &|_| {}).unwrap();
        let rows: Vec<(&str, &str)> = listing
            .entries
            .iter()
            .map(|e| (e.name.as_str(), e.kind.as_str()))
            .collect();
        assert_eq!(rows, [("sub", "dir"), ("a.md", "md"), ("b.bin", "other")]);
    }
}

#[cfg(test)]
#[path = "explorer_tests.rs"]
mod explorer_tests;
