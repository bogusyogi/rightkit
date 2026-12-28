//! File-based visibility leases. A client that is visible (a dashboard page, a live view) renews a
//! lease so pollers in other processes speed up while it looks; a hidden client simply stops
//! renewing and the lease expires on its own. Each lease is `<folder>/<client>`, rewritten on every
//! renew and alive while its modification time is under [`TTL`] old, so expiry needs no message and
//! readers in any language only list the folder and compare times.
//!
//! Only regular files whose names a lease can have are read or pruned: anything else in the
//! folder (a directory, a link, another program's file) is left alone. A renew writes a
//! temporary file and renames it over the lease, so a link planted at the lease path is
//! replaced, never written through (since 0.6.4).

use std::fs::{DirEntry, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// A lease is alive this long after its last renew.
pub const TTL: Duration = Duration::from_secs(10);
/// Lease files older than this are deleted on the next renew.
pub const PRUNE_AFTER: Duration = Duration::from_secs(60);
/// The longest client name kept, after unsafe characters are dropped.
pub const MAX_CLIENT_LEN: usize = 64;

const TEMP_PREFIX: &str = ".lease-";
const TEMP_SUFFIX: &str = ".tmp";

fn safe_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

/// A name [`client_file_name`] can produce.
fn is_lease_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_CLIENT_LEN + 17 && name.chars().all(safe_char)
}

/// A temporary file a renew left behind (a crash between write and rename).
fn is_temp_name(name: &str) -> bool {
    name.strip_prefix(TEMP_PREFIX)
        .and_then(|rest| rest.strip_suffix(TEMP_SUFFIX))
        .is_some_and(|middle| !middle.is_empty() && middle.chars().all(safe_char))
}

/// Age of a regular file (links are not followed); `None` for anything else.
fn regular_age(entry: &DirEntry, now: SystemTime) -> Option<Duration> {
    let meta = std::fs::symlink_metadata(entry.path()).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    meta.modified()
        .ok()
        .and_then(|t| now.duration_since(t).ok())
}

/// 64-bit FNV-1a, enough to keep two clients that clean to the same name apart.
fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The file name a client's lease uses: ASCII letters, digits, `-` and `_` only. A client name
/// that is already safe and at most [`MAX_CLIENT_LEN`] characters is used as it is. Any other
/// name keeps its safe characters, cut to [`MAX_CLIENT_LEN`], followed by `-` and 16 hex digits
/// of a hash of the whole original name (since 0.6.4), so two different clients never share
/// a lease. Empty when the client name is empty.
pub fn client_file_name(client: &str) -> String {
    if client.is_empty() {
        return String::new();
    }
    if client.len() <= MAX_CLIENT_LEN && client.chars().all(safe_char) {
        return client.to_string();
    }
    let kept: String = client
        .chars()
        .filter(|c| safe_char(*c))
        .take(MAX_CLIENT_LEN)
        .collect();
    format!("{kept}-{:016x}", fnv1a(client))
}

/// Renew `client`'s lease in `folder` (created when missing) and delete this module's own
/// leases and temporary files older than [`PRUNE_AFTER`]. Returns whether the lease was
/// recorded.
pub fn renew(folder: &Path, client: &str) -> bool {
    let name = client_file_name(client);
    if name.is_empty() || std::fs::create_dir_all(folder).is_err() {
        return false;
    }
    if let Ok(entries) = std::fs::read_dir(folder) {
        let now = SystemTime::now();
        for entry in entries.flatten() {
            let file_name = entry.file_name();
            let Some(file_name) = file_name.to_str() else {
                continue;
            };
            if !is_lease_name(file_name) && !is_temp_name(file_name) {
                continue;
            }
            if regular_age(&entry, now).is_some_and(|age| age > PRUNE_AFTER) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    write_replacing(folder, &name)
}

/// Write the lease through a new temporary file renamed over it, so an existing link at the
/// lease path is replaced rather than followed.
fn write_replacing(folder: &Path, name: &str) -> bool {
    let temp = folder.join(format!(
        "{TEMP_PREFIX}{name}-{}-{:x}{TEMP_SUFFIX}",
        std::process::id(),
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)
        .and_then(|mut file| file.write_all(b"1"));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
        return false;
    }
    if std::fs::rename(&temp, folder.join(name)).is_err() {
        let _ = std::fs::remove_file(&temp);
        return false;
    }
    true
}

/// True while any client's lease in `folder` is alive. Only regular files with lease names
/// count.
pub fn any_alive(folder: &Path) -> bool {
    let now = SystemTime::now();
    std::fs::read_dir(folder).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry.file_name().to_str().is_some_and(is_lease_name)
                && regular_age(&entry, now).is_some_and(|age| age < TTL)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Adapted to 0.6.4 naming (b64a8b4b7): an unsafe name keeps its safe characters and gains a
    // hash suffix, so it is no longer empty. Only an empty client name is refused.
    #[test]
    fn renew_then_alive_and_names_are_sanitised() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("leases");
        assert!(!any_alive(&folder));
        assert!(!renew(&folder, ""));
        assert!(renew(&folder, "../!!"));
        let unsafe_name = client_file_name("../!!");
        assert!(is_lease_name(&unsafe_name), "{unsafe_name}");
        assert!(folder.join(&unsafe_name).is_file());
        assert!(renew(&folder, "hub/activity"));
        let hub = client_file_name("hub/activity");
        assert!(hub.starts_with("hubactivity-"), "{hub}");
        assert!(folder.join(&hub).is_file());
        assert!(any_alive(&folder));
    }

    #[test]
    fn a_lease_nobody_renews_expires_and_is_then_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("leases");
        assert!(renew(&folder, "gone"));
        let age = |age: Duration| {
            OpenOptions::new()
                .write(true)
                .open(folder.join("gone"))
                .unwrap()
                .set_modified(SystemTime::now() - age)
                .unwrap();
        };
        age(TTL + Duration::from_secs(1));
        assert!(!any_alive(&folder));
        assert!(folder.join("gone").is_file());
        age(PRUNE_AFTER + Duration::from_secs(1));
        assert!(renew(&folder, "here"));
        assert!(!folder.join("gone").exists());
        assert!(any_alive(&folder));
    }

    #[test]
    fn a_clock_set_back_does_not_keep_a_lease_alive() {
        let folder = tempfile::tempdir().unwrap();
        assert!(renew(folder.path(), "early"));
        OpenOptions::new()
            .write(true)
            .open(folder.path().join("early"))
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
        assert!(!any_alive(folder.path()));
    }
}
