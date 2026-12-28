//! Which transcript files an archive takes: new ones only, once they have stopped changing.

use std::path::{Path, PathBuf};

/// A file unchanged for this long is no longer an active session.
const SETTLED_MS: i64 = 60 * 60 * 1000;

/// Where Claude Code and Codex keep their sessions under `home`.
pub fn session_roots(home: &Path) -> Vec<PathBuf> {
    vec![
        home.join(".claude").join("projects"),
        home.join(".codex").join("sessions"),
    ]
}

/// The `.jsonl` files under `roots` last changed at or after `since_ms` (so nothing from before
/// the archive was turned on is taken) and not in the last hour. Links are not followed.
pub fn settled_sessions(roots: &[PathBuf], since_ms: i64, now_ms: i64) -> Vec<PathBuf> {
    let mut folders = roots.to_vec();
    let mut found = Vec::new();
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                folders.push(path);
                continue;
            }
            let changed = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|d| i64::try_from(d.as_millis()).ok());
            if meta.is_file()
                && path.extension().is_some_and(|e| e == "jsonl")
                && changed.is_some_and(|at| chosen(at, since_ms, now_ms))
            {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

fn chosen(changed_ms: i64, since_ms: i64, now_ms: i64) -> bool {
    changed_ms >= since_ms && now_ms.saturating_sub(changed_ms) >= SETTLED_MS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_and_still_active_sessions_are_left_alone() {
        let since = 10 * SETTLED_MS;
        let now = 20 * SETTLED_MS;
        assert!(!chosen(since - 1, since, now), "no backfill");
        assert!(!chosen(now - 1, since, now), "still active");
        assert!(chosen(since, since, now));
    }
}
