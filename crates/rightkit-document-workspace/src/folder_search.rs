//! Text search inside every text file of one folder, including its subfolders.
//!
//! Access: the user chose the folder in the sidebar, and opening a supported file grants it
//! elsewhere (`explorer_open_file`), so this search does not widen that boundary. It reads
//! supported text files under the canonical root, and each file's canonical path must stay inside
//! that root. It never mints a grant and never returns anything but matching line text. A root
//! that is a filesystem root, or is not a directory, is refused.
//!
//! Skipped: symbolic links (never followed or searched), hidden entries, `node_modules`, `target`,
//! binary files (a NUL byte in the first 8 KiB), files over 8 MiB, and any extension that is not a
//! text format. PDF and Word files are never read.
//!
//! Matching: literal text, or a regular expression (`pattern`). Match case and whole word apply to
//! both. A pattern is matched one line at a time, so it cannot match across a line break. Empty
//! matches are skipped. Patterns are compiled with size limits, so a hostile pattern fails with an
//! error instead of exhausting memory.
//!
//! Results arrive in batches through the `emit` callback, which returns `false` to stop. `cancel`
//! stops the search from another thread. Budgets are constants in this file.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::error::{broker_error, WorkspaceError};
use crate::grants::PathGrants;

/// Longest accepted search text, in characters.
pub const MAX_QUERY_CHARS: usize = 256;
/// Files larger than this are skipped, not truncated.
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Stop once this many file bytes have been read.
pub const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
/// Stop once this many text files have been considered.
pub const MAX_FILES_VISITED: u32 = 20_000;
/// Stop once this many matches have been reported.
pub const MAX_MATCHES: u32 = 2_000;
/// Emit a batch once this many matches are waiting.
pub const BATCH_MATCHES: u32 = 100;
/// Characters of line text shown before a match.
pub const SHOWN_CONTEXT_CHARS: usize = 60;
/// Most characters of line text returned for one match.
pub const MAX_SHOWN_CHARS: usize = 240;
/// Compiled-size and DFA-size limit for a pattern, in bytes.
pub const REGEX_SIZE_LIMIT: usize = 10 * 1024 * 1024;
/// Leading bytes checked for a NUL byte before a file is treated as binary.
const BINARY_PROBE_BYTES: usize = 8 * 1024;
/// Folder names pruned from the walk (hidden names are pruned separately).
const SKIPPED_DIR_NAMES: [&str; 2] = ["node_modules", "target"];
/// Extensions of text formats. PDF and Word files are deliberately absent.
pub const TEXT_EXTENSIONS: &[&str] = &[
    "md", "mdx", "markdown", "txt", "text", "log", "csv", "tsv", "json", "jsonc", "jsonl", "xml",
    "srt", "vtt", "yml", "yaml", "toml", "ini", "cfg", "conf", "css", "scss", "less", "js", "jsx",
    "ts", "tsx", "mjs", "cjs", "vue", "svelte", "py", "rb", "php", "java", "kt", "c", "h", "cpp",
    "cc", "hpp", "rs", "go", "swift", "sh", "bash", "zsh", "sql", "lua", "html", "htm",
];

/// A search request from the sidebar.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderSearchRequest {
    /// The folder the user opened in the sidebar, as the host spells it.
    pub root: String,
    /// Literal text, or a regular expression when `pattern` is set. Never empty.
    pub query: String,
    #[serde(default)]
    pub match_case: bool,
    #[serde(default)]
    pub whole_word: bool,
    #[serde(default)]
    pub pattern: bool,
}

/// One match. `line` is 1-based. `start` and `end` are character offsets into `text`, so the
/// caller can highlight `text` without UTF-16 arithmetic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderMatch {
    pub line: u32,
    pub text: String,
    pub start: u32,
    pub end: u32,
}

/// The matches of one file, in file order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderFileHit {
    /// Display path as the grants seam spells it.
    pub path: String,
    pub matches: Vec<FolderMatch>,
}

/// Running totals, sent with every batch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderSearchStats {
    pub files_visited: u32,
    pub files_searched: u32,
    pub matches: u32,
    pub skipped_binary: u32,
    pub skipped_too_large: u32,
    /// Entries that could not be listed or read.
    pub unreadable: u32,
}

/// Why the search ended. Sent once, in the final batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FolderSearchEnd {
    Complete,
    /// A budget was reached; the results are partial.
    LimitReached,
    Cancelled,
}

/// One batch of results. `end` is set only on the final batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderSearchBatch {
    pub hits: Vec<FolderFileHit>,
    pub stats: FolderSearchStats,
    pub end: Option<FolderSearchEnd>,
}

/// One batch tagged with the search it belongs to, the payload a host emits to the window that
/// started the search.
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FolderSearchBatchEvent {
    pub search_id: u32,
    pub batch: FolderSearchBatch,
}

struct Running {
    search_id: u32,
    cancel: Arc<AtomicBool>,
}

/// The running search of each window, keyed by window label: one search at a time per window.
#[derive(Default)]
pub struct FolderSearches(Mutex<HashMap<String, Running>>);

impl FolderSearches {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Running>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Record a new search for the window, cancel the window's previous one and return the flag
    /// to hand to [`run_folder_search`].
    pub fn begin(&self, label: &str, search_id: u32) -> Arc<AtomicBool> {
        let cancel = Arc::new(AtomicBool::new(false));
        let running = Running {
            search_id,
            cancel: Arc::clone(&cancel),
        };
        if let Some(previous) = self.lock().insert(label.to_string(), running) {
            previous.cancel.store(true, Ordering::Relaxed);
        }
        cancel
    }

    /// Stop the window's search if it is `search_id`.
    pub fn cancel(&self, label: &str, search_id: u32) {
        if let Some(running) = self.lock().get(label) {
            if running.search_id == search_id {
                running.cancel.store(true, Ordering::Relaxed);
            }
        }
    }

    /// Forget the search when it ends, unless the window has already started a newer one.
    pub fn finish(&self, label: &str, search_id: u32) {
        let mut map = self.lock();
        if map.get(label).is_some_and(|r| r.search_id == search_id) {
            map.remove(label);
        }
    }

    /// The id of the window's search that is still registered, if any.
    pub fn running(&self, label: &str) -> Option<u32> {
        self.lock().get(label).map(|r| r.search_id)
    }
}

/// Search one folder. Blocking: the host runs it on its blocking pool.
///
/// `emit` receives each batch and returns `false` to stop. The final batch always carries `end`
/// unless `emit` already returned `false`.
pub fn run_folder_search(
    req: &FolderSearchRequest,
    grants: &dyn PathGrants,
    cancel: &AtomicBool,
    emit: &mut dyn FnMut(FolderSearchBatch) -> bool,
) -> Result<(), WorkspaceError> {
    if req.query.is_empty() {
        return Err(WorkspaceError::Other(
            "Type some text to search for.".to_string(),
        ));
    }
    if req.query.chars().count() > MAX_QUERY_CHARS {
        return Err(WorkspaceError::Other(format!(
            "The search text is too long. Use at most {MAX_QUERY_CHARS} characters."
        )));
    }
    let matcher = Matcher::new(req)?;

    // Canonicalize only; this is not a grant check.
    let root = grants
        .normalize_existing_file(&req.root)
        .map_err(broker_error)?;
    if root.parent().is_none() {
        return Err(WorkspaceError::Other(
            "Open a folder inside your files. The top of a drive cannot be searched.".to_string(),
        ));
    }
    if !root.is_dir() {
        return Err(WorkspaceError::FileNotFound(format!(
            "not a folder: {}",
            req.root
        )));
    }

    let mut stats = FolderSearchStats::default();
    let mut batcher = Batcher::default();
    let mut end = FolderSearchEnd::Complete;
    let mut total_bytes: u64 = 0;

    let walk = WalkDir::new(&root)
        .follow_links(false)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !is_skipped_name(&e.file_name().to_string_lossy()));

    for entry in walk {
        if cancel.load(Ordering::Relaxed) {
            end = FolderSearchEnd::Cancelled;
            break;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => {
                stats.unreadable += 1;
                continue;
            }
        };
        if !entry.file_type().is_file() || entry.path_is_symlink() {
            continue;
        }
        if !is_text_name(&entry.file_name().to_string_lossy()) {
            continue;
        }
        if stats.files_visited >= MAX_FILES_VISITED || total_bytes >= MAX_TOTAL_BYTES {
            end = FolderSearchEnd::LimitReached;
            break;
        }
        stats.files_visited += 1;

        let canon = match std::fs::canonicalize(entry.path()) {
            Ok(path) => path,
            Err(_) => {
                stats.unreadable += 1;
                continue;
            }
        };
        if !canon.starts_with(&root) {
            // A link target outside the folder: never read it.
            continue;
        }
        let bytes = match read_bounded(&canon) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                stats.skipped_too_large += 1;
                continue;
            }
            Err(_) => {
                stats.unreadable += 1;
                continue;
            }
        };
        total_bytes += bytes.len() as u64;
        if looks_binary(&bytes) {
            stats.skipped_binary += 1;
            continue;
        }
        stats.files_searched += 1;

        let text = String::from_utf8_lossy(&bytes);
        let mut found = Vec::new();
        let budget = MAX_MATCHES.saturating_sub(stats.matches);
        match scan_text(&text, &matcher, cancel, budget, &mut found) {
            ScanEnd::Done => {}
            ScanEnd::Cancelled => end = FolderSearchEnd::Cancelled,
            ScanEnd::Limit => end = FolderSearchEnd::LimitReached,
        }
        if !found.is_empty() {
            stats.matches += found.len() as u32;
            let hit = FolderFileHit {
                path: grants.path_to_string(&canon),
                matches: found,
            };
            if !batcher.push(hit, &stats, emit) {
                return Ok(());
            }
        }
        if end != FolderSearchEnd::Complete {
            break;
        }
    }

    batcher.finish(&stats, end, emit);
    Ok(())
}

/// Literal text or a compiled pattern.
enum Matcher {
    Literal {
        /// Folded when match case is off.
        needle: Vec<char>,
        match_case: bool,
        whole_word: bool,
    },
    Pattern(Regex),
}

impl Matcher {
    fn new(req: &FolderSearchRequest) -> Result<Self, WorkspaceError> {
        if req.pattern {
            let source = if req.whole_word {
                format!(r"\b(?:{})\b", req.query)
            } else {
                req.query.clone()
            };
            let regex = RegexBuilder::new(&source)
                .case_insensitive(!req.match_case)
                .size_limit(REGEX_SIZE_LIMIT)
                .dfa_size_limit(REGEX_SIZE_LIMIT)
                .build()
                .map_err(|e| {
                    let text = e.to_string();
                    let reason = text
                        .lines()
                        .rfind(|l| !l.trim().is_empty())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    WorkspaceError::Other(format!("This pattern is not valid: {reason}"))
                })?;
            return Ok(Matcher::Pattern(regex));
        }
        let chars: Vec<char> = req.query.chars().collect();
        let needle = if req.match_case {
            chars
        } else {
            chars.iter().map(|c| fold(*c)).collect()
        };
        Ok(Matcher::Literal {
            needle,
            match_case: req.match_case,
            whole_word: req.whole_word,
        })
    }

    /// Character-offset spans of every non-empty match in one line. `chars` is the line's
    /// characters; `folded` is the folded line, filled only for literal, match-case-off search.
    fn spans(&self, line: &str, chars: &[char], folded: &[char], out: &mut Vec<(usize, usize)>) {
        match self {
            Matcher::Literal {
                needle,
                match_case,
                whole_word,
            } => {
                let n = needle.len();
                let hay: &[char] = if *match_case { chars } else { folded };
                if n == 0 {
                    return;
                }
                let mut i = 0usize;
                while i + n <= hay.len() {
                    if &hay[i..i + n] == needle.as_slice()
                        && (!*whole_word || word_bounded(chars, i, n))
                    {
                        out.push((i, i + n));
                        i += n;
                    } else {
                        i += 1;
                    }
                }
            }
            Matcher::Pattern(regex) => {
                // Byte offsets to character offsets, built once and only if a match exists.
                let mut byte_to_char: Option<Vec<usize>> = None;
                for m in regex.find_iter(line) {
                    if m.start() == m.end() {
                        continue;
                    }
                    let map = byte_to_char
                        .get_or_insert_with(|| line.char_indices().map(|(b, _)| b).collect());
                    let s = map.binary_search(&m.start()).unwrap_or_else(|i| i);
                    let e = map.binary_search(&m.end()).unwrap_or_else(|i| i);
                    out.push((s, e));
                }
            }
        }
    }

    fn needs_folded(&self) -> bool {
        matches!(
            self,
            Matcher::Literal {
                match_case: false,
                ..
            }
        )
    }
}

/// Collects hits and sends a batch once enough matches are waiting.
#[derive(Default)]
struct Batcher {
    hits: Vec<FolderFileHit>,
    pending: u32,
}

impl Batcher {
    /// Queue one file's hits. Returns `false` when the callback asked to stop.
    fn push(
        &mut self,
        hit: FolderFileHit,
        stats: &FolderSearchStats,
        emit: &mut dyn FnMut(FolderSearchBatch) -> bool,
    ) -> bool {
        self.pending += hit.matches.len() as u32;
        self.hits.push(hit);
        if self.pending >= BATCH_MATCHES {
            return self.send(stats, None, emit);
        }
        true
    }

    fn finish(
        &mut self,
        stats: &FolderSearchStats,
        end: FolderSearchEnd,
        emit: &mut dyn FnMut(FolderSearchBatch) -> bool,
    ) {
        self.send(stats, Some(end), emit);
    }

    fn send(
        &mut self,
        stats: &FolderSearchStats,
        end: Option<FolderSearchEnd>,
        emit: &mut dyn FnMut(FolderSearchBatch) -> bool,
    ) -> bool {
        let batch = FolderSearchBatch {
            hits: std::mem::take(&mut self.hits),
            stats: stats.clone(),
            end,
        };
        self.pending = 0;
        emit(batch)
    }
}

enum ScanEnd {
    Done,
    Cancelled,
    Limit,
}

/// Find every match in `text`, one row per occurrence. Stops at `budget` matches.
fn scan_text(
    text: &str,
    matcher: &Matcher,
    cancel: &AtomicBool,
    budget: u32,
    out: &mut Vec<FolderMatch>,
) -> ScanEnd {
    let mut found: u32 = 0;
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for (index, raw) in text.split('\n').enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return ScanEnd::Cancelled;
        }
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let chars: Vec<char> = line.chars().collect();
        let folded: Vec<char> = if matcher.needs_folded() {
            chars.iter().map(|c| fold(*c)).collect()
        } else {
            Vec::new()
        };
        spans.clear();
        matcher.spans(line, &chars, &folded, &mut spans);
        let line_no = u32::try_from(index + 1).unwrap_or(u32::MAX);
        for &(start, end) in &spans {
            if found >= budget {
                return ScanEnd::Limit;
            }
            out.push(window(line_no, &chars, start, end));
            found += 1;
        }
    }
    ScanEnd::Done
}

/// One match with up to [`SHOWN_CONTEXT_CHARS`] characters of lead-in, at most
/// [`MAX_SHOWN_CHARS`] characters in all, and the highlight offsets relative to that text.
fn window(line: u32, chars: &[char], start: usize, end: usize) -> FolderMatch {
    let from = start.saturating_sub(SHOWN_CONTEXT_CHARS);
    let mut to = (from + MAX_SHOWN_CHARS).min(chars.len());
    if to < end {
        to = end;
    }
    let text: String = chars[from..to].iter().collect();
    FolderMatch {
        line,
        text,
        start: (start - from) as u32,
        end: (end - from) as u32,
    }
}

/// Simple case folding: the first lowercase character, one for one, so folded offsets equal
/// the original offsets.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn word_bounded(chars: &[char], start: usize, len: usize) -> bool {
    let before = start == 0 || !is_word(chars[start - 1]);
    let after = start + len >= chars.len() || !is_word(chars[start + len]);
    before && after
}

fn is_skipped_name(name: &str) -> bool {
    name.starts_with('.') || SKIPPED_DIR_NAMES.contains(&name)
}

fn is_text_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| TEXT_EXTENSIONS.iter().any(|t| t.eq_ignore_ascii_case(ext)))
}

fn looks_binary(bytes: &[u8]) -> bool {
    let probe = &bytes[..bytes.len().min(BINARY_PROBE_BYTES)];
    probe.contains(&0)
}

/// Read a file up to [`MAX_FILE_BYTES`]. `Ok(None)` when it is larger.
fn read_bounded(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Ok(None);
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod registry_tests {
    use super::*;

    #[test]
    fn a_new_search_cancels_only_the_same_windows_previous_one() {
        let searches = FolderSearches::default();
        let first = searches.begin("main", 1);
        let other = searches.begin("second", 1);
        let next = searches.begin("main", 2);
        assert!(first.load(Ordering::Relaxed));
        assert!(!next.load(Ordering::Relaxed));
        assert!(!other.load(Ordering::Relaxed));
        assert_eq!(searches.running("main"), Some(2));
    }

    #[test]
    fn cancel_and_finish_ignore_a_stale_id() {
        let searches = FolderSearches::default();
        searches.begin("main", 1);
        let current = searches.begin("main", 2);
        searches.cancel("main", 1);
        searches.finish("main", 1);
        assert!(!current.load(Ordering::Relaxed));
        assert_eq!(searches.running("main"), Some(2));
        searches.cancel("main", 2);
        assert!(current.load(Ordering::Relaxed));
        searches.finish("main", 2);
        assert_eq!(searches.running("main"), None);
        searches.cancel("main", 2);
    }

    #[test]
    fn a_batch_event_serializes_in_camel_case() {
        let value = serde_json::to_value(FolderSearchBatchEvent {
            search_id: 7,
            batch: FolderSearchBatch {
                hits: Vec::new(),
                stats: FolderSearchStats::default(),
                end: None,
            },
        })
        .unwrap();
        assert_eq!(value["searchId"], 7);
        assert!(value.get("batch").is_some());
    }
}
