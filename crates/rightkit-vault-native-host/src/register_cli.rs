//! Registration from a command line, headless, with explicit extension ids: for a package or an install script, where
//! there are no bundled manifests. An executable calls [`run`] with its [`Registration`] and its arguments:
//!
//! ```text
//! --host <absolute path> [--chrome-id <32 letters a to p>]... [--firefox-id <add-on id>]
//! [--host <absolute path>] --uninstall
//! --host <absolute path> --status
//! ```
//!
//! Places, file writes and the registry are those of [`register`](super). It differs from [`install`](super::install)
//! and [`uninstall`](super::uninstall) because the caller of a command line states what the machine must hold:
//! * each browser's folder is created, whether or not the browser has run;
//! * the entry of this host name is replaced or removed whatever it pointed at;
//! * an install removes the entry of a family it was given no id for;
//! * the same bodies are written beside the resolved host executable, as `<name>.json` and `<name>.firefox.json`, where
//!   the host reads its allowlist (see [`identity`](crate::identity)). That folder must be writable.
//!
//! Exit codes: 0 done, 2 a refusal, 1 a file or registry operation failed.

use std::ffi::OsString;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{json, Map, Value};

use super::{
    absolute_host, file_state, plan, refuse_symlink, remove_file, render, status_entry,
    write_atomic, write_entry, BrowserTarget, FileState, Locations, Outcome, RegisterError, Slot,
};
use crate::identity::{is_chromium_id, is_firefox_id, CHROMIUM_ORIGIN_PREFIX, MAX_ENTRIES};
use crate::upstream::LockdownTarget;

const MAX_LINKS: usize = 40;

/// What the program that registers its host says about it. Nothing here comes from the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Registration<'a> {
    /// The native messaging host name: `name` in the manifests, and the stem of their file names.
    pub host_name: &'a str,
    /// `description` in the manifests.
    pub description: &'a str,
    /// `rightkit_lockdown` in the manifests; `None` writes none.
    pub lockdown: Option<LockdownNames<'a>>,
}

/// The names of the lockdown question, under the rules of [`LockdownTarget::new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockdownNames<'a> {
    pub service: &'a str,
    pub app: &'a str,
    pub method: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Install,
    Uninstall,
    Status,
}

/// A parsed command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub action: Action,
    /// Needed to install and to report; optional to uninstall.
    pub host: Option<PathBuf>,
    /// Chromium-family extension ids, in the order given.
    pub chromium_ids: Vec<String>,
    /// The Firefox add-on id.
    pub firefox_id: Option<String>,
}

/// One manifest the command dealt with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The browser it belongs to; `None` for the allowlist files beside the host.
    pub browser: Option<BrowserTarget>,
    pub path: PathBuf,
    pub outcome: Outcome,
}

/// Why a command line was refused or failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    /// The arguments are not one of the accepted forms.
    Usage,
    /// A Chrome extension id is not 32 letters a to p.
    ChromeId,
    /// A Firefox add-on id has a character outside letters, digits and `@ . _ { } -`, or is over 128 long.
    FirefoxId,
    /// An install was given no extension id.
    NoIds,
    /// More ids than the host accepts.
    TooManyIds,
    /// The lockdown names are not valid.
    Lockdown,
    /// The host path has a character outside letters, digits and `. _ / + -`.
    HostCharacters,
    /// The folder of the host path could not be resolved.
    Unresolved,
    /// The resolved host path has such a character.
    ResolvedHostCharacters,
    /// The host is not an existing executable file.
    HostNotExecutable,
    /// The folder of the resolved host does not exist or cannot be written.
    HostFolderNotWritable,
    /// A check or an operation of [`register`](super) failed.
    Register(RegisterError),
    /// A manifest could not be written, removed or read. Manifests dealt with before it stay as they are.
    File { path: PathBuf, error: RegisterError },
}

impl CommandError {
    /// The process exit code: 1 when an operation failed, 2 for every refusal.
    pub fn exit_code(&self) -> u8 {
        match self {
            CommandError::Register(error) | CommandError::File { error, .. } => match error {
                RegisterError::Io(_) | RegisterError::Registry(_) | RegisterError::Json => 1,
                _ => 2,
            },
            _ => 2,
        }
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CommandError::Usage => {
                "usage: --host <absolute path> [--chrome-id <id>]... [--firefox-id <id>] | \
                 [--host <absolute path>] --uninstall | --host <absolute path> --status"
            }
            CommandError::ChromeId => "a Chrome extension id is 32 letters from a to p",
            CommandError::FirefoxId => {
                "a Firefox add-on id may use letters, digits and @ . _ { } -, at most 128"
            }
            CommandError::NoIds => "give at least one --chrome-id or --firefox-id",
            CommandError::TooManyIds => "more extension ids than the host accepts",
            CommandError::Lockdown => "the lockdown names are not valid",
            CommandError::HostCharacters => "--host may use only letters, digits and . _ / + -",
            CommandError::Unresolved => "--host could not be resolved",
            CommandError::ResolvedHostCharacters => {
                "the resolved --host path may use only letters, digits and . _ / + -"
            }
            CommandError::HostNotExecutable => "--host is not an executable file",
            CommandError::HostFolderNotWritable => {
                "the folder of --host must exist and be writable by you; the host reads its allowlist from there"
            }
            CommandError::Register(error) => return write!(f, "{error}"),
            CommandError::File { path, error } => {
                return write!(f, "{}: {error}", path.display())
            }
        })
    }
}

impl std::error::Error for CommandError {}

impl From<RegisterError> for CommandError {
    fn from(error: RegisterError) -> CommandError {
        CommandError::Register(error)
    }
}

/// Parse the arguments (without the program name). Ids are checked here. Of a repeated `--host` or `--firefox-id` the
/// last one counts.
pub fn parse(args: &[String]) -> Result<Request, CommandError> {
    let mut host = None;
    let mut chromium_ids = Vec::new();
    let mut firefox_id = None;
    let mut uninstall = false;
    let mut status = false;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--host" => {
                let value = rest.next().ok_or(CommandError::Usage)?;
                host = Some(value).filter(|v| !v.is_empty()).map(PathBuf::from);
            }
            "--chrome-id" => {
                let value = rest.next().ok_or(CommandError::Usage)?;
                if !is_chromium_id(value) {
                    return Err(CommandError::ChromeId);
                }
                chromium_ids.push(value.clone());
            }
            "--firefox-id" => {
                let value = rest.next().ok_or(CommandError::Usage)?;
                if !is_firefox_id(value) {
                    return Err(CommandError::FirefoxId);
                }
                firefox_id = Some(value.clone());
            }
            "--uninstall" => uninstall = true,
            "--status" => status = true,
            _ => return Err(CommandError::Usage),
        }
    }
    let action = match (uninstall, status) {
        (false, false) => Action::Install,
        (true, false) => Action::Uninstall,
        (false, true) => Action::Status,
        (true, true) => return Err(CommandError::Usage),
    };
    Ok(Request {
        action,
        host,
        chromium_ids,
        firefox_id,
    })
}

/// Carry out `request` in `locations`.
pub fn execute(
    request: &Request,
    registration: &Registration<'_>,
    locations: &Locations,
) -> Result<Vec<Entry>, CommandError> {
    let slots = plan(locations, registration.host_name)?;
    match request.action {
        Action::Install => install(request, registration, slots),
        Action::Uninstall => uninstall(request, registration.host_name, slots),
        Action::Status => status(request, registration.host_name, slots),
    }
}

/// Parse `args` (without the program name), carry it out for the current user, print one line per manifest to stdout or
/// the reason to stderr, and give the exit code.
pub fn run(registration: &Registration<'_>, args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let done = args
        .into_iter()
        .map(OsString::into_string)
        .collect::<Result<Vec<String>, _>>()
        .map_err(|_| CommandError::Usage)
        .and_then(|args| parse(&args))
        .and_then(|request| {
            let locations = Locations::current_user()?;
            execute(&request, registration, &locations)
        });
    match done {
        Ok(entries) => {
            let mut out = io::stdout().lock();
            for entry in entries {
                let line = writeln!(out, "{} {}", entry.outcome.label(), entry.path.display());
                if line.is_err() {
                    return ExitCode::from(1);
                }
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            let _written = writeln!(io::stderr(), "{}: {error}", registration.host_name).is_ok();
            ExitCode::from(error.exit_code())
        }
    }
}

fn given_host(request: &Request) -> Option<&Path> {
    request
        .host
        .as_deref()
        .filter(|host| !host.as_os_str().is_empty())
}

/// Unix only: the character set keeps a path free of anything a shell, a launcher or JSON could read differently.
fn plain_path(text: &str) -> bool {
    cfg!(windows)
        || (text.len() > 1
            && text.starts_with('/')
            && text.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'+' | b'-')
            }))
}

fn checked_host(host: &Path) -> Result<String, CommandError> {
    let text = absolute_host(host)?;
    if plain_path(&text) {
        Ok(text)
    } else {
        Err(CommandError::HostCharacters)
    }
}

/// As `readlink -f`: every link resolved; the last component alone may be missing.
fn resolve(path: &Path) -> Option<PathBuf> {
    let mut current = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        match fs::canonicalize(&current) {
            Ok(real) => return Some(real),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        let parent = fs::canonicalize(current.parent()?).ok()?;
        let candidate = parent.join(current.file_name()?);
        match fs::read_link(&candidate) {
            Ok(link) => current = parent.join(link),
            Err(_) => return Some(candidate),
        }
    }
    None
}

/// The folder the host reads its allowlist from: that of its real executable.
fn host_folder(host: &Path) -> Result<PathBuf, CommandError> {
    let real = resolve(host).ok_or(CommandError::Unresolved)?;
    if !real.to_str().is_some_and(plain_path) {
        return Err(CommandError::ResolvedHostCharacters);
    }
    real.parent()
        .map(Path::to_path_buf)
        .ok_or(CommandError::Unresolved)
}

#[cfg(unix)]
fn executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn executable(_meta: &fs::Metadata) -> bool {
    true
}

/// Whether a file can be created in `dir`, tried with one that is removed again.
fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".register.{}.probe", std::process::id()));
    remove_file(&probe).is_ok()
        && OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe)
            .is_ok()
        && remove_file(&probe).is_ok()
}

/// The two allowlist files in the host's folder: Chromium family, then Firefox.
fn beside(dir: &Path, name: &str) -> (PathBuf, PathBuf) {
    (
        dir.join(format!("{name}.json")),
        dir.join(format!("{name}.firefox.json")),
    )
}

/// One family's manifest, `path` set to the host as given.
fn body(
    registration: &Registration<'_>,
    host: &str,
    list: (&str, Vec<String>),
) -> Result<Vec<u8>, CommandError> {
    let mut manifest = Map::new();
    manifest.insert("name".to_string(), json!(registration.host_name));
    manifest.insert("description".to_string(), json!(registration.description));
    manifest.insert("type".to_string(), json!("stdio"));
    manifest.insert(list.0.to_string(), json!(list.1));
    if let Some(names) = registration.lockdown {
        let target = LockdownTarget::new(names.service, names.app, names.method)
            .ok_or(CommandError::Lockdown)?;
        manifest.insert(
            "rightkit_lockdown".to_string(),
            json!({"service": target.service, "app": target.app, "method": target.method}),
        );
    }
    Ok(render(&Value::Object(manifest), host)?)
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

fn removed_or_absent(was_there: bool) -> Outcome {
    if was_there {
        Outcome::Removed
    } else {
        Outcome::Absent
    }
}

/// Write one browser's entry, or with no body remove it.
fn put_slot(
    target: BrowserTarget,
    slot: &Slot,
    body: Option<&[u8]>,
) -> Result<Entry, CommandError> {
    let done = match body {
        Some(bytes) => write_entry(slot, bytes).map(|()| Outcome::Written),
        None => {
            let was_there = exists(&slot.file);
            slot.unlink()
                .and_then(|()| remove_file(&slot.file))
                .map(|()| removed_or_absent(was_there))
        }
    };
    entry(Some(target), &slot.file, done)
}

/// Write one allowlist file beside the host, or with no body remove it.
fn put_file(path: &Path, body: Option<&[u8]>) -> Result<Entry, CommandError> {
    let done = match body {
        Some(bytes) => write_atomic(path, bytes).map(|()| Outcome::Written),
        None => {
            let was_there = exists(path);
            remove_file(path).map(|()| removed_or_absent(was_there))
        }
    };
    entry(None, path, done)
}

fn entry(
    browser: Option<BrowserTarget>,
    path: &Path,
    done: Result<Outcome, RegisterError>,
) -> Result<Entry, CommandError> {
    let path = path.to_path_buf();
    match done {
        Ok(outcome) => Ok(Entry {
            browser,
            path,
            outcome,
        }),
        Err(error) => Err(CommandError::File { path, error }),
    }
}

/// Every check, for every file, comes before the first write.
fn install(
    request: &Request,
    registration: &Registration<'_>,
    slots: Vec<(BrowserTarget, Slot)>,
) -> Result<Vec<Entry>, CommandError> {
    let host = given_host(request).ok_or(CommandError::Usage)?;
    let text = checked_host(host)?;
    if !fs::metadata(host).is_ok_and(|meta| meta.is_file() && executable(&meta)) {
        return Err(CommandError::HostNotExecutable);
    }
    let firefox_count = usize::from(request.firefox_id.is_some());
    let count = request.chromium_ids.len() + firefox_count;
    if count == 0 {
        return Err(CommandError::NoIds);
    }
    if count > MAX_ENTRIES {
        return Err(CommandError::TooManyIds);
    }
    if !request.chromium_ids.iter().all(|id| is_chromium_id(id)) {
        return Err(CommandError::ChromeId);
    }
    if !request.firefox_id.iter().all(|id| is_firefox_id(id)) {
        return Err(CommandError::FirefoxId);
    }

    let chromium = if request.chromium_ids.is_empty() {
        None
    } else {
        let origins = request
            .chromium_ids
            .iter()
            .map(|id| format!("{CHROMIUM_ORIGIN_PREFIX}{id}/"))
            .collect();
        Some(body(registration, &text, ("allowed_origins", origins))?)
    };
    let firefox = request
        .firefox_id
        .as_ref()
        .map(|id| {
            body(
                registration,
                &text,
                ("allowed_extensions", vec![id.clone()]),
            )
        })
        .transpose()?;

    let dir = host_folder(host)?;
    if !dir.is_dir() || !writable(&dir) {
        return Err(CommandError::HostFolderNotWritable);
    }
    let (chromium_file, firefox_file) = beside(&dir, registration.host_name);

    let (firefox_slots, chromium_slots): (Vec<_>, Vec<_>) = slots
        .into_iter()
        .partition(|(target, _)| target.is_firefox());
    for (slots, file, body) in [
        (&chromium_slots, &chromium_file, &chromium),
        (&firefox_slots, &firefox_file, &firefox),
    ] {
        if body.is_some() {
            for path in slots.iter().map(|(_, slot)| &slot.file).chain([file]) {
                refuse_symlink(path).map_err(|error| CommandError::File {
                    path: path.clone(),
                    error,
                })?;
            }
        }
    }

    let mut entries = Vec::new();
    for (slots, file, body) in [
        (&chromium_slots, &chromium_file, &chromium),
        (&firefox_slots, &firefox_file, &firefox),
    ] {
        for (target, slot) in slots {
            entries.push(put_slot(*target, slot, body.as_deref())?);
        }
        entries.push(put_file(file, body.as_deref())?);
    }
    Ok(entries)
}

/// The browser entries go first, so a host path that is refused or gone does not keep them registered.
fn uninstall(
    request: &Request,
    name: &str,
    slots: Vec<(BrowserTarget, Slot)>,
) -> Result<Vec<Entry>, CommandError> {
    let mut entries = Vec::new();
    for (target, slot) in &slots {
        entries.push(put_slot(*target, slot, None)?);
    }
    if let Some(host) = given_host(request) {
        checked_host(host)?;
        let (chromium_file, firefox_file) = beside(&host_folder(host)?, name);
        entries.push(put_file(&chromium_file, None)?);
        entries.push(put_file(&firefox_file, None)?);
    }
    Ok(entries)
}

/// Changes nothing. `present` is an entry of this name whose `path` is the given host; another path is `foreign`.
fn status(
    request: &Request,
    name: &str,
    slots: Vec<(BrowserTarget, Slot)>,
) -> Result<Vec<Entry>, CommandError> {
    let host = given_host(request).ok_or(CommandError::Usage)?;
    let text = checked_host(host)?;
    let mut entries = Vec::new();
    for (target, slot) in &slots {
        let done = status_entry(slot, name, &text);
        entries.push(entry(Some(*target), &slot.file, done)?);
    }
    let (chromium_file, firefox_file) = beside(&host_folder(host)?, name);
    for path in [chromium_file, firefox_file] {
        let done = file_state(&path, name, &text).map(|state| match state {
            FileState::Ours => Outcome::Present,
            FileState::Absent => Outcome::Absent,
            FileState::Foreign => Outcome::Foreign,
        });
        entries.push(entry(None, &path, done)?);
    }
    Ok(entries)
}

#[cfg(all(test, unix))]
#[path = "register_cli_tests.rs"]
mod tests;
