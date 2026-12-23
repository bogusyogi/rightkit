use crate::freshness::GraphState;
use serde_json::{json, Value};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const MAX_FILES: usize = 4_000;
pub const MAX_FILE_BYTES: u64 = 512 * 1024;
pub const MAX_HITS: usize = 40;
pub const MAX_LINE_CHARS: usize = 240;

const SKIPPED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    ".venv",
    "venv",
    "__pycache__",
    ".cache",
];

pub fn graph_needs_plain_search(state: GraphState) -> bool {
    !matches!(state, GraphState::Clean | GraphState::DirtyOverlay)
}

pub fn graph_status_needs_plain_search(status: Option<&Value>) -> bool {
    !matches!(
        status
            .and_then(|status| status.get("state"))
            .and_then(Value::as_str),
        Some("fresh")
    )
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlainSearchHit {
    pub path: String,
    pub line: usize,
    pub text: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlainSearchReceipt {
    pub reason: String,
    pub files_scanned: usize,
    pub files_skipped_large: usize,
    pub files_skipped_binary: usize,
    pub files_unreadable: usize,
    pub truncated_files: bool,
    pub truncated_hits: bool,
    pub hits: Vec<PlainSearchHit>,
}

impl PlainSearchReceipt {
    pub fn to_json(&self) -> Value {
        json!({
            "mode": "plain_search",
            "source": "worktree_files",
            "reason": self.reason,
            "filesScanned": self.files_scanned,
            "filesSkippedLarge": self.files_skipped_large,
            "filesSkippedBinary": self.files_skipped_binary,
            "filesUnreadable": self.files_unreadable,
            "truncatedFiles": self.truncated_files,
            "truncatedHits": self.truncated_hits,
            "hits": self.hits.iter().map(|hit| json!({
                "path": hit.path,
                "line": hit.line,
                "text": hit.text,
            })).collect::<Vec<_>>(),
        })
    }

    pub fn notice(&self, subject: &str) -> String {
        format!(
            "{subject} unavailable ({}); answered by plain search over {} worktree files, {} hits{}.",
            self.reason,
            self.files_scanned,
            self.hits.len(),
            if self.truncated_files || self.truncated_hits {
                ", truncated"
            } else {
                ""
            }
        )
    }
}

fn terms(query: &str) -> Vec<String> {
    query
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|term| term.chars().count() >= 2)
        .map(str::to_lowercase)
        .collect()
}

fn collect_files(root: &Path, receipt: &mut PlainSearchReceipt) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            receipt.files_unreadable += 1;
            continue;
        };
        let mut children: Vec<_> = entries.flatten().collect();
        children.sort_by_key(|entry| entry.file_name());
        for entry in children {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                continue;
            }
            let path = entry.path();
            if kind.is_dir() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if !SKIPPED_DIRS.iter().any(|skipped| *skipped == name) {
                    pending.push(path);
                }
            } else if kind.is_file() {
                if files.len() >= MAX_FILES {
                    receipt.truncated_files = true;
                    return files;
                }
                files.push(path);
            }
        }
    }
    files
}

pub fn plain_search(root: &Path, query: &str, reason: &str) -> PlainSearchReceipt {
    let mut receipt = PlainSearchReceipt {
        reason: reason.to_owned(),
        ..PlainSearchReceipt::default()
    };
    let terms = terms(query);
    if terms.is_empty() {
        return receipt;
    }
    let files = collect_files(root, &mut receipt);
    let mut scored: Vec<(usize, PlainSearchHit)> = Vec::new();
    for path in files {
        let Ok(metadata) = fs::metadata(&path) else {
            receipt.files_unreadable += 1;
            continue;
        };
        if metadata.len() > MAX_FILE_BYTES {
            receipt.files_skipped_large += 1;
            continue;
        }
        let mut bytes = Vec::new();
        let read = fs::File::open(&path)
            .and_then(|file| file.take(MAX_FILE_BYTES).read_to_end(&mut bytes));
        if read.is_err() {
            receipt.files_unreadable += 1;
            continue;
        }
        if bytes.contains(&0) {
            receipt.files_skipped_binary += 1;
            continue;
        }
        receipt.files_scanned += 1;
        let text = String::from_utf8_lossy(&bytes);
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let path_lower = relative.to_lowercase();
        let path_bonus = terms
            .iter()
            .filter(|term| path_lower.contains(term.as_str()))
            .count();
        for (index, line) in text.lines().enumerate() {
            let lower = line.to_lowercase();
            let matched = terms
                .iter()
                .filter(|term| lower.contains(term.as_str()))
                .count();
            if matched == 0 {
                continue;
            }
            let shown: String = line.trim().chars().take(MAX_LINE_CHARS).collect();
            let shown = crate::pull::secret_check::redact(&shown).0;
            scored.push((
                matched * 4 + path_bonus,
                PlainSearchHit {
                    path: relative.clone(),
                    line: index + 1,
                    text: shown,
                },
            ));
        }
    }
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.path.cmp(&b.1.path))
            .then_with(|| a.1.line.cmp(&b.1.line))
    });
    receipt.truncated_hits = scored.len() > MAX_HITS;
    receipt.hits = scored
        .into_iter()
        .take(MAX_HITS)
        .map(|(_, hit)| hit)
        .collect();
    receipt
}
