//! Per-user registration of the host with each browser: the manifests a browser reads to find the native host.
//!
//! [`install`] takes the two bundled host manifests (`<host_name>.json` and `<host_name>.firefox.json` in a source
//! folder; either may be absent, not both), checks them with the same allowlist and lockdown parsing the host uses, and
//! writes one copy per browser with only `path` replaced by the host executable. The bundled manifests are the only
//! source of extension ids. Nothing is written unless every check passes.
//!
//! Places, per user only:
//! * macOS: `Application Support/<Google/Chrome | Chromium | BraveSoftware/Brave-Browser | Microsoft Edge>/NativeMessagingHosts`
//!   and `Application Support/Mozilla/NativeMessagingHosts`.
//! * Linux: the same browsers under the XDG config folder (`~/.config/...`), and `~/.mozilla/native-messaging-hosts`.
//! * Windows: the manifest files go to [`Locations::manifest_dir`], and the default value of
//!   `HKCU\<registry_root>\<vendor>\NativeMessagingHosts\<name>` is set to the file's path. The Firefox file is named
//!   `<name>.firefox.json` there, so it does not collide with the Chromium-family file.
//!
//! On macOS and Linux a browser whose profile folder (the parent of `NativeMessagingHosts`) is absent is skipped and
//! reported; no profile folder is ever created. Each write is atomic (a temporary file in the same folder, then a
//! rename, mode 0644 on Unix), and a target that is a symbolic link is refused before anything is written.
//!
//! [`command_line`] registers from explicit extension ids instead, for headless installs.
//!
//! [`uninstall`] and [`status`] only touch an entry whose `name` is the host name and whose `path` is the given host
//! path. Anything else is left in place and reported as [`Outcome::Foreign`].

use std::env;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::identity::{
    chromium_manifest_file, firefox_manifest_file, lockdown_from_manifests, valid_host_name,
    Allowlist, IdentityError,
};

#[path = "register_cli.rs"]
pub mod command_line;

/// The registry key that holds the vendor keys on Windows, under `HKEY_CURRENT_USER`.
pub const DEFAULT_REGISTRY_ROOT: &str = "Software";

const MAX_MANIFEST_BYTES: u64 = 16 * 1024;

/// The browsers the host is registered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserTarget {
    Chrome,
    Chromium,
    Brave,
    Edge,
    Firefox,
}

impl BrowserTarget {
    /// Every browser, in the order reports list them.
    pub const ALL: [BrowserTarget; 5] = [
        BrowserTarget::Chrome,
        BrowserTarget::Chromium,
        BrowserTarget::Brave,
        BrowserTarget::Edge,
        BrowserTarget::Firefox,
    ];

    /// A short lowercase label for reports.
    pub fn label(self) -> &'static str {
        match self {
            BrowserTarget::Chrome => "chrome",
            BrowserTarget::Chromium => "chromium",
            BrowserTarget::Brave => "brave",
            BrowserTarget::Edge => "edge",
            BrowserTarget::Firefox => "firefox",
        }
    }

    fn is_firefox(self) -> bool {
        self == BrowserTarget::Firefox
    }

    /// The manifest this browser family uses from the bundle.
    fn manifest(self, bundle: &Bundle) -> Option<&Value> {
        if self.is_firefox() {
            bundle.firefox.as_ref()
        } else {
            bundle.chromium.as_ref()
        }
    }
}

/// What happened for one browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Install: the manifest was written (on Windows, its registry value was set too).
    Written,
    /// Uninstall: our manifest file and our registry value were removed.
    Removed,
    /// Status: our manifest is in place and points at this host.
    Present,
    /// Status or uninstall: nothing of ours is registered for this browser.
    Absent,
    /// An entry of this name exists but is not ours, points at another program that is still there, or is a symbolic
    /// link. It was left untouched.
    Foreign,
    /// Install: this browser's entry could not be written. The other browsers were still done.
    Failed,
    /// macOS and Linux: the browser's profile folder is absent. Nothing was created.
    Skipped,
    /// Install: the bundle has no manifest for this browser's family.
    NotBundled,
}

impl Outcome {
    /// A short lowercase label for reports.
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Written => "written",
            Outcome::Removed => "removed",
            Outcome::Present => "present",
            Outcome::Absent => "absent",
            Outcome::Foreign => "foreign",
            Outcome::Failed => "failed",
            Outcome::Skipped => "skipped",
            Outcome::NotBundled => "not_bundled",
        }
    }
}

/// One result per browser, in [`BrowserTarget::ALL`] order.
pub type Report = Vec<(BrowserTarget, Outcome)>;

/// Where the registration goes. [`Locations::current_user`] gives the real user's folders; tests give temporary ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locations {
    /// macOS: `Application Support`. Linux: the XDG config home. The folder that holds the Chromium-family profiles.
    pub chromium_root: PathBuf,
    /// macOS: `Application Support`. Linux: the home folder. The folder that holds Firefox's `Mozilla` or `.mozilla`.
    pub firefox_root: PathBuf,
    /// Windows: the per-user folder the manifest files are written to. Unused on macOS and Linux.
    pub manifest_dir: PathBuf,
    /// Windows: the registry path under `HKEY_CURRENT_USER` that holds the vendor keys (see [`DEFAULT_REGISTRY_ROOT`]).
    pub registry_root: String,
}

impl Locations {
    /// The real user's folders: from `HOME` (and `XDG_CONFIG_HOME`, when absolute) on macOS and Linux, and from
    /// `LOCALAPPDATA` on Windows. Each variable must hold an absolute path.
    pub fn current_user() -> Result<Locations, RegisterError> {
        current_user_locations()
    }
}

/// Why a registration step was refused or failed. Carries no file contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegisterError {
    /// The home folder (or on Windows the local app data folder) is not set to an absolute path.
    NoUserFolder,
    /// Neither bundled host manifest is in the source folder.
    NoManifest,
    /// A bundled manifest failed the allowlist or lockdown checks (see [`IdentityError`]).
    Manifest(IdentityError),
    /// A bundled manifest lists a placeholder extension id.
    PlaceholderId,
    /// The host name is not a valid browser host name (lowercase letters, digits, `_` and single dots).
    BadName,
    /// The host path is not absolute.
    HostNotAbsolute,
    /// The host path is not an existing regular file.
    HostNotFile,
    /// A path is not valid UTF-8, so it cannot be written as JSON or a registry value.
    PathNotText,
    /// A manifest target is a symbolic link. Nothing was written.
    SymlinkTarget,
    /// The manifest could not be serialised.
    Json,
    /// A file operation failed. Carries the error kind only.
    Io(ErrorKind),
    /// A registry call failed with this Windows error code.
    Registry(u32),
}

impl fmt::Display for RegisterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegisterError::NoUserFolder => {
                f.write_str("the user's folder is not set to an absolute path")
            }
            RegisterError::NoManifest => {
                f.write_str("neither bundled host manifest is in the source folder")
            }
            RegisterError::Manifest(error) => {
                write!(f, "a bundled host manifest is not valid: {error}")
            }
            RegisterError::PlaceholderId => {
                f.write_str("a bundled host manifest lists a placeholder extension id")
            }
            RegisterError::BadName => f.write_str("the host name is not a valid browser host name"),
            RegisterError::HostNotAbsolute => f.write_str("the host path is not absolute"),
            RegisterError::HostNotFile => {
                f.write_str("the host path is not an existing regular file")
            }
            RegisterError::PathNotText => f.write_str("a path is not valid UTF-8"),
            RegisterError::SymlinkTarget => {
                f.write_str("a manifest target is a symbolic link; nothing was written")
            }
            RegisterError::Json => f.write_str("the manifest could not be serialised"),
            RegisterError::Io(kind) => write!(f, "a file operation failed: {kind:?}"),
            RegisterError::Registry(code) => write!(f, "a registry call failed with code {code}"),
        }
    }
}

impl std::error::Error for RegisterError {}

/// Write the registration for every browser. `source` holds the bundled manifests, `host` is the absolute path of
/// the host executable (an existing regular file). Every check runs before the first write. An entry that belongs to
/// another program is left and reported, unless the program it names is gone (this app was moved).
pub fn install(
    host_name: &str,
    source: &Path,
    host: &Path,
    locations: &Locations,
) -> Result<Report, RegisterError> {
    if !valid_name(host_name) {
        return Err(RegisterError::BadName);
    }
    let host_text = absolute_host(host)?;
    if !fs::metadata(host)
        .map_err(|_| RegisterError::HostNotFile)?
        .is_file()
    {
        return Err(RegisterError::HostNotFile);
    }
    let bundle = load_bundle(host_name, source)?;

    let mut jobs = Vec::with_capacity(BrowserTarget::ALL.len());
    for (target, slot) in plan(locations, &bundle.name)? {
        let body = target
            .manifest(&bundle)
            .map(|manifest| render(manifest, &host_text))
            .transpose()?;
        let mut foreign = false;
        if body.is_some() && slot.present() {
            refuse_symlink(&slot.file)?;
            foreign = status_entry(&slot, host_name, &host_text)? == Outcome::Foreign
                && !abandoned(&slot, host_name)?;
        }
        jobs.push((target, slot, body, foreign));
    }

    let mut report: Report = Vec::with_capacity(jobs.len());
    for (target, slot, body, foreign) in jobs {
        let outcome = match body {
            None => Outcome::NotBundled,
            Some(_) if !slot.present() => Outcome::Skipped,
            Some(_) if foreign => Outcome::Foreign,
            Some(bytes) => match write_entry(&slot, &bytes) {
                Ok(()) => Outcome::Written,
                Err(_) => Outcome::Failed,
            },
        };
        report.push((target, outcome));
    }
    Ok(report)
}

/// Remove the registration that points at `host`. Entries that are not ours are left and reported.
pub fn uninstall(
    host_name: &str,
    host: &Path,
    locations: &Locations,
) -> Result<Report, RegisterError> {
    let host_text = absolute_host(host)?;
    let mut report: Report = Vec::new();
    for (target, slot) in plan(locations, host_name)? {
        let outcome = if slot.present() {
            remove_entry(&slot, host_name, &host_text)?
        } else {
            Outcome::Skipped
        };
        report.push((target, outcome));
    }
    Ok(report)
}

/// Report, for each browser, whether the registration points at `host`. Changes nothing.
pub fn status(
    host_name: &str,
    host: &Path,
    locations: &Locations,
) -> Result<Report, RegisterError> {
    let host_text = absolute_host(host)?;
    let mut report: Report = Vec::new();
    for (target, slot) in plan(locations, host_name)? {
        let outcome = if slot.present() {
            status_entry(&slot, host_name, &host_text)?
        } else {
            Outcome::Skipped
        };
        report.push((target, outcome));
    }
    Ok(report)
}

/// How the registration for one browser is laid out on this platform.
struct Slot {
    /// The manifest file.
    file: PathBuf,
    /// macOS and Linux: the browser's profile folder. Its absence skips the browser.
    #[cfg(not(windows))]
    profile: PathBuf,
    /// Windows: the registry key whose default value names `file`.
    #[cfg(windows)]
    subkey: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FileState {
    Absent,
    Ours,
    Foreign,
}

impl Slot {
    /// Whether the browser is present for this slot.
    #[cfg(not(windows))]
    fn present(&self) -> bool {
        self.profile.is_dir()
    }

    #[cfg(windows)]
    fn present(&self) -> bool {
        true
    }

    /// The manifest file the registry names for this browser. Always `None` on macOS and Linux: the file's place is the
    /// registration there.
    #[cfg(not(windows))]
    fn link(&self) -> Result<Option<String>, RegisterError> {
        Ok(None)
    }

    #[cfg(windows)]
    fn link(&self) -> Result<Option<String>, RegisterError> {
        registry::get_default(&self.subkey)
    }

    #[cfg(not(windows))]
    fn set_link(&self, _file: &str) -> Result<(), RegisterError> {
        Ok(())
    }

    #[cfg(windows)]
    fn set_link(&self, file: &str) -> Result<(), RegisterError> {
        registry::set_default(&self.subkey, file)
    }

    #[cfg(not(windows))]
    fn unlink(&self) -> Result<(), RegisterError> {
        Ok(())
    }

    #[cfg(windows)]
    fn unlink(&self) -> Result<(), RegisterError> {
        registry::delete_default(&self.subkey)
    }
}

/// The host name must be a browser host name: lowercase letters, digits, `_`, and dots that are neither leading,
/// trailing nor doubled.
fn valid_name(name: &str) -> bool {
    valid_host_name(name)
}

/// The registration slots for every browser, for host name `name`.
fn plan(locations: &Locations, name: &str) -> Result<Vec<(BrowserTarget, Slot)>, RegisterError> {
    if !valid_name(name) {
        return Err(RegisterError::BadName);
    }
    let mut slots = Vec::with_capacity(BrowserTarget::ALL.len());
    for target in BrowserTarget::ALL {
        slots.push((target, slot_for(locations, target, name)));
    }
    Ok(slots)
}

#[cfg(not(windows))]
fn slot_for(locations: &Locations, target: BrowserTarget, name: &str) -> Slot {
    let profile = profile_dir(target, locations);
    // Firefox on Linux names its folder differently from every other browser and platform.
    let folder = if target.is_firefox() && cfg!(not(target_os = "macos")) {
        "native-messaging-hosts"
    } else {
        "NativeMessagingHosts"
    };
    let file = profile.join(folder).join(format!("{name}.json"));
    Slot { file, profile }
}

#[cfg(windows)]
fn slot_for(locations: &Locations, target: BrowserTarget, name: &str) -> Slot {
    let file_name = if target.is_firefox() {
        format!("{name}.firefox.json")
    } else {
        format!("{name}.json")
    };
    let subkey = format!(
        "{}\\{}\\NativeMessagingHosts\\{name}",
        locations.registry_root,
        vendor(target)
    );
    Slot {
        file: locations.manifest_dir.join(file_name),
        subkey,
    }
}

/// The profile folder of a browser on macOS. Its parent-level folder is the one the browser creates.
#[cfg(target_os = "macos")]
fn profile_dir(target: BrowserTarget, locations: &Locations) -> PathBuf {
    match target {
        BrowserTarget::Chrome => locations.chromium_root.join("Google").join("Chrome"),
        BrowserTarget::Chromium => locations.chromium_root.join("Chromium"),
        BrowserTarget::Brave => locations
            .chromium_root
            .join("BraveSoftware")
            .join("Brave-Browser"),
        BrowserTarget::Edge => locations.chromium_root.join("Microsoft Edge"),
        BrowserTarget::Firefox => locations.firefox_root.join("Mozilla"),
    }
}

/// The profile folder of a browser on Linux, under the XDG config folder; Firefox has its own.
#[cfg(all(not(windows), not(target_os = "macos")))]
fn profile_dir(target: BrowserTarget, locations: &Locations) -> PathBuf {
    match target {
        BrowserTarget::Chrome => locations.chromium_root.join("google-chrome"),
        BrowserTarget::Chromium => locations.chromium_root.join("chromium"),
        BrowserTarget::Brave => locations
            .chromium_root
            .join("BraveSoftware")
            .join("Brave-Browser"),
        BrowserTarget::Edge => locations.chromium_root.join("microsoft-edge"),
        BrowserTarget::Firefox => locations.firefox_root.join(".mozilla"),
    }
}

#[cfg(windows)]
fn vendor(target: BrowserTarget) -> &'static str {
    match target {
        BrowserTarget::Chrome => "Google\\Chrome",
        BrowserTarget::Chromium => "Chromium",
        BrowserTarget::Brave => "BraveSoftware\\Brave-Browser",
        BrowserTarget::Edge => "Microsoft\\Edge",
        BrowserTarget::Firefox => "Mozilla",
    }
}

#[cfg(target_os = "macos")]
fn native_roots(home: &Path) -> (PathBuf, PathBuf) {
    let support = home.join("Library").join("Application Support");
    (support.clone(), support)
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn native_roots(home: &Path) -> (PathBuf, PathBuf) {
    let xdg = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    (config_home(home, xdg), home.to_path_buf())
}

/// `XDG_CONFIG_HOME` counts only when it is an absolute path, as the XDG specification requires.
#[cfg(all(not(windows), not(target_os = "macos")))]
fn config_home(home: &Path, xdg: Option<PathBuf>) -> PathBuf {
    xdg.filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"))
}

#[cfg(not(windows))]
fn current_user_locations() -> Result<Locations, RegisterError> {
    let home = absolute_env("HOME").ok_or(RegisterError::NoUserFolder)?;
    let (chromium_root, firefox_root) = native_roots(&home);
    Ok(Locations {
        chromium_root,
        firefox_root,
        manifest_dir: home,
        registry_root: DEFAULT_REGISTRY_ROOT.to_string(),
    })
}

#[cfg(windows)]
fn current_user_locations() -> Result<Locations, RegisterError> {
    let local = absolute_env("LOCALAPPDATA").ok_or(RegisterError::NoUserFolder)?;
    Ok(Locations {
        chromium_root: PathBuf::new(),
        firefox_root: PathBuf::new(),
        manifest_dir: local.join("native-messaging-hosts"),
        registry_root: DEFAULT_REGISTRY_ROOT.to_string(),
    })
}

fn absolute_env(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// The bundled manifests, checked. Both parsed values keep every field of the file, `rightkit_lockdown` included.
struct Bundle {
    name: String,
    chromium: Option<Value>,
    firefox: Option<Value>,
}

fn load_bundle(host_name: &str, source: &Path) -> Result<Bundle, RegisterError> {
    let chromium_text = read_optional(&source.join(chromium_manifest_file(host_name)))?;
    let firefox_text = read_optional(&source.join(firefox_manifest_file(host_name)))?;
    if chromium_text.is_none() && firefox_text.is_none() {
        return Err(RegisterError::NoManifest);
    }
    let chromium_src = chromium_text.as_deref();
    let firefox_src = firefox_text.as_deref();

    let allowlist = Allowlist::from_manifests(host_name, chromium_src, firefox_src)
        .map_err(RegisterError::Manifest)?;
    // Each file that is present must allow something by itself, so an empty family is refused too.
    if let Some(text) = chromium_src {
        Allowlist::from_manifests(host_name, Some(text), None).map_err(RegisterError::Manifest)?;
    }
    if let Some(text) = firefox_src {
        Allowlist::from_manifests(host_name, None, Some(text)).map_err(RegisterError::Manifest)?;
    }
    lockdown_from_manifests(host_name, chromium_src, firefox_src)
        .map_err(RegisterError::Manifest)?;

    let ids = allowlist
        .chromium_ids()
        .iter()
        .chain(allowlist.firefox_ids());
    for id in ids {
        if is_placeholder(id) {
            return Err(RegisterError::PlaceholderId);
        }
    }

    let chromium = chromium_src.map(parse_value).transpose()?;
    let firefox = firefox_src.map(parse_value).transpose()?;
    let name = chromium
        .as_ref()
        .or(firefox.as_ref())
        .and_then(|value| value.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or(RegisterError::Manifest(IdentityError::BadManifest))?;
    Ok(Bundle {
        name,
        chromium,
        firefox,
    })
}

fn parse_value(text: &str) -> Result<Value, RegisterError> {
    let value: Value = serde_json::from_str(text)
        .map_err(|_| RegisterError::Manifest(IdentityError::BadManifest))?;
    if value.is_object() {
        Ok(value)
    } else {
        Err(RegisterError::Manifest(IdentityError::BadManifest))
    }
}

/// An id that is only a stand-in: one repeated character, or a marker word that a template leaves in place.
fn is_placeholder(id: &str) -> bool {
    let lowered = id.to_ascii_lowercase();
    let letters: Vec<char> = lowered
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    let uniform = letters
        .first()
        .is_none_or(|first| letters.iter().all(|c| c == first));
    let markers = [
        "example",
        "placeholder",
        "replace",
        "your-",
        "todo",
        "changeme",
        "extension-id",
        "xxxx",
    ];
    uniform || markers.iter().any(|marker| lowered.contains(*marker))
}

fn read_optional(path: &Path) -> Result<Option<String>, RegisterError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(io(error)),
    };
    let mut text = String::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(io)?;
    if text.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(RegisterError::Manifest(IdentityError::BadManifest));
    }
    Ok(Some(text))
}

/// The manifest for one browser: the bundled value with `path` replaced, serialised by serde_json.
fn render(manifest: &Value, host: &str) -> Result<Vec<u8>, RegisterError> {
    let mut value = manifest.clone();
    let object = value
        .as_object_mut()
        .ok_or(RegisterError::Manifest(IdentityError::BadManifest))?;
    object.insert("path".to_string(), Value::String(host.to_string()));
    let mut out = serde_json::to_vec_pretty(&value).map_err(|_| RegisterError::Json)?;
    out.push(b'\n');
    Ok(out)
}

fn absolute_host(host: &Path) -> Result<String, RegisterError> {
    if !host.is_absolute() {
        return Err(RegisterError::HostNotAbsolute);
    }
    host.to_str()
        .map(str::to_string)
        .ok_or(RegisterError::PathNotText)
}

fn path_text(path: &Path) -> Result<&str, RegisterError> {
    path.to_str().ok_or(RegisterError::PathNotText)
}

fn io(error: std::io::Error) -> RegisterError {
    RegisterError::Io(error.kind())
}

/// Refuse a target that is a symbolic link. A missing target is fine.
fn refuse_symlink(path: &Path) -> Result<(), RegisterError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(RegisterError::SymlinkTarget),
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io(error)),
    }
}

/// Whether the entry in place names a program that no longer exists: what an app leaves behind when it is moved. The
/// entry read is the one the browser would read, which on Windows is the file the registry names.
fn abandoned(slot: &Slot, host_name: &str) -> Result<bool, RegisterError> {
    let entry = slot
        .link()?
        .map_or_else(|| slot.file.clone(), PathBuf::from);
    let text = match read_optional(&entry) {
        Ok(Some(text)) => text,
        Ok(None) => return Ok(true),
        Err(_) => return Ok(false),
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Ok(false);
    };
    let named = value.get("name").and_then(Value::as_str) == Some(host_name);
    let program = value.get("path").and_then(Value::as_str).map(Path::new);
    Ok(named
        && program.is_some_and(|program| {
            program.is_absolute()
                && matches!(fs::symlink_metadata(program), Err(error) if error.kind() == ErrorKind::NotFound)
        }))
}

/// Whether `path` is our manifest: a regular file, not a link, whose `name` is `name` and whose `path` is
/// `host`. Anything unreadable, oversize or not a JSON object is foreign.
fn file_state(path: &Path, name: &str, host: &str) -> Result<FileState, RegisterError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(FileState::Absent),
        Err(error) => return Err(io(error)),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(FileState::Foreign);
    }
    let file = File::open(path).map_err(io)?;
    let mut bytes = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Ok(FileState::Foreign);
    }
    let value: Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(_) => return Ok(FileState::Foreign),
    };
    let ours = value.get("name").and_then(Value::as_str) == Some(name)
        && value.get("path").and_then(Value::as_str) == Some(host);
    Ok(if ours {
        FileState::Ours
    } else {
        FileState::Foreign
    })
}

fn write_entry(slot: &Slot, body: &[u8]) -> Result<(), RegisterError> {
    let file = path_text(&slot.file)?;
    if let Some(parent) = slot.file.parent() {
        fs::create_dir_all(parent).map_err(io)?;
    }
    write_atomic(&slot.file, body)?;
    slot.set_link(file)
}

fn remove_entry(slot: &Slot, host_name: &str, host: &str) -> Result<Outcome, RegisterError> {
    let file = path_text(&slot.file)?;
    let state = file_state(&slot.file, host_name, host)?;
    let link = slot.link()?;
    let registered = link.as_deref() == Some(file);
    if state == FileState::Foreign || (link.is_some() && !registered) {
        return Ok(Outcome::Foreign);
    }
    if !registered && state == FileState::Absent {
        return Ok(Outcome::Absent);
    }
    if registered {
        slot.unlink()?;
    }
    if state == FileState::Ours {
        remove_file(&slot.file)?;
    }
    Ok(Outcome::Removed)
}

fn status_entry(slot: &Slot, name: &str, host: &str) -> Result<Outcome, RegisterError> {
    let file = path_text(&slot.file)?;
    let state = file_state(&slot.file, name, host)?;
    let link = slot.link()?;
    let registered = link.as_deref() == Some(file);
    if state == FileState::Foreign || (link.is_some() && !registered) {
        return Ok(Outcome::Foreign);
    }
    Ok(
        if state == FileState::Ours && (registered || !cfg!(windows)) {
            Outcome::Present
        } else {
            Outcome::Absent
        },
    )
}

fn remove_file(path: &Path) -> Result<(), RegisterError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io(error)),
    }
}

/// Write `body` to `target` through a temporary file in the same folder, then rename it over `target`.
fn write_atomic(target: &Path, body: &[u8]) -> Result<(), RegisterError> {
    let dir = target
        .parent()
        .ok_or(RegisterError::Io(ErrorKind::InvalidInput))?;
    let name = target
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(RegisterError::PathNotText)?;
    let temp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    // A temporary left by an earlier interrupted run. remove_file does not follow a link.
    remove_file(&temp)?;
    let written = write_temp(&temp, body).and_then(|()| fs::rename(&temp, target).map_err(io));
    if let Err(error) = written {
        remove_file(&temp)?;
        return Err(error);
    }
    Ok(())
}

fn write_temp(path: &Path, body: &[u8]) -> Result<(), RegisterError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o644);
    }
    let mut file = options.open(path).map_err(io)?;
    file.write_all(body).map_err(io)?;
    file.sync_all().map_err(io)?;
    set_mode(path)
}

#[cfg(unix)]
fn set_mode(path: &Path) -> Result<(), RegisterError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o644)).map_err(io)
}

#[cfg(not(unix))]
fn set_mode(_path: &Path) -> Result<(), RegisterError> {
    Ok(())
}

/// The default value of a key under `HKEY_CURRENT_USER`, through the safe `windows-registry` crate.
#[cfg(windows)]
mod registry {
    use windows_registry::CURRENT_USER;

    use super::RegisterError;

    /// `HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)`.
    const NOT_FOUND: u32 = 0x8007_0002;
    /// The name of a key's default value.
    const DEFAULT: &str = "";

    /// The value, or this module's error with the call's code. `windows_registry` keeps its error type private, so it is
    /// never named here.
    fn checked<T>(result: windows_registry::Result<T>) -> Result<T, RegisterError> {
        result.map_err(|error| {
            RegisterError::Registry(u32::from_ne_bytes(error.code().0.to_ne_bytes()))
        })
    }

    fn found<T>(result: windows_registry::Result<T>) -> Result<Option<T>, RegisterError> {
        match checked(result) {
            Ok(value) => Ok(Some(value)),
            Err(RegisterError::Registry(NOT_FOUND)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Set the default value of `HKCU\<subkey>` to `value`, creating the key if needed.
    pub fn set_default(subkey: &str, value: &str) -> Result<(), RegisterError> {
        checked(
            CURRENT_USER
                .create(subkey)
                .and_then(|key| key.set_string(DEFAULT, value)),
        )
    }

    /// The default value of `HKCU\<subkey>`. `None` when the key or the value is absent. A value that is not text is an
    /// error, so an entry that is not ours is never taken for ours.
    pub fn get_default(subkey: &str) -> Result<Option<String>, RegisterError> {
        let Some(key) = found(CURRENT_USER.open(subkey))? else {
            return Ok(None);
        };
        found(key.get_string(DEFAULT))
    }

    /// Delete the default value of `HKCU\<subkey>`. An absent key or value is not an error.
    pub fn delete_default(subkey: &str) -> Result<(), RegisterError> {
        let opened = CURRENT_USER.options().read().write().open(subkey);
        let Some(key) = found(opened)? else {
            return Ok(());
        };
        found(key.remove_value(DEFAULT)).map(|_| ())
    }

    /// Remove the whole tree under `HKCU\<subkey>`. Used only to clean up the registry test's throwaway key.
    #[cfg(test)]
    pub fn delete_tree(subkey: &str) -> Result<(), RegisterError> {
        found(CURRENT_USER.remove_tree(subkey)).map(|_| ())
    }
}

#[cfg(test)]
#[path = "register_tests.rs"]
mod tests;
