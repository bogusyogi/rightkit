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

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::Read;
use std::ops::ControlFlow;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::error::WorkspaceError;
use crate::explorer::{entry_path, require_open_links, require_opened_folder};
use crate::grants::PathGrants;
use crate::store::Db;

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
/// Check the cancellation flag every this many loop steps within a single line (power of two).
const CANCEL_CHECK_INTERVAL: usize = 4096;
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
    db: &Db,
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

    // A network root is judged by its text, as listing a folder is, before anything looks at it.
    require_opened_folder(db, grants, &req.root)?;
    require_open_links(db, grants, &req.root)?;
    // Canonicalize only; this is not a grant check. Not through the grants: a host's
    // `normalize_existing_file` refuses a folder.
    let root = std::fs::canonicalize(&req.root).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => {
            WorkspaceError::FileNotFound(format!("folder not found: {}", req.root))
        }
        _ => e.into(),
    })?;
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
                path: hit_path(&req.root, &root, &canon, grants.path_to_string(&canon)),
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

/// A hit is spelled as the folder list spells it, so that a hit on a mapped drive can be opened.
fn hit_path(asked: &str, root: &Path, canon: &Path, real: String) -> String {
    match canon.strip_prefix(root) {
        Ok(below) => entry_path(asked, &below.to_string_lossy(), real),
        Err(_) => real,
    }
}

/// Literal text or a compiled pattern.
enum Matcher {
    Literal {
        /// Exact query string for case-sensitive search.
        needle_str: String,
        /// Folded characters for case-insensitive search.
        needle_folded: Vec<char>,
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
        let needle_folded = if req.match_case {
            Vec::new()
        } else {
            req.query.chars().map(fold).collect()
        };
        Ok(Matcher::Literal {
            needle_str: req.query.clone(),
            needle_folded,
            match_case: req.match_case,
            whole_word: req.whole_word,
        })
    }

    /// Stream non-empty match byte spans `(start_byte, end_byte)` in `line`, stopping as soon as
    /// `on_span` breaks or `cancel` is set.
    fn visit_spans(
        &self,
        line: &str,
        cancel: &AtomicBool,
        on_span: &mut impl FnMut(usize, usize) -> ControlFlow<()>,
    ) -> ScanEnd {
        match self {
            Matcher::Literal {
                needle_str,
                needle_folded,
                match_case,
                whole_word,
            } => {
                if *match_case {
                    if needle_str.is_empty() {
                        return ScanEnd::Done;
                    }
                    let mut pos = 0usize;
                    let mut steps = 0usize;
                    while pos < line.len() {
                        if steps & (CANCEL_CHECK_INTERVAL - 1) == 0
                            && cancel.load(Ordering::Relaxed)
                        {
                            return ScanEnd::Cancelled;
                        }
                        steps += 1;
                        let Some(rel) = line[pos..].find(needle_str.as_str()) else {
                            break;
                        };
                        let start = pos + rel;
                        let end = start + needle_str.len();
                        if !*whole_word || word_bounded_str(line, start, end) {
                            if on_span(start, end).is_break() {
                                return ScanEnd::Limit;
                            }
                            pos = end;
                        } else {
                            let step = line[start..].chars().next().map_or(1, char::len_utf8);
                            pos = start + step;
                        }
                    }
                    ScanEnd::Done
                } else {
                    let n = needle_folded.len();
                    if n == 0 {
                        return ScanEnd::Done;
                    }
                    let mut prev_char: Option<char> = None;
                    let mut win: VecDeque<(usize, usize, char, char)> =
                        VecDeque::with_capacity(n + 1);
                    let mut steps = 0usize;
                    for (byte_start, ch) in line.char_indices() {
                        if steps & (CANCEL_CHECK_INTERVAL - 1) == 0
                            && cancel.load(Ordering::Relaxed)
                        {
                            return ScanEnd::Cancelled;
                        }
                        steps += 1;
                        win.push_back((byte_start, byte_start + ch.len_utf8(), ch, fold(ch)));
                        if win.len() == n + 1 {
                            let matched = win
                                .iter()
                                .take(n)
                                .zip(needle_folded.iter())
                                .all(|((_, _, _, fc), nc)| fc == nc);
                            let bounded = !*whole_word
                                || (!prev_char.is_some_and(is_word) && !is_word(win[n].2));
                            if matched && bounded {
                                let start = win[0].0;
                                let end = win[n - 1].1;
                                if on_span(start, end).is_break() {
                                    return ScanEnd::Limit;
                                }
                                for _ in 0..n {
                                    if let Some((_, _, popped, _)) = win.pop_front() {
                                        prev_char = Some(popped);
                                    }
                                }
                            } else if let Some((_, _, popped, _)) = win.pop_front() {
                                prev_char = Some(popped);
                            }
                        }
                    }
                    while win.len() >= n {
                        if steps & (CANCEL_CHECK_INTERVAL - 1) == 0
                            && cancel.load(Ordering::Relaxed)
                        {
                            return ScanEnd::Cancelled;
                        }
                        steps += 1;
                        let matched = win
                            .iter()
                            .take(n)
                            .zip(needle_folded.iter())
                            .all(|((_, _, _, fc), nc)| fc == nc);
                        let after_char = win.get(n).map(|x| x.2);
                        let bounded = !*whole_word
                            || (!prev_char.is_some_and(is_word)
                                && !after_char.is_some_and(is_word));
                        if matched && bounded {
                            let start = win[0].0;
                            let end = win[n - 1].1;
                            if on_span(start, end).is_break() {
                                return ScanEnd::Limit;
                            }
                            for _ in 0..n {
                                if let Some((_, _, popped, _)) = win.pop_front() {
                                    prev_char = Some(popped);
                                }
                            }
                        } else if let Some((_, _, popped, _)) = win.pop_front() {
                            prev_char = Some(popped);
                        }
                    }
                    ScanEnd::Done
                }
            }
            Matcher::Pattern(regex) => {
                let mut steps = 0usize;
                let mut last_cancel_byte = 0usize;
                for m in regex.find_iter(line) {
                    if (steps & (CANCEL_CHECK_INTERVAL - 1) == 0
                        || m.start().saturating_sub(last_cancel_byte) >= CANCEL_CHECK_INTERVAL)
                        && cancel.load(Ordering::Relaxed)
                    {
                        return ScanEnd::Cancelled;
                    }
                    if m.start().saturating_sub(last_cancel_byte) >= CANCEL_CHECK_INTERVAL {
                        last_cancel_byte = m.start();
                    }
                    steps += 1;
                    if m.start() == m.end() {
                        continue;
                    }
                    if on_span(m.start(), m.end()).is_break() {
                        return ScanEnd::Limit;
                    }
                }
                ScanEnd::Done
            }
        }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanEnd {
    Done,
    Cancelled,
    Limit,
}

/// Find every match in `text`, one row per occurrence. Stops at `budget` matches (plus one
/// lookahead match to detect whether more matches exist).
fn scan_text(
    text: &str,
    matcher: &Matcher,
    cancel: &AtomicBool,
    budget: u32,
    out: &mut Vec<FolderMatch>,
) -> ScanEnd {
    let mut found: u32 = 0;
    for (index, raw) in text.split('\n').enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return ScanEnd::Cancelled;
        }
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let line_no = u32::try_from(index + 1).unwrap_or(u32::MAX);
        let end = matcher.visit_spans(line, cancel, &mut |start_byte, end_byte| {
            if found >= budget {
                return ControlFlow::Break(());
            }
            out.push(window(line_no, line, start_byte, end_byte));
            found += 1;
            ControlFlow::Continue(())
        });
        if end != ScanEnd::Done {
            return end;
        }
    }
    ScanEnd::Done
}

/// One match with up to [`SHOWN_CONTEXT_CHARS`] characters of lead-in, strictly capped at
/// [`MAX_SHOWN_CHARS`] characters in all, and highlight offsets clipped to the displayed slice.
fn window(line_no: u32, line: &str, start_byte: usize, end_byte: usize) -> FolderMatch {
    let match_chars = line[start_byte..end_byte].chars().count();
    let max_lead = SHOWN_CONTEXT_CHARS.min(MAX_SHOWN_CHARS.saturating_sub(match_chars));
    let mut from_byte = start_byte;
    let mut lead_chars = 0usize;
    for (idx, _) in line[..start_byte].char_indices().rev() {
        if lead_chars >= max_lead {
            break;
        }
        from_byte = idx;
        lead_chars += 1;
    }
    let mut to_byte = line.len();
    let mut shown_chars = 0usize;
    for (idx, _) in line[from_byte..].char_indices() {
        if shown_chars == MAX_SHOWN_CHARS {
            to_byte = from_byte + idx;
            break;
        }
        shown_chars += 1;
    }
    let shown_match_chars = match_chars.min(MAX_SHOWN_CHARS - lead_chars);
    FolderMatch {
        line: line_no,
        text: line[from_byte..to_byte].to_string(),
        start: lead_chars as u32,
        end: (lead_chars + shown_match_chars) as u32,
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

fn word_bounded_str(line: &str, start: usize, end: usize) -> bool {
    let before = !line[..start].chars().next_back().is_some_and(is_word);
    let after = !line[end..].chars().next().is_some_and(is_word);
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
mod tests {
    use super::*;

    #[test]
    fn a_hit_on_a_mapped_drive_keeps_the_drive() {
        let (root, hit) = (Path::new("/share"), Path::new("/share/sub/a.md"));
        let real = r"\\server\share\sub\a.md".to_string();
        let mapped = hit_path("Z:", root, hit, real.clone());
        assert!(
            mapped.starts_with("Z:") && mapped.ends_with("a.md"),
            "{mapped}"
        );
        assert_eq!(hit_path(r"\\server\share", root, hit, real.clone()), real);
        assert_eq!(
            hit_path("/share", root, hit, "/share/sub/a.md".into()),
            "/share/sub/a.md"
        );
    }

    fn req(query: &str, match_case: bool, whole_word: bool, pattern: bool) -> FolderSearchRequest {
        FolderSearchRequest {
            root: String::new(),
            query: query.to_string(),
            match_case,
            whole_word,
            pattern,
        }
    }

    #[test]
    fn dense_8mib_line_streams_with_bounded_work_and_cancellation() {
        let dense = "a".repeat(8 * 1024 * 1024);
        let cancel = AtomicBool::new(false);

        for (match_case, pattern) in [(true, false), (false, false), (false, true)] {
            let matcher = Matcher::new(&req("a", match_case, false, pattern)).unwrap();
            let mut visited = 0usize;
            let end = matcher.visit_spans(&dense, &cancel, &mut |_, _| {
                visited += 1;
                if visited > 5 {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            });
            assert_eq!(end, ScanEnd::Limit);
            assert_eq!(visited, 6, "stops at budget + 1 lookahead");

            let mut out = Vec::new();
            let scan_end = scan_text(&dense, &matcher, &cancel, 5, &mut out);
            assert_eq!(scan_end, ScanEnd::Limit);
            assert_eq!(out.len(), 5);
        }

        // Mid-line cancellation triggers periodically inside the matching loop.
        let mid_cancel = AtomicBool::new(false);
        let matcher = Matcher::new(&req("a", false, false, false)).unwrap();
        let mut seen = 0usize;
        let end = matcher.visit_spans(&dense, &mid_cancel, &mut |_, _| {
            seen += 1;
            if seen == 2 {
                mid_cancel.store(true, Ordering::Relaxed);
            }
            ControlFlow::Continue(())
        });
        assert_eq!(end, ScanEnd::Cancelled);
        assert!(seen <= CANCEL_CHECK_INTERVAL + 2);
    }

    #[test]
    fn window_enforces_max_shown_chars_for_long_literal_and_unicode_regex() {
        // 256-char Unicode literal after 80 prefix chars.
        let literal_query = "é".repeat(MAX_QUERY_CHARS);
        let line_lit = format!("{}{}{}", "α".repeat(80), literal_query, "β".repeat(80));
        let matcher_lit = Matcher::new(&req(&literal_query, true, false, false)).unwrap();
        let cancel = AtomicBool::new(false);
        let mut lit_out = Vec::new();
        assert_eq!(
            scan_text(&line_lit, &matcher_lit, &cancel, 10, &mut lit_out),
            ScanEnd::Done
        );
        assert_eq!(lit_out.len(), 1);
        let m = &lit_out[0];
        let shown_len = m.text.chars().count();
        assert_eq!(shown_len, MAX_SHOWN_CHARS);
        assert_eq!((m.start, m.end), (0, MAX_SHOWN_CHARS as u32));
        assert_eq!(m.text, "é".repeat(MAX_SHOWN_CHARS));

        // 1000-char Unicode regex match after 80 prefix chars.
        let line_rx = format!(
            "{}{}{}",
            "中".repeat(80),
            "🎉".repeat(1000),
            "文".repeat(80)
        );
        let matcher_rx = Matcher::new(&req("🎉+", true, false, true)).unwrap();
        let mut rx_out = Vec::new();
        assert_eq!(
            scan_text(&line_rx, &matcher_rx, &cancel, 10, &mut rx_out),
            ScanEnd::Done
        );
        assert_eq!(rx_out.len(), 1);
        let r = &rx_out[0];
        assert_eq!(r.text.chars().count(), MAX_SHOWN_CHARS);
        assert_eq!((r.start, r.end), (0, MAX_SHOWN_CHARS as u32));
        assert_eq!(r.text, "🎉".repeat(MAX_SHOWN_CHARS));

        // 200-char match shrinks leading context from 60 to 40 so the full match fits in 240 chars.
        let mid_query = "é".repeat(200);
        let line_mid = format!("{}{}{}", "α".repeat(80), mid_query, "β".repeat(80));
        let matcher_mid = Matcher::new(&req(&mid_query, true, false, false)).unwrap();
        let mut mid_out = Vec::new();
        assert_eq!(
            scan_text(&line_mid, &matcher_mid, &cancel, 10, &mut mid_out),
            ScanEnd::Done
        );
        assert_eq!(mid_out.len(), 1);
        let mid = &mid_out[0];
        assert_eq!(mid.text.chars().count(), MAX_SHOWN_CHARS);
        assert_eq!((mid.start, mid.end), (40, MAX_SHOWN_CHARS as u32));
    }
}
