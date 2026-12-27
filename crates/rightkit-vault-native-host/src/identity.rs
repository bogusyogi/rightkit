//! Who started the host, and whether that extension is allowed.
//!
//! The browser starts the host with the calling extension named on the command line:
//! * Chromium family (Chrome, Edge, Brave): `chrome-extension://<32 letters a to p>/`, and on Windows also
//!   `--parent-window=<digits>`.
//! * Firefox: the host manifest's path, then the extension id.
//!
//! The allowlist is read from the native-messaging host manifests installed next to the executable: `allowed_origins`
//! of [`chromium_manifest_file`] and `allowed_extensions` of [`firefox_manifest_file`] for the app's host name. Those
//! are the same lists the browser itself enforces, so there is one source. An entry that is not an exact id (a wildcard,
//! a path, the wrong length) makes the whole manifest bad, and an empty allowlist admits nobody: both fail closed.
//!
//! A caller is admitted by browser and id together. A Chromium id in the Firefox list does not admit a Chromium
//! caller, and the reverse.
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::upstream::LockdownTarget;

const MAX_HOST_NAME_BYTES: usize = 128;

/// Whether `name` is a valid native-messaging host name (`[a-z0-9_.]+`, no leading/trailing/doubled dot).
pub fn valid_host_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_HOST_NAME_BYTES
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
}

/// The Chromium-family host manifest filename for `host_name`, next to the executable.
pub fn chromium_manifest_file(host_name: &str) -> String {
    format!("{host_name}.json")
}

/// The Firefox host manifest filename for `host_name`, next to the executable.
pub fn firefox_manifest_file(host_name: &str) -> String {
    format!("{host_name}.firefox.json")
}

pub(crate) const CHROMIUM_ORIGIN_PREFIX: &str = "chrome-extension://";
const MAX_MANIFEST_BYTES: u64 = 16 * 1024;
pub(crate) const MAX_ENTRIES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Browser {
    Chromium,
    Firefox,
}

/// The extension the browser says started the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller {
    pub browser: Browser,
    pub extension_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityError {
    /// No command-line argument names a caller.
    NoCaller,
    /// The command line is not what a browser sends.
    Malformed,
    /// Well formed, and not on the allowlist.
    NotAllowed,
    /// Neither host manifest could be read.
    NoManifest,
    /// A manifest is unreadable, too large, names another host, or lists something that is not an exact id.
    BadManifest,
    /// The manifests list no extension at all.
    EmptyAllowlist,
}

impl fmt::Display for IdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            IdentityError::NoCaller => "no calling extension was named",
            IdentityError::Malformed => {
                "the calling extension was not named the way a browser names it"
            }
            IdentityError::NotAllowed => "the calling extension is not on the allowlist",
            IdentityError::NoManifest => "no host manifest was found next to the executable",
            IdentityError::BadManifest => "a host manifest is not valid",
            IdentityError::EmptyAllowlist => "the host manifests allow no extension",
        })
    }
}

impl std::error::Error for IdentityError {}

pub(crate) fn is_chromium_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

pub(crate) fn is_firefox_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'@' | b'.' | b'_' | b'-' | b'{' | b'}')
        })
}

/// Read the caller out of the command line (without the program name).
pub fn parse_caller(args: &[String]) -> Result<Caller, IdentityError> {
    let first = args.first().ok_or(IdentityError::NoCaller)?;
    if let Some(rest) = first.strip_prefix(CHROMIUM_ORIGIN_PREFIX) {
        let id = rest.strip_suffix('/').ok_or(IdentityError::Malformed)?;
        if !is_chromium_id(id) {
            return Err(IdentityError::Malformed);
        }
        for extra in args.iter().skip(1) {
            let window = extra
                .strip_prefix("--parent-window=")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            if !window {
                return Err(IdentityError::Malformed);
            }
        }
        return Ok(Caller {
            browser: Browser::Chromium,
            extension_id: id.to_string(),
        });
    }
    match args {
        [_manifest_path, id] if is_firefox_id(id) => Ok(Caller {
            browser: Browser::Firefox,
            extension_id: id.clone(),
        }),
        _ => Err(IdentityError::Malformed),
    }
}

/// The extensions that may use this host.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Allowlist {
    chromium: Vec<String>,
    firefox: Vec<String>,
}

#[derive(Deserialize)]
struct NativeManifest {
    name: String,
    #[serde(default)]
    allowed_origins: Vec<String>,
    #[serde(default)]
    allowed_extensions: Vec<String>,
    /// Where the lockdown question goes (see [`LockdownTarget`]). Absent: the host cannot ask and answers locked.
    #[serde(default)]
    rightkit_lockdown: Option<ManifestLockdown>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestLockdown {
    service: String,
    app: String,
    method: String,
}

fn parse_manifest(text: &str, host_name: &str) -> Result<NativeManifest, IdentityError> {
    if !valid_host_name(host_name) {
        return Err(IdentityError::BadManifest);
    }
    let manifest: NativeManifest =
        serde_json::from_str(text).map_err(|_| IdentityError::BadManifest)?;
    if manifest.name == host_name {
        Ok(manifest)
    } else {
        Err(IdentityError::BadManifest)
    }
}

impl Allowlist {
    /// Build from the text of the Chromium manifest and of the Firefox manifest, whichever are installed, requiring
    /// each manifest's `name` to equal `host_name`.
    pub fn from_manifests(
        host_name: &str,
        chromium: Option<&str>,
        firefox: Option<&str>,
    ) -> Result<Allowlist, IdentityError> {
        if !valid_host_name(host_name) {
            return Err(IdentityError::BadManifest);
        }
        if chromium.is_none() && firefox.is_none() {
            return Err(IdentityError::NoManifest);
        }
        let mut list = Allowlist::default();
        if let Some(text) = chromium {
            for origin in parse_manifest(text, host_name)?.allowed_origins {
                let id = origin
                    .strip_prefix(CHROMIUM_ORIGIN_PREFIX)
                    .and_then(|rest| rest.strip_suffix('/'))
                    .filter(|id| is_chromium_id(id))
                    .ok_or(IdentityError::BadManifest)?;
                list.chromium.push(id.to_string());
            }
        }
        if let Some(text) = firefox {
            for id in parse_manifest(text, host_name)?.allowed_extensions {
                if !is_firefox_id(&id) {
                    return Err(IdentityError::BadManifest);
                }
                list.firefox.push(id);
            }
        }
        let total = list.chromium.len() + list.firefox.len();
        if total == 0 {
            return Err(IdentityError::EmptyAllowlist);
        }
        if total > MAX_ENTRIES {
            return Err(IdentityError::BadManifest);
        }
        Ok(list)
    }

    /// Whether `caller` is exactly one of the listed extensions of its own browser family.
    pub fn admits(&self, caller: &Caller) -> bool {
        let list = match caller.browser {
            Browser::Chromium => &self.chromium,
            Browser::Firefox => &self.firefox,
        };
        list.contains(&caller.extension_id)
    }
}

impl Allowlist {
    /// The Chromium-family ids on the list, without the origin wrapper (32 letters a to p each).
    pub fn chromium_ids(&self) -> &[String] {
        &self.chromium
    }

    /// The Firefox add-on ids on the list, as `allowed_extensions` wrote them.
    pub fn firefox_ids(&self) -> &[String] {
        &self.firefox
    }
}

/// The lockdown target the manifests name in `rightkit_lockdown` (`service`, `app`, `method`), if any. A malformed target
/// is a bad manifest; two manifests that both name one must name the same; neither naming one is `None`.
pub fn lockdown_from_manifests(
    host_name: &str,
    chromium: Option<&str>,
    firefox: Option<&str>,
) -> Result<Option<LockdownTarget>, IdentityError> {
    if !valid_host_name(host_name) {
        return Err(IdentityError::BadManifest);
    }
    let mut found: Option<LockdownTarget> = None;
    for text in [chromium, firefox].into_iter().flatten() {
        let Some(named) = parse_manifest(text, host_name)?.rightkit_lockdown else {
            continue;
        };
        let target = LockdownTarget::new(&named.service, &named.app, &named.method)
            .ok_or(IdentityError::BadManifest)?;
        if found.as_ref().is_some_and(|earlier| *earlier != target) {
            return Err(IdentityError::BadManifest);
        }
        found = Some(target);
    }
    Ok(found)
}

fn read_manifest(path: &Path) -> Result<Option<String>, IdentityError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(IdentityError::BadManifest),
    };
    let mut text = String::new();
    file.take(MAX_MANIFEST_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| IdentityError::BadManifest)?;
    if text.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(IdentityError::BadManifest);
    }
    Ok(Some(text))
}

/// The folder that holds the host manifests of a program in `program_dir`. A packaged macOS app keeps them in the
/// bundle's `Contents/Resources`, where the app's signature seals them; everywhere else they are beside the program.
pub fn manifest_dir(program_dir: &Path) -> PathBuf {
    match program_dir.parent() {
        Some(contents) if program_dir.ends_with("Contents/MacOS") => contents.join("Resources"),
        _ => program_dir.to_path_buf(),
    }
}

/// Read the allowlist from the manifests for `host_name` in `dir`, the directory of the host executable.
pub fn load_allowlist(dir: &Path, host_name: &str) -> Result<Allowlist, IdentityError> {
    if !valid_host_name(host_name) {
        return Err(IdentityError::BadManifest);
    }
    let chromium = read_manifest(&dir.join(chromium_manifest_file(host_name)))?;
    let firefox = read_manifest(&dir.join(firefox_manifest_file(host_name)))?;
    Allowlist::from_manifests(host_name, chromium.as_deref(), firefox.as_deref())
}

/// Read the lockdown target from the manifests for `host_name` in `dir`, the directory of the host executable.
pub fn load_lockdown(dir: &Path, host_name: &str) -> Result<Option<LockdownTarget>, IdentityError> {
    if !valid_host_name(host_name) {
        return Err(IdentityError::BadManifest);
    }
    let chromium = read_manifest(&dir.join(chromium_manifest_file(host_name)))?;
    let firefox = read_manifest(&dir.join(firefox_manifest_file(host_name)))?;
    lockdown_from_manifests(host_name, chromium.as_deref(), firefox.as_deref())
}

/// Parse the caller and require the allowlist to admit it.
pub fn admit(args: &[String], allowlist: &Allowlist) -> Result<Caller, IdentityError> {
    let caller = parse_caller(args)?;
    if allowlist.admits(&caller) {
        Ok(caller)
    } else {
        Err(IdentityError::NotAllowed)
    }
}
