use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const OWNER_PRODUCER: &str = "push:owner";
pub const OUTSIDE_PRODUCER: &str = "push:outside";
const RESERVED_PREFIX: &str = "push:";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provenance {
    Owner,
    Outside,
}

impl Provenance {
    pub fn producer(self) -> &'static str {
        match self {
            Self::Owner => OWNER_PRODUCER,
            Self::Outside => OUTSIDE_PRODUCER,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Outside => "outside",
        }
    }
}

pub fn label_of(producer: &str) -> &'static str {
    match producer {
        OWNER_PRODUCER => "owner",
        OUTSIDE_PRODUCER => "outside",
        _ => "unmarked",
    }
}

pub fn is_reserved_producer(producer: &str) -> bool {
    producer
        .trim()
        .to_ascii_lowercase()
        .starts_with(RESERVED_PREFIX)
}

pub fn import_may_keep_producer(producer: &str) -> bool {
    producer == OUTSIDE_PRODUCER || !is_reserved_producer(producer)
}

pub fn key_path() -> PathBuf {
    crate::paths::state_root()
        .join("runtime")
        .join("membrane")
        .join("provenance.key")
}

fn read_key(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let key = text.trim();
    (key.len() == 64 && key.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| key.to_owned())
}

pub fn ensure_key() -> Result<String, String> {
    ensure_key_at(&key_path())
}

fn ensure_key_at(path: &Path) -> Result<String, String> {
    if let Some(key) = read_key(path) {
        return Ok(key);
    }
    let parent = path
        .parent()
        .ok_or_else(|| format!("{} has no parent folder", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("create {}: {error}", parent.display()))?;
    let mut bytes = [0u8; 32];
    let mut suffix = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|_| "provenance_key_entropy_unavailable".to_owned())?;
    getrandom::fill(&mut suffix).map_err(|_| "provenance_key_entropy_unavailable".to_owned())?;
    let key: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let suffix: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
    let temp = parent.join(format!("provenance.key.{suffix}.tmp"));
    write_private_synced(&temp, key.as_bytes())?;
    let published = publish_key(&temp, path);
    crate::paths::remove_file_reporting(&temp, "provenance key temp file");
    published?;
    read_key(path).ok_or_else(|| format!("{} holds no valid key", path.display()))
}

fn write_private_synced(path: &Path, contents: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = options.open(path).and_then(|mut file| {
        file.write_all(contents)?;
        file.flush()?;
        file.sync_all()
    });
    match result {
        Ok(()) => Ok(()),
        Err(error) => {
            crate::paths::remove_file_reporting(path, "partial provenance key file");
            Err(format!("write {}: {error}", path.display()))
        }
    }
}

fn publish_key(temp: &Path, path: &Path) -> Result<(), String> {
    match std::fs::hard_link(temp, path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if read_key(path).is_some() {
                return Ok(());
            }
            rightkit_fs::publish_file(temp, path)
                .map_err(|error| format!("replace {}: {error}", path.display()))
        }
        Err(_) => {
            if path.exists() && read_key(path).is_some() {
                return Ok(());
            }
            rightkit_fs::publish_file(temp, path)
                .map_err(|error| format!("create {}: {error}", path.display()))
        }
    }
}

fn is_owner_key(presented: &str) -> bool {
    let Some(key) = read_key(&key_path()) else {
        return false;
    };
    let presented = presented.trim().as_bytes();
    if presented.len() != key.len() {
        return false;
    }
    presented
        .iter()
        .zip(key.as_bytes())
        .fold(0u8, |difference, (a, b)| difference | (a ^ b))
        == 0
}

pub fn from_request(owner_key: Option<&str>) -> Result<Provenance, String> {
    match owner_key {
        None => Ok(Provenance::Outside),
        Some(key) if is_owner_key(key) => Ok(Provenance::Owner),
        Some(_) => Err("owner_key_invalid: ownerKey is not this installation's owner key".into()),
    }
}

pub fn entry_body(entry: &rightkit_memory_core::MemoryEntry, provenance: Provenance) -> Value {
    let mut body = serde_json::to_value(entry).unwrap_or_else(|_| json!({}));
    if let Value::Object(fields) = &mut body {
        fields.insert("provenance".into(), json!(provenance.label()));
    }
    body
}

#[cfg(test)]
mod tests {
    use super::{ensure_key_at, read_key};

    #[test]
    fn empty_key_file_is_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("provenance.key");
        std::fs::write(&path, b"").unwrap();
        let key = ensure_key_at(&path).unwrap();
        assert_eq!(key.len(), 64);
        assert_eq!(read_key(&path).as_deref(), Some(key.as_str()));
    }

    #[test]
    fn malformed_key_file_is_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("provenance.key");
        std::fs::write(&path, b"not a key").unwrap();
        let key = ensure_key_at(&path).unwrap();
        assert_eq!(read_key(&path).as_deref(), Some(key.as_str()));
    }

    #[test]
    fn valid_existing_key_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("provenance.key");
        let existing = "ab".repeat(32);
        std::fs::write(&path, &existing).unwrap();
        assert_eq!(ensure_key_at(&path).unwrap(), existing);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), existing);
    }

    #[test]
    fn sequential_calls_return_the_same_key_and_leave_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("provenance.key");
        let first = ensure_key_at(&path).unwrap();
        let second = ensure_key_at(&path).unwrap();
        assert_eq!(first, second);
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("provenance.key")]);
    }
}
