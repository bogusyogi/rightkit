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
            let Ok(text) = std::fs::read_to_string(&real) else {
                continue;
            };
            for line in text.lines().filter(|line| !line.trim().is_empty()) {
                match serde_json::from_str::<Value>(line) {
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
    let mut stack = vec![projects.to_path_buf()];
    while let Some(dir) = stack.pop() {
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

    fn assistant(id: &str, request: &str, input: u64, output: u64) -> String {
        serde_json::json!({
            "type": "assistant",
            "requestId": request,
            "message": {"id": id, "role": "assistant", "usage": {
                "input_tokens": input, "output_tokens": output,
                "cache_read_input_tokens": 100, "cache_creation_input_tokens": 10}}
        })
        .to_string()
    }

    fn write_transcript(home: &Path, project: &str, session: &str, lines: &[String]) {
        let dir = home.join("projects").join(project);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{session}.jsonl")), lines.join("\n")).unwrap();
    }

    fn account(id: &str, home: &Path) -> ClaudeAccountHome {
        ClaudeAccountHome {
            account_id: id.into(),
            home: home.into(),
        }
    }

    #[test]
    fn sums_assistant_usage_per_account() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        write_transcript(
            &a,
            "-work-x",
            "s1",
            &[
                assistant("m1", "r1", 5, 7),
                r#"{"type":"user","message":{"role":"user","content":"hi"}}"#.into(),
                assistant("m2", "r2", 1, 2),
            ],
        );
        write_transcript(&b, "-work-y", "s2", &[assistant("m9", "r9", 40, 50)]);
        let rows = scan_claude_account_usage(&[
            account("subscription/claude/a", &a),
            account("subscription/claude/b", &b),
        ]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].messages, 2);
        assert_eq!(rows[0].input_tokens, 6);
        assert_eq!(rows[0].output_tokens, 9);
        assert_eq!(rows[0].cache_read_input_tokens, 200);
        assert_eq!(rows[0].cache_creation_input_tokens, 20);
        assert_eq!(rows[1].input_tokens, 40);
        assert_eq!(rows[1].transcript_files, 1);
    }

    #[test]
    fn a_message_repeated_by_a_resumed_session_counts_once() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        let line = assistant("m1", "r1", 5, 7);
        write_transcript(&a, "p", "first", std::slice::from_ref(&line));
        write_transcript(&a, "p", "resumed", &[line, assistant("m2", "r2", 1, 1)]);
        let rows = scan_claude_account_usage(&[account("a", &a)]);
        assert_eq!(rows[0].messages, 2);
        assert_eq!(rows[0].input_tokens, 6);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_alias_shows_one_bar_per_account() {
        // A symlinked alias does not double the totals: a project directory alias inside one
        // home, or a second account pointing at the same home.
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        write_transcript(&real, "-work-x", "s1", &[assistant("m1", "r1", 5, 7)]);
        std::os::unix::fs::symlink(
            real.join("projects").join("-work-x"),
            real.join("projects").join("-work-x-alias"),
        )
        .unwrap();
        let alias_home = dir.path().join("alias-home");
        std::os::unix::fs::symlink(&real, &alias_home).unwrap();

        let rows = scan_claude_account_usage(&[
            account("subscription/claude/real", &real),
            account("subscription/claude/alias", &alias_home),
        ]);
        assert_eq!(rows[0].messages, 1, "project alias read once");
        assert_eq!(rows[0].transcript_files, 1);
        assert_eq!(rows[0].alias_of, None);
        assert_eq!(
            rows[1].alias_of.as_deref(),
            Some("subscription/claude/real")
        );
        assert_eq!(rows[1].messages, 0);
        assert_eq!(rows[1].input_tokens, 0);
    }

    #[test]
    fn only_transcript_files_under_projects_are_read() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        write_transcript(&a, "p", "s1", &[assistant("m1", "r1", 3, 4)]);
        // Files that must never be opened or counted: credentials, settings, other extensions,
        // and a transcript-looking file outside `projects`.
        std::fs::write(a.join(".credentials.json"), r#"{"claudeAiOauth":"secret"}"#).unwrap();
        std::fs::write(a.join("settings.json"), "{}").unwrap();
        std::fs::write(a.join("stray.jsonl"), assistant("x", "x", 999, 999)).unwrap();
        std::fs::write(
            a.join("projects").join("p").join("notes.txt"),
            assistant("y", "y", 999, 999),
        )
        .unwrap();
        let rows = scan_claude_account_usage(&[account("a", &a)]);
        assert_eq!(rows[0].transcript_files, 1);
        assert_eq!(rows[0].messages, 1);
        assert_eq!(rows[0].input_tokens, 3);
    }

    #[test]
    fn a_truncated_tail_is_skipped_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a");
        write_transcript(
            &a,
            "p",
            "s1",
            &[
                assistant("m1", "r1", 3, 4),
                r#"{"type":"assistant","mess"#.into(),
            ],
        );
        let rows = scan_claude_account_usage(&[account("a", &a)]);
        assert_eq!(rows[0].messages, 1);
        assert_eq!(rows[0].skipped_lines, 1);
    }

    #[test]
    fn a_missing_home_scans_to_zero() {
        let dir = tempfile::tempdir().unwrap();
        let rows = scan_claude_account_usage(&[account("gone", &dir.path().join("gone"))]);
        assert_eq!(
            rows[0],
            ClaudeAccountUsage {
                account_id: "gone".into(),
                ..ClaudeAccountUsage::default()
            }
        );
    }
}
