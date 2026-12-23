//! Which repository and clone names each git root on this computer is enrolled under: the roots
//! that are never enrolled, and the locked mapping file in a state directory the host chooses.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rightkit_fs::{FileLock, LockKind, LockOptions};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const MAPPING_FILE: &str = "membrane-enroll.json";
const MAPPING_SCHEMA: u64 = 1;
const MAX_ANCESTORS: usize = 64;
const LOCK_WAIT: Duration = Duration::from_secs(10);

#[derive(Default, Serialize, Deserialize)]
pub struct Mapping {
    #[serde(default)]
    pub schema: u64,
    #[serde(default)]
    pub roots: BTreeMap<String, Entry>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub repository: String,
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempted_day: Option<u64>,
    #[serde(default)]
    pub bound: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_try: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backoff_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_size: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unenrolled_day: Option<u64>,
}

static FILE_LOCK: Mutex<()> = Mutex::new(());

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn today() -> u64 {
    now_secs() / 86_400
}

pub fn canonical(path: &Path) -> Option<PathBuf> {
    let real = fs::canonicalize(path).ok()?;
    let text = real.to_string_lossy().into_owned();
    Some(if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        real
    })
}

pub fn never_enrol(path: &Path, home: Option<&Path>) -> bool {
    if home.is_some_and(|home| path == home) || path.parent().is_none() {
        return true;
    }
    let text = path.to_string_lossy().replace('\\', "/").to_lowercase();
    let unc = text.starts_with("//");
    let mut rest = text.as_str();
    if rest.as_bytes().get(1) == Some(&b':') {
        rest = &rest[2..];
    }
    let rest = rest.trim_end_matches('/');
    let segments = rest.split('/').filter(|s| !s.is_empty()).count();
    if rest.is_empty() || (unc && segments <= 2) {
        return true;
    }
    if rest.starts_with("/volumes/") && segments == 2 {
        return true;
    }
    const EXACT: [&str; 6] = [
        "/users",
        "/home",
        "/volumes",
        "/private",
        "/applications",
        "/opt",
    ];
    if EXACT.contains(&rest) {
        return true;
    }
    if rest
        .split('/')
        .collect::<Vec<_>>()
        .windows(2)
        .any(|w| w[0].starts_with('.') && w[1] == "worktrees")
    {
        return true;
    }
    const TREES: [&str; 14] = [
        "/system",
        "/library",
        "/usr",
        "/bin",
        "/sbin",
        "/etc",
        "/dev",
        "/proc",
        "/sys",
        "/private/etc",
        "/windows",
        "/program files",
        "/program files (x86)",
        "/programdata",
    ];
    TREES
        .iter()
        .any(|tree| rest == *tree || rest.starts_with(&format!("{tree}/")))
}

const NESTED_REPO_DEPTH: usize = 3;
const NESTED_REPO_MAX_DIRS: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NestedRepos {
    Absent,
    Found,
    Unknown,
}

pub fn nested_repos(root: &Path) -> NestedRepos {
    let mut level = vec![root.to_path_buf()];
    let mut listed = 0usize;
    for _ in 0..NESTED_REPO_DEPTH {
        let mut next = Vec::new();
        for dir in &level {
            listed += 1;
            if listed > NESTED_REPO_MAX_DIRS {
                return NestedRepos::Unknown;
            }
            let Ok(children) = fs::read_dir(dir) else {
                continue;
            };
            for child in children.flatten() {
                let Ok(kind) = child.file_type() else {
                    continue;
                };
                if !kind.is_dir() {
                    continue;
                }
                let name = child.file_name();
                if name
                    .to_str()
                    .is_none_or(|n| n.starts_with('.') || n == "node_modules" || n == "target")
                {
                    continue;
                }
                let path = child.path();
                if path.join(".git").exists() {
                    return NestedRepos::Found;
                }
                next.push(path);
            }
        }
        level = next;
    }
    NestedRepos::Absent
}

pub fn linked_worktree(root: &Path) -> bool {
    fs::read_to_string(root.join(".git")).is_ok_and(|text| {
        text.strip_prefix("gitdir:")
            .is_some_and(|target| root.join(target.trim()).join("commondir").is_file())
    })
}

pub fn git_root(folder: &Path, home_dir: &Path) -> Option<PathBuf> {
    let home = canonical(home_dir);
    let mut dirs = folder.ancestors().take(MAX_ANCESTORS);
    let dir = dirs.find(|dir| {
        if home
            .as_deref()
            .is_some_and(|home| canonical(dir).as_deref() == Some(home))
        {
            return true;
        }
        dir.join(".git").exists()
    })?;
    let root = canonical(dir)?;
    if never_enrol(&root, home.as_deref()) {
        return None;
    }
    Some(root)
}

fn mapping_path(state: &Path) -> PathBuf {
    state.join(MAPPING_FILE)
}

fn load_mapping(state: &Path) -> Result<Mapping, String> {
    let path = mapping_path(state);
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<Mapping>(&bytes)
            .map_err(|error| format!("{MAPPING_FILE} is unreadable: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Mapping::default()),
        Err(error) => Err(format!("read {}: {error}", path.display())),
    }
}

fn save_mapping(state: &Path, mapping: &mut Mapping) -> Result<(), String> {
    mapping.schema = MAPPING_SCHEMA;
    let path = mapping_path(state);
    let bytes = serde_json::to_vec_pretty(mapping).map_err(|error| error.to_string())?;
    rightkit_fs::atomic_write_with(
        &path,
        rightkit_fs::AtomicOptions {
            durable: false,
            ..Default::default()
        },
        |file| file.write_all(&bytes),
    )
    .map_err(|error| format!("write {}: {error}", path.display()))
}

fn lock_mapping(state: &Path, label: &str) -> Result<FileLock, String> {
    let path = mapping_path(state);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| format!("create {}: {error}", dir.display()))?;
    }
    FileLock::acquire_kind(
        &path.with_extension("json.lock"),
        LockKind::Flock,
        &LockOptions::wait(LOCK_WAIT).labeled(label),
    )
    .map_err(|error| format!("{MAPPING_FILE} is busy: {error}"))
}

pub fn update_mapping<T>(
    state: &Path,
    label: &str,
    edit: impl FnOnce(&mut Mapping) -> (T, bool),
) -> Result<T, String> {
    let _guard = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _lock = lock_mapping(state, label)?;
    let mut mapping = load_mapping(state)?;
    let (value, changed) = edit(&mut mapping);
    if changed {
        save_mapping(state, &mut mapping)?;
    }
    Ok(value)
}

pub fn read_mapping(state: &Path, label: &str) -> Result<Mapping, String> {
    let _guard = FILE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _lock = lock_mapping(state, label)?;
    load_mapping(state)
}

fn uuid_v4() -> Option<String> {
    let mut b = [0u8; 16];
    rightkit_crypto::random_fill(&mut b).ok()?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|byte| format!("{byte:02x}")).collect();
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

fn fresh_uuid(taken: &HashSet<String>) -> Option<String> {
    (0..16).find_map(|_| {
        let uuid = uuid_v4()?;
        let free =
            !taken.contains(&format!("repo-{uuid}")) && !taken.contains(&format!("clone-{uuid}"));
        free.then_some(uuid)
    })
}

/// The ids an existing project registry already binds to `root`. `registry` is where the host keeps
/// that file; `None` means the host could not work out a location.
pub fn registry_binding(
    registry: Option<&Path>,
    root: &Path,
) -> Result<Option<(String, String)>, String> {
    let Some(path) = registry else {
        return Err("no registry location".into());
    };
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("read registry: {error}")),
    };
    let registry: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("registry is malformed: {error}"))?;
    let bindings = registry
        .get("bindings")
        .and_then(Value::as_object)
        .ok_or_else(|| "registry bindings must be an object".to_string())?;
    let key = root.to_string_lossy();
    let ids = |binding: &Value| {
        let repository = binding.get("repository_id").and_then(Value::as_str)?;
        let scope = binding.get("scope_id").and_then(Value::as_str)?;
        Some((repository.to_string(), scope.to_string()))
    };
    for (candidate, binding) in bindings {
        if candidate.as_str() == key || canonical(Path::new(candidate)).as_deref() == Some(root) {
            return match ids(binding) {
                Some(found) => Ok(Some(found)),
                None => Err("a registry binding for this root has no ids".into()),
            };
        }
    }
    Ok(None)
}

pub fn ensure_entry(
    state: &Path,
    label: &str,
    registry: Option<&Path>,
    root: &Path,
    day: u64,
) -> Result<Entry, String> {
    let key = root.to_string_lossy().into_owned();
    update_mapping(state, label, |mapping| {
        let existing = mapping.roots.get(&key).cloned();
        if let Some(entry) = existing.as_ref().filter(|entry| entry.bound) {
            return (Ok(entry.clone()), false);
        }
        let adopted = match registry_binding(registry, root) {
            Ok(adopted) => adopted,
            Err(error) => return (Err(error), false),
        };
        let entry = match (existing, adopted) {
            (existing, Some((repository, scope))) => Entry {
                repository,
                scope,
                skipped_size: existing.as_ref().and_then(|e| e.skipped_size.clone()),
                attempted_day: existing.and_then(|e| e.attempted_day).or(Some(day)),
                bound: true,
                next_try: None,
                backoff_secs: None,
                unenrolled_day: None,
            },
            (Some(entry), None) => return (Ok(entry), false),
            (None, None) => {
                let taken: HashSet<String> = mapping
                    .roots
                    .values()
                    .flat_map(|entry| [entry.repository.clone(), entry.scope.clone()])
                    .collect();
                let Some(uuid) = fresh_uuid(&taken) else {
                    return (
                        Err("no free UUID for the enrolment names".to_string()),
                        false,
                    );
                };
                Entry {
                    repository: format!("repo-{uuid}"),
                    scope: format!("clone-{uuid}"),
                    attempted_day: Some(day),
                    bound: false,
                    next_try: None,
                    backoff_secs: None,
                    skipped_size: None,
                    unenrolled_day: None,
                }
            }
        };
        mapping.roots.insert(key.clone(), entry.clone());
        (Ok(entry), true)
    })
    .and_then(|inner| inner)
}

pub fn edit_entry(
    state: &Path,
    label: &str,
    root: &Path,
    edit: impl FnOnce(&mut Entry),
) -> Result<(), String> {
    let key = root.to_string_lossy().into_owned();
    update_mapping(state, label, |mapping| match mapping.roots.get_mut(&key) {
        Some(entry) => {
            edit(entry);
            ((), true)
        }
        None => ((), false),
    })
}

pub fn mark_bound(state: &Path, label: &str, root: &Path) -> Result<(), String> {
    edit_entry(state, label, root, |entry| {
        entry.bound = true;
        entry.unenrolled_day = None;
    })
}

pub fn mark_unenrolled(
    state: &Path,
    label: &str,
    target: &str,
    home: &Path,
) -> Result<Option<PathBuf>, String> {
    let root = git_root(Path::new(target), home).map(|root| root.to_string_lossy().into_owned());
    update_mapping(state, label, |mapping| {
        let key = root.clone().or_else(|| {
            mapping
                .roots
                .iter()
                .find(|(_, entry)| entry.repository == target)
                .map(|(key, _)| key.clone())
        });
        let Some(key) = key else {
            return (None, false);
        };
        if let Some(entry) = mapping.roots.get_mut(&key) {
            entry.bound = false;
            entry.unenrolled_day = Some(today());
            return (Some(PathBuf::from(key)), true);
        }
        let taken: HashSet<String> = mapping
            .roots
            .values()
            .flat_map(|entry| [entry.repository.clone(), entry.scope.clone()])
            .collect();
        let Some(uuid) = fresh_uuid(&taken) else {
            return (None, false);
        };
        mapping.roots.insert(
            key.clone(),
            Entry {
                repository: format!("repo-{uuid}"),
                scope: format!("clone-{uuid}"),
                attempted_day: None,
                bound: false,
                next_try: None,
                backoff_secs: None,
                skipped_size: None,
                unenrolled_day: Some(today()),
            },
        );
        (Some(PathBuf::from(key)), true)
    })
}
