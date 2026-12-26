//! Per-account usage scan of Claude transcripts (issue #342).
//!
//! Each managed Claude account has its own config home (`CLAUDE_CONFIG_DIR`). The CLI writes one
//! JSONL transcript per session under `<home>/projects/<project>/`, and every assistant line
//! carries the API `usage` block. Summing those lines gives usage per account without asking the
//! vendor anything.
//!
//! Two rules keep the totals honest:
//!
//! - **Real-path dedup.** A transcript reached twice (a symlinked project alias, or two accounts
//!   whose homes are the same directory) is read once. Files are keyed by their canonical path,
//!   and an account whose home canonicalizes to an earlier account's home is reported as an alias
//!   of it with zero totals, so there is one bar per account.
//! - **Transcripts only.** The scan walks `<home>/projects` and opens `.jsonl` files there, and
//!   nothing else: never a credentials file, settings, or any file outside `projects`. It reads no
//!   credential bytes (the same rule as the rest of this crate).
//!
//! A message that repeats across resumed or forked sessions (same `message.id` and `requestId`)
//! is counted once per account.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// One account to scan: its stable id and its config home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeAccountHome {
    pub account_id: String,
    pub home: PathBuf,
}

/// Token totals for one account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClaudeAccountUsage {
    pub account_id: String,
    /// Set when this account's home is the same directory as an earlier account's: the earlier
    /// account carries the totals and this row is zero.
    pub alias_of: Option<String>,
    pub transcript_files: u64,
    pub messages: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
    /// Lines that were not valid JSON (a transcript being written, a truncated tail).
    pub skipped_lines: u64,
}

/// Scan every account's transcripts. The result has one row per input account, in input order.
pub fn scan_claude_account_usage(accounts: &[ClaudeAccountHome]) -> Vec<ClaudeAccountUsage> {
    let mut seen_homes: Vec<(PathBuf, String)> = Vec::new();
    let mut seen_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut rows = Vec::with_capacity(accounts.len());
    for account in accounts {
        let mut row = ClaudeAccountUsage {
            account_id: account.account_id.clone(),
            ..ClaudeAccountUsage::default()
        };
        let real_home = std::fs::canonicalize(&account.home).ok();
        if let Some(real_home) = &real_home {
            if let Some((_, first)) = seen_homes.iter().find(|(home, _)| home == real_home) {
                row.alias_of = Some(first.clone());
                rows.push(row);
                continue;
            }
            seen_homes.push((real_home.clone(), account.account_id.clone()));
        }
        let projects = account.home.join("projects");
        let mut message_keys: BTreeSet<(String, String)> = BTreeSet::new();
        for file in transcript_files(&projects) {
            let Ok(real) = std::fs::canonicalize(&file) else {
                continue;
            };
            if !seen_files.insert(real.clone()) {
                continue;
            }
            row.transcript_files += 1;
            let Ok(file) = std::fs::File::open(&real) else {
                continue;
            };
            // Line by line, so one non-UTF-8 line is counted and the rest still counts.
            for line in std::io::BufRead::lines(std::io::BufReader::new(file)) {
                let line = match line {
                    Ok(line) => line,
                    Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                        row.skipped_lines += 1;
                        continue;
                    }
                    Err(_) => break,
                };
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(&line) {
                    Ok(value) => add_line(&mut row, &mut message_keys, &value),
                    Err(_) => row.skipped_lines += 1,
                }
            }
        }
        rows.push(row);
    }
    rows
}

/// Every regular `.jsonl` file under `projects`, following nothing outside it by name (a symlink
/// is resolved when read, and deduplicated by its real path).
fn transcript_files(projects: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut seen_dirs = BTreeSet::new();
    let mut stack = vec![projects.to_path_buf()];
    while let Some(dir) = stack.pop() {
        // A directory symlink back to an ancestor would otherwise be walked again and again.
        let real_dir = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !seen_dirs.insert(real_dir) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let path = entry.path();
            // `metadata` follows symlinks, so an alias directory is walked and an alias file is
            // read; their real paths dedupe them.
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

fn add_line(
    row: &mut ClaudeAccountUsage,
    message_keys: &mut BTreeSet<(String, String)>,
    value: &Value,
) {
    if value.get("type").and_then(Value::as_str) != Some("assistant") {
        return;
    }
    let Some(message) = value.get("message") else {
        return;
    };
    let Some(usage) = message.get("usage") else {
        return;
    };
    // A message repeated by a resume or fork carries the same ids; count it once.
    let id = message.get("id").and_then(Value::as_str).unwrap_or("");
    let request = value.get("requestId").and_then(Value::as_str).unwrap_or("");
    if !id.is_empty() && !message_keys.insert((id.to_string(), request.to_string())) {
        return;
    }
    let count = |key: &str| usage.get(key).and_then(Value::as_u64).unwrap_or(0);
    row.messages += 1;
    row.input_tokens += count("input_tokens");
    row.output_tokens += count("output_tokens");
    row.cache_read_input_tokens += count("cache_read_input_tokens");
    row.cache_creation_input_tokens += count("cache_creation_input_tokens");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_non_utf8_line_is_counted_and_the_rest_of_the_file_still_counts() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("projects").join("p");
        std::fs::create_dir_all(&project).unwrap();
        let mut bytes = b"\xff\xfe not text\n".to_vec();
        bytes.extend_from_slice(
            br#"{"type":"assistant","requestId":"r1","message":{"id":"m1","usage":{"input_tokens":3,"output_tokens":4}}}"#,
        );
        bytes.push(b'\n');
        std::fs::write(project.join("s.jsonl"), bytes).unwrap();

        let rows = scan_claude_account_usage(&[ClaudeAccountHome {
            account_id: "a".into(),
            home: dir.path().to_path_buf(),
        }]);
        assert_eq!(rows[0].messages, 1);
        assert_eq!(rows[0].skipped_lines, 1);
        assert_eq!(rows[0].input_tokens, 3);
    }

    #[cfg(unix)]
    #[test]
    fn a_directory_symlink_back_to_an_ancestor_is_walked_once() {
        let dir = tempfile::tempdir().unwrap();
        let projects = dir.path().join("projects");
        let project = projects.join("p");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(project.join("s.jsonl"), b"").unwrap();
        std::os::unix::fs::symlink(&projects, project.join("loop")).unwrap();

        assert_eq!(transcript_files(&projects).len(), 1);
    }
}
