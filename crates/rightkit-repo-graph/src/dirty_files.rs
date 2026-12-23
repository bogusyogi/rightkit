//! Native port of `blueprint/src/sources/dirty-files.mjs` and the candidate helpers of
//! `sources/_shared.mjs` it uses.
//!
//! The working-tree overlay a published generation does not know about yet: the files
//! `git status` reports as changed, each with its diff against HEAD (bounded per file), as typed
//! `dirty_overlay` context candidates. It never ranks: the provider score is a fixed function of
//! the status.

use crate::git_command::{plain_path, run_git};
use serde_json::{json, Value};
use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;
use xxhash_rust::xxh3::xxh3_128;

pub const ADAPTER_ID: &str = "membrane-sources/dirty-files";
pub const ADAPTER_LAYER: u8 = 1;
pub const DEFAULT_DIFF_BYTE_CAP: usize = 4000;
pub const DEFAULT_MAX_OVERLAY: usize = 25;
const TRUNCATION_MARKER: &str = "\n\n[…diff truncated; per-file byte cap applied…]";
const GIT_TIMEOUT: Duration = Duration::from_millis(5_000);
const GIT_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const FILE_ONLY_EXTENSIONS: [&str; 20] = [
    "md", "markdown", "txt", "json", "jsonl", "yaml", "yml", "toml", "html", "css", "svg", "sh",
    "ps1", "bat", "sql", "csv", "tsv", "xml", "ts", "tsx",
];
const CODE_EXTENSIONS: [&str; 4] = ["js", "jsx", "mjs", "cjs"];

/// One path `git status` reports, with the legacy status word (`untracked`, `deleted`, `renamed`,
/// `added`, `copied`, `modified_both`, `staged`, `modified`, `other`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirtyEntry {
    pub path: String,
    pub status: &'static str,
}

pub(crate) fn xxh3_hex(text: &str) -> String {
    format!("{:032x}", xxh3_128(text.as_bytes()))
}

pub(crate) fn normalize_path(value: &str) -> String {
    let replaced = value.replace('\\', "/");
    replaced.strip_prefix("./").unwrap_or(&replaced).to_owned()
}

/// A repository-relative path that stays inside the root: not absolute, no `..` component.
pub(crate) fn safe_relative(path: &str) -> Option<String> {
    let normalized = normalize_path(path);
    if normalized.is_empty()
        || normalized.starts_with('/')
        || normalized.as_bytes().get(1) == Some(&b':')
        || normalized.split('/').any(|part| part == "..")
    {
        return None;
    }
    Some(normalized)
}

/// True for a path the overlay adapters surface: not under an ignored directory, not a
/// canonically ignored file, and with an extension of the legacy supported set or a known
/// language.
pub(crate) fn is_overlay_path(path: &str) -> bool {
    if path.is_empty() || path.ends_with('/') {
        return false;
    }
    let top = path.split('/').next().unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or(path);
    if crate::graph::is_canonical_ignored_dir(top)
        || crate::graph::is_canonical_ignored_file(path, name)
    {
        return false;
    }
    let Some(dot) = path.rfind('.') else {
        return false;
    };
    let extension = path[dot + 1..].to_ascii_lowercase();
    FILE_ONLY_EXTENSIONS.contains(&extension.as_str())
        || CODE_EXTENSIONS.contains(&extension.as_str())
        || crate::lib_cli_languages::language_by_extension(&extension)
            .get("fallback")
            .and_then(Value::as_bool)
            == Some(false)
}

fn classify(x: char, y: char) -> &'static str {
    if x == '?' && y == '?' {
        "untracked"
    } else if x == 'D' || y == 'D' {
        "deleted"
    } else if x == 'R' {
        "renamed"
    } else if x == 'A' {
        "added"
    } else if x == 'C' {
        "copied"
    } else if x == 'M' && y == 'M' {
        "modified_both"
    } else if x == 'M' {
        "staged"
    } else if y == 'M' {
        "modified"
    } else {
        "other"
    }
}

/// Parse `git status --porcelain=v1 -z` output. A rename or copy record is `XY new\0old\0`; the
/// new path is the entry.
pub fn parse_porcelain(bytes: &[u8]) -> Vec<DirtyEntry> {
    let text = String::from_utf8_lossy(bytes);
    let fields: Vec<&str> = text.split('\0').collect();
    let mut entries = Vec::new();
    let mut index = 0usize;
    while index < fields.len() {
        let field = fields[index];
        index += 1;
        let mut chars = field.chars();
        let (Some(x), Some(y)) = (chars.next(), chars.next()) else {
            continue;
        };
        if field.len() < 4 || field.as_bytes()[2] != b' ' {
            continue;
        }
        if x == 'R' || x == 'C' {
            index += 1;
        }
        let path = normalize_path(field[3..].trim());
        if path.is_empty() {
            continue;
        }
        entries.push(DirtyEntry {
            path,
            status: classify(x, y),
        });
    }
    entries
}

pub(crate) fn run_git_text(root: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let root = plain_path(root);
    let output = run_git(
        Some(&root),
        args.iter().map(OsStr::new),
        Some(GIT_TIMEOUT),
        GIT_OUTPUT_BYTES,
    )
    .ok()?;
    (!output.truncated).then_some(output.bytes)
}

/// The entries `git status` reports in `root`, or `None` when git is unavailable.
pub fn status_entries(root: &Path) -> Option<Vec<DirtyEntry>> {
    let bytes = run_git_text(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignored=no",
        ],
    )?;
    Some(parse_porcelain(&bytes))
}

struct Diff {
    text: String,
    bytes: usize,
}

fn diff_for_file(root: &Path, path: &str, byte_cap: usize) -> Option<Diff> {
    let bytes = run_git_text(
        root,
        &["diff", "--no-color", "--no-ext-diff", "HEAD", "--", path],
    )?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if text.is_empty() {
        return None;
    }
    let length = text.chars().count();
    let shown = if length > byte_cap {
        let mut cut: String = text.chars().take(byte_cap).collect();
        cut.push_str(TRUNCATION_MARKER);
        cut
    } else {
        text
    };
    Some(Diff {
        text: shown,
        bytes: length,
    })
}

fn score_for_status(status: &str) -> f64 {
    match status {
        "modified" | "modified_both" | "staged" => 0.95,
        "added" | "renamed" => 0.92,
        "copied" => 0.85,
        "untracked" => 0.7,
        "deleted" => 0.6,
        _ => 0.5,
    }
}

/// A typed `ContextCandidate` v1 record, as `makeCandidate` builds it.
pub(crate) struct CandidateSource<'a> {
    pub(crate) adapter: &'a str,
    pub(crate) layer: u8,
    pub(crate) source_kind: &'a str,
    pub(crate) source_path: &'a str,
    pub(crate) resolver: &'a str,
}

pub(crate) struct CandidateBody<'a> {
    pub(crate) text: &'a str,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    pub(crate) body_hash: &'a str,
    pub(crate) estimated_tokens: usize,
}

pub(crate) fn make_candidate(
    source: CandidateSource<'_>,
    provider_score: f64,
    score_components: Value,
    body: CandidateBody<'_>,
) -> Value {
    let CandidateSource {
        adapter,
        layer,
        source_kind,
        source_path,
        resolver,
    } = source;
    let CandidateBody {
        text,
        start_line,
        end_line,
        body_hash,
        estimated_tokens,
    } = body;
    json!({
        "id": format!("{adapter}:{source_path}"),
        "layer": layer,
        "sourceKind": source_kind,
        "sourceRef": format!("{source_path}:{start_line}-{end_line}"),
        "sourceHash": format!("xxh128:{body_hash}"),
        "trustClass": "workspace_tracked",
        "instructionPolicy": "data_only",
        "providerScore": provider_score.clamp(0.0, 1.0),
        "scoreComponents": score_components,
        "estimatedTokens": estimated_tokens.max(1),
        "protected": false,
        "exact": true,
        "recoverable": true,
        "resolver": resolver,
        "text": text,
    })
}

/// Names-only summary of what the tracked-only graph omits: `dirtyTracked` (modified, staged,
/// renamed, copied or deleted tracked files) and `untracked`, each path in one bucket.
pub fn working_tree_summary(root: &Path) -> Value {
    let Some(entries) = status_entries(root) else {
        return json!({"available": false, "dirtyTracked": [], "untracked": []});
    };
    let mut dirty = Vec::new();
    let mut untracked = Vec::new();
    let exclude = crate::analysis_scope::RepositoryExclude::load(root);
    for entry in entries {
        if exclude.withholds(&entry.path) {
            continue;
        }
        if entry.status == "untracked" {
            untracked.push(entry.path);
        } else {
            dirty.push(entry.path);
        }
    }
    dirty.sort();
    untracked.sort();
    json!({"available": true, "dirtyTracked": dirty, "untracked": untracked})
}

/// The dirty-files adapter: candidates and omissions. `max_overlay` bounds the candidates (the
/// rest is the omission `dirty_overlay_limit`).
pub fn produce(root: &Path, diff_byte_cap: usize, max_overlay: usize) -> Value {
    let Some(entries) = status_entries(root) else {
        return json!({"candidates": [], "omissions": []});
    };
    let mut candidates = Vec::new();
    let mut omissions = Vec::new();
    let mut skipped = 0usize;
    let exclude = crate::analysis_scope::RepositoryExclude::load(root);
    for entry in entries {
        if !is_overlay_path(&entry.path) {
            continue;
        }
        let Some(safe) = safe_relative(&entry.path) else {
            omissions.push(json!({"id": format!("{ADAPTER_ID}:{}", entry.path),
                "layer": ADAPTER_LAYER, "reason": "dirty_outside_scope"}));
            continue;
        };
        // An excluded file yields no text and no path, not even an omission.
        if exclude.file_excluded(&safe) {
            continue;
        }
        let absolute = root.join(&safe);
        if !absolute.exists() && entry.status != "deleted" {
            omissions.push(json!({"id": format!("{ADAPTER_ID}:{safe}"),
                "layer": ADAPTER_LAYER, "reason": "dirty_missing"}));
            continue;
        }
        if candidates.len() >= max_overlay {
            skipped += 1;
            continue;
        }
        let size = std::fs::metadata(&absolute)
            .map(|meta| meta.len())
            .unwrap_or(0);
        let diff = if matches!(entry.status, "untracked" | "added" | "deleted") {
            None
        } else {
            diff_for_file(root, &safe, diff_byte_cap)
        };
        let (text, end_line, bytes) = match diff {
            Some(diff) => {
                let lines = diff.text.lines().count().max(1);
                (diff.text, lines, diff.bytes)
            }
            None if entry.status == "deleted" => {
                (format!("// dirty status: deleted\n// path: {safe}"), 1, 0)
            }
            None if matches!(entry.status, "added" | "untracked") => (
                format!(
                    "// dirty status: {}\n// path: {safe}\n// size: {size} bytes\n// (no diff vs HEAD — file is new in the working tree)",
                    entry.status
                ),
                1,
                0,
            ),
            None => (
                format!("// dirty status: {}\n// path: {safe}", entry.status),
                1,
                0,
            ),
        };
        let score = score_for_status(entry.status);
        let tokens = if bytes > 0 {
            ((bytes as f64) / 3.5).round() as usize
        } else {
            end_line
        };
        candidates.push(make_candidate(
            CandidateSource {
                adapter: ADAPTER_ID,
                layer: ADAPTER_LAYER,
                source_kind: "dirty_overlay",
                source_path: &safe,
                resolver: &format!("git status --porcelain -- {safe}"),
            },
            score,
            json!({"overlay": score, "freshness": 1.0}),
            CandidateBody {
                text: &text,
                start_line: 1,
                end_line,
                body_hash: &xxh3_hex(&text),
                estimated_tokens: tokens,
            },
        ));
    }
    if skipped > 0 {
        omissions.push(
            json!({"id": format!("{ADAPTER_ID}:limit"), "layer": ADAPTER_LAYER,
            "reason": "dirty_overlay_limit", "count": skipped}),
        );
    }
    json!({"candidates": candidates, "omissions": omissions})
}
