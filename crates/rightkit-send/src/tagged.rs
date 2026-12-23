//! Files sent for a tagged destination on another computer (a chat, a task): what a tag may look
//! like, the folder its files land in, the limits of one batch and the record left behind.

use std::io;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::transport::ManifestEntry;

/// The largest one tagged batch may be.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub files: usize,
    pub bytes: u64,
}

/// `reference` is 32 lowercase hex digits; `chat` is a short name safe to put in a file.
pub fn valid_tag(chat: &str, reference: &str) -> bool {
    let reference = reference.len() == 32
        && reference
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c));
    let chat = !chat.is_empty()
        && chat.len() <= 128
        && !chat.starts_with('.')
        && chat
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '-'));
    reference && chat
}

/// The folder of one destination: up to eight readable characters and a hash of its whole name.
pub fn folder_name(chat: &str) -> String {
    let readable: String = chat
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect::<String>()
        .to_ascii_lowercase();
    let hash = rightkit_fs::digest::sha256_bytes(chat.as_bytes());
    let prefix = if readable.is_empty() {
        "chat".to_string()
    } else {
        readable
    };
    format!("{prefix}-{}", &hash[..8])
}

/// Whether an announced tagged batch may be considered at all; the refusal is its code.
pub fn check(
    chat: &str,
    reference: &str,
    from_phone: bool,
    count: usize,
    bytes: u64,
    manifest: Option<&[ManifestEntry]>,
    limits: Limits,
) -> Result<(), &'static str> {
    if !valid_tag(chat, reference) {
        return Err("agent_tag_invalid");
    }
    if from_phone {
        return Err("agent_from_phone");
    }
    let Some(files) = manifest else {
        return Err("agent_without_manifest");
    };
    if files.iter().any(|f| f.name.contains(['/', '\\'])) {
        return Err("agent_names_not_flat");
    }
    if count > limits.files || bytes > limits.bytes {
        return Err("agent_over_send_limit");
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Recorded {
    /// The record folder could not be made.
    NoFolder,
    /// Another device already holds this reference.
    ReferenceTaken,
    Failed,
    Saved {
        bytes: u64,
    },
}

/// A tagged batch that arrived from `device_id`.
#[derive(Clone, Copy, Debug)]
pub struct Arrival<'a> {
    pub chat: &'a str,
    pub reference: &'a str,
    pub device_id: &'a str,
    pub saved: &'a [String],
    pub at_ms: u64,
}

/// Write `<dir>/<reference>.json` for it, then remove records older than `life`; `removed` gets
/// the result of each removal. The caller has checked the tag.
pub fn record(
    dir: &Path,
    arrival: Arrival<'_>,
    life: Duration,
    removed: impl Fn(io::Result<()>),
) -> Recorded {
    let Arrival {
        chat,
        reference,
        device_id,
        saved,
        at_ms,
    } = arrival;
    if std::fs::create_dir_all(dir).is_err() {
        return Recorded::NoFolder;
    }
    let path = dir.join(format!("{reference}.json"));
    let taken = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .is_some_and(|old| old["deviceId"].as_str() != Some(device_id));
    if taken {
        return Recorded::ReferenceTaken;
    }
    let files: Vec<Value> = saved
        .iter()
        .map(|p| {
            let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
            json!({ "path": p, "size": size })
        })
        .collect();
    let bytes: u64 = files.iter().filter_map(|f| f["size"].as_u64()).sum();
    let record = json!({
        "v": 1,
        "ref": reference,
        "chat": chat,
        "deviceId": device_id,
        "files": files,
        "atMs": at_ms,
    });
    let written = serde_json::to_vec(&record)
        .map_err(|_| ())
        .and_then(|b| rightkit_fs::atomic_write(&path, &b).map_err(|_| ()));
    let outcome = if written.is_err() {
        Recorded::Failed
    } else {
        Recorded::Saved { bytes }
    };
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > life);
            if old {
                removed(std::fs::remove_file(entry.path()));
            }
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    const REF: &str = "0123456789abcdef0123456789abcdef";
    const LIMITS: Limits = Limits {
        files: 2,
        bytes: 10,
    };

    fn entry(name: &str) -> ManifestEntry {
        ManifestEntry {
            name: name.into(),
            size: 1,
        }
    }

    #[test]
    fn tags() {
        assert!(valid_tag("codex:a_b-1.2", REF));
        assert!(!valid_tag(".hidden", REF));
        assert!(!valid_tag("a/b", REF));
        assert!(!valid_tag("", REF));
        assert!(!valid_tag("a", &REF.to_uppercase()));
        assert!(!valid_tag("a", "ab"));
    }

    #[test]
    fn folders_keep_apart_names_that_read_alike() {
        assert!(folder_name("Ab:1").starts_with("ab1-"));
        assert!(folder_name("::").starts_with("chat-"));
        assert_ne!(folder_name("a:b"), folder_name("a.b"));
    }

    #[test]
    fn refusals_come_in_order() {
        let flat = [entry("a")];
        let nested = [entry("a/b")];
        let check = |chat, phone, count, list| check(chat, REF, phone, count, 1, list, LIMITS);
        assert_eq!(check("/", true, 3, None), Err("agent_tag_invalid"));
        assert_eq!(check("c", true, 3, None), Err("agent_from_phone"));
        assert_eq!(check("c", false, 3, None), Err("agent_without_manifest"));
        assert_eq!(
            check("c", false, 3, Some(&nested[..])),
            Err("agent_names_not_flat")
        );
        assert_eq!(
            check("c", false, 3, Some(&flat[..])),
            Err("agent_over_send_limit")
        );
        assert_eq!(check("c", false, 2, Some(&flat[..])), Ok(()));
    }
}
