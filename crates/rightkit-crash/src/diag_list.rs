//! The diagnostics an app can show without free text: a periodic pass that notices new OS crash
//! reports, and one merged list of the app's crash reports, the OS's reports and the warnings and
//! errors in its log, as rows of fixed codes with each source's state.

use std::path::{Path, PathBuf};

use rightkit_time::unix_millis_now;
use serde_json::{Value, json};

use crate::hook::parse_report_name;
use crate::os_reports::{self, OsReport, code};

const FIRST_RUN_DAYS: i64 = 7;
const FIRST_RUN_MAX: usize = 5;
const RECENT_KEPT: usize = 5;
const SOURCE_ROWS: usize = 100;
const REPORT_READ_BYTES: u64 = 64 * 1024;
const LOG_BYTES: u64 = 256 * 1024;

/// The sentences the list carries; the host words them.
pub struct Words {
    pub no_state_folder: &'static str,
    pub folder_unreadable: &'static str,
    pub unsupported: &'static str,
    pub folders_unreadable: &'static str,
    pub folder_partly_unreadable: &'static str,
    pub log_unreadable: &'static str,
    /// The summary of a crash report that could not be read, from its kind.
    pub report_unreadable: fn(&str) -> String,
    /// The summary of a crash report: kind, thread and the place (empty or from `at`).
    pub report_summary: fn(&str, &str, &str) -> String,
    /// The place a report names, `file:line`.
    pub at: fn(&str) -> String,
}

/// Where [`list`] reads from.
pub struct Listing<'a> {
    /// The app's crash report folder.
    pub crash_dir: Option<PathBuf>,
    pub home: PathBuf,
    /// Process name prefixes whose OS reports are the app's.
    pub prefixes: &'a [&'a str],
    /// The log's source name and the process its records are shown under.
    pub log_source: &'a str,
    pub log_process: &'a str,
    /// The last so many bytes of the log's records, one JSON object a line.
    pub log_tail: fn(u64) -> std::io::Result<String>,
    /// Sources named but never read, each with why.
    pub withheld: &'a [(&'a str, &'a str)],
    pub words: &'a Words,
}

/// The folder that may be opened for a source [`list`] names; `log_dir` holds the host's log and the
/// withheld logs beside it.
pub fn source_folder(
    listing: &Listing,
    source: &str,
    log_dir: impl FnOnce() -> PathBuf,
) -> Option<PathBuf> {
    match source {
        "rust-report" => listing.crash_dir.clone(),
        "os-report" => os_report_folder(&listing.home),
        _ if source == listing.log_source
            || listing.withheld.iter().any(|(name, _)| *name == source) =>
        {
            Some(log_dir())
        }
        _ => None,
    }
}

/// One pass over the OS report folders. `previous` is what the last pass returned; `found` is told
/// each report not seen before, oldest first. On a first pass only the newest few of the last week
/// count. Returns the state to keep: the last-seen mark and the recent list.
pub fn scan(
    previous: Option<&[u8]>,
    home: &Path,
    prefixes: &[&str],
    mut found: impl FnMut(&OsReport),
) -> Value {
    let seen = previous.and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok());
    let first_run = seen.is_none();
    let last_ms = seen
        .as_ref()
        .and_then(|v| v["last_ms"].as_i64())
        .unwrap_or(0);
    let mut recent: Vec<Value> = seen
        .as_ref()
        .and_then(|v| v["recent"].as_array().cloned())
        .unwrap_or_default();

    let mut reports: Vec<OsReport> = os_reports::macos_report_dirs(home)
        .iter()
        .filter_map(|dir| os_reports::macos_reports_in(dir, prefixes).ok())
        .flatten()
        .collect();
    reports.sort_by_key(|r| r.modified_ms);
    let newest = reports
        .last()
        .map_or(last_ms, |r| r.modified_ms.max(last_ms));

    let mut fresh: Vec<OsReport> = reports
        .into_iter()
        .filter(|r| r.modified_ms > last_ms)
        .collect();
    if first_run {
        let cutoff = unix_millis_now() - FIRST_RUN_DAYS * 86_400_000;
        fresh.retain(|r| r.modified_ms >= cutoff);
        let skip = fresh.len().saturating_sub(FIRST_RUN_MAX);
        fresh.drain(..skip);
    }
    for report in &fresh {
        found(report);
        recent.push(json!({"type": report.kind.as_str(), "process": report.process, "date": report.date, "modifiedMs": report.modified_ms}));
    }
    let skip = recent.len().saturating_sub(RECENT_KEPT);
    recent.drain(..skip);
    json!({"last_ms": newest, "recent": recent, "updated": unix_millis_now() / 1000})
}

fn source_status(source: &str, state: &str, count: usize, reason: Option<&str>) -> Value {
    json!({"source": source, "state": state, "count": count, "reason": reason})
}

fn location_code(location: &str) -> Option<String> {
    let name = location.rsplit(['/', '\\']).next()?;
    let (file, line) = name.rsplit_once(':')?;
    if line.is_empty() || !line.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let file = code(file, 60);
    (file != "?").then(|| format!("{file}:{line}"))
}

fn row(
    id: String,
    time_ms: i64,
    process: &str,
    kind: &str,
    source: &str,
    summary: String,
) -> Value {
    json!({
        "id": id,
        "timeMs": time_ms,
        "process": process,
        "kind": kind,
        "source": source,
        "summary": summary,
    })
}

fn crash_rows(listing: &Listing) -> (Vec<Value>, Value) {
    const SOURCE: &str = "rust-report";
    let Some(dir) = listing.crash_dir.as_deref() else {
        return (
            Vec::new(),
            source_status(
                SOURCE,
                "unavailable",
                0,
                Some(listing.words.no_state_folder),
            ),
        );
    };
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (Vec::new(), source_status(SOURCE, "empty", 0, None));
        }
        Err(_) => {
            return (
                Vec::new(),
                source_status(
                    SOURCE,
                    "unavailable",
                    0,
                    Some(listing.words.folder_unreadable),
                ),
            );
        }
    };
    let mut files: Vec<(i64, String, std::path::PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((kind, seconds)) = parse_report_name(&name) else {
            continue;
        };
        files.push((seconds.saturating_mul(1000), kind.to_string(), entry.path()));
    }
    files.sort_by_key(|(time, _, _)| std::cmp::Reverse(*time));
    files.truncate(SOURCE_ROWS);
    let mut rows = Vec::new();
    for (time_ms, kind, path) in files {
        use std::io::Read;
        let mut bytes = Vec::new();
        let read = std::fs::File::open(&path)
            .and_then(|file| file.take(REPORT_READ_BYTES).read_to_end(&mut bytes));
        let report: Option<Value> = read.ok().and_then(|_| serde_json::from_slice(&bytes).ok());
        let id = format!(
            "{SOURCE}:{}",
            path.file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default()
        );
        let kind = code(&kind, 32);
        let Some(report) = report else {
            rows.push(row(
                id,
                time_ms,
                "?",
                &kind,
                SOURCE,
                (listing.words.report_unreadable)(&kind),
            ));
            continue;
        };
        let process = code(report["app_name"].as_str().unwrap_or(""), 40);
        let thread = code(report["thread"].as_str().unwrap_or(""), 40);
        let at = report["location"]
            .as_str()
            .and_then(location_code)
            .map(|at| (listing.words.at)(&at))
            .unwrap_or_default();
        let time_ms = report["unix_time"]
            .as_i64()
            .map_or(time_ms, |seconds| seconds.saturating_mul(1000));
        rows.push(row(
            id,
            time_ms,
            &process,
            &kind,
            SOURCE,
            (listing.words.report_summary)(&kind, &thread, &at),
        ));
    }
    let count = rows.len();
    let state = if count == 0 { "empty" } else { "ok" };
    (rows, source_status(SOURCE, state, count, None))
}

fn os_rows(listing: &Listing) -> (Vec<Value>, Value) {
    const SOURCE: &str = "os-report";
    if !cfg!(any(target_os = "macos", windows)) {
        return (
            Vec::new(),
            source_status(SOURCE, "unsupported", 0, Some(listing.words.unsupported)),
        );
    }
    let found = os_reports::os_reports(&listing.home, listing.prefixes);
    let (mut reports, readable, unreadable) = (found.reports, found.readable, found.unreadable);
    reports.truncate(SOURCE_ROWS);
    let rows: Vec<Value> = reports
        .iter()
        .map(|r| {
            row(
                format!("{SOURCE}:{}", r.file),
                r.modified_ms,
                &r.process,
                r.kind.as_str(),
                SOURCE,
                format!("{} ({})", r.kind.as_str(), r.date),
            )
        })
        .collect();
    let count = rows.len();
    let status = if unreadable > 0 && readable == 0 {
        source_status(
            SOURCE,
            "unavailable",
            0,
            Some(listing.words.folders_unreadable),
        )
    } else if unreadable > 0 {
        source_status(
            SOURCE,
            "partial",
            count,
            Some(listing.words.folder_partly_unreadable),
        )
    } else if count == 0 {
        source_status(SOURCE, "empty", 0, None)
    } else {
        source_status(SOURCE, "ok", count, None)
    };
    (rows, status)
}

fn log_rows(listing: &Listing) -> (Vec<Value>, Value) {
    let source: &str = listing.log_source;
    let text = match (listing.log_tail)(LOG_BYTES) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (Vec::new(), source_status(source, "empty", 0, None));
        }
        Err(_) => {
            return (
                Vec::new(),
                source_status(source, "unavailable", 0, Some(listing.words.log_unreadable)),
            );
        }
    };
    let mut rows = Vec::new();
    for line in text.lines().rev() {
        let Ok(record) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let level = record["level"].as_str().unwrap_or("");
        if level != "warn" && level != "error" {
            continue;
        }
        let (Some(time_ms), Some(event)) = (record["ts_ms"].as_i64(), record["event"].as_str())
        else {
            continue;
        };
        let event = code(event, 64);
        rows.push(row(
            format!("{source}:{time_ms}:{event}"),
            time_ms,
            listing.log_process,
            level,
            source,
            event,
        ));
        if rows.len() >= SOURCE_ROWS {
            break;
        }
    }
    let count = rows.len();
    let state = if count == 0 { "empty" } else { "ok" };
    (rows, source_status(source, state, count, None))
}

/// How many rows a reader asks for when it names no limit, and the most a list holds.
pub const DEFAULT_ROWS: usize = 100;
pub const MAX_ROWS: usize = 200;

/// The engine method that answers with [`list`].
pub const METHOD: &str = "diag_list";

/// The params of [`METHOD`] for `limit` rows, within the list's bounds.
pub fn params(limit: usize) -> Value {
    json!({ "limit": limit.clamp(1, MAX_ROWS) })
}

/// One row of a [`list`] answer, as a reader shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    /// Whole minutes between the row and the answer.
    pub minutes_ago: i64,
    pub process: &'a str,
    pub kind: &'a str,
    pub source: &'a str,
    pub summary: &'a str,
}

/// One source of a [`list`] answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source<'a> {
    pub source: &'a str,
    pub state: &'a str,
    pub reason: Option<&'a str>,
}

fn items<'a>(answer: &'a Value, key: &str) -> &'a [Value] {
    answer[key].as_array().map(Vec::as_slice).unwrap_or(&[])
}

/// The rows of a [`list`] answer; a field it does not carry reads as `?`, the summary as empty.
pub fn rows(answer: &Value) -> Vec<Row<'_>> {
    let now = answer["generatedMs"].as_i64().unwrap_or(0);
    items(answer, "rows")
        .iter()
        .map(|row| Row {
            minutes_ago: (now - row["timeMs"].as_i64().unwrap_or(now)).max(0) / 60_000,
            process: row["process"].as_str().unwrap_or("?"),
            kind: row["kind"].as_str().unwrap_or("?"),
            source: row["source"].as_str().unwrap_or("?"),
            summary: row["summary"].as_str().unwrap_or(""),
        })
        .collect()
}

pub fn sources(answer: &Value) -> Vec<Source<'_>> {
    items(answer, "sources")
        .iter()
        .map(|source| Source {
            source: source["source"].as_str().unwrap_or("?"),
            state: source["state"].as_str().unwrap_or("?"),
            reason: source["reason"].as_str(),
        })
        .collect()
}

/// The newest `limit` rows (1 to 200) of the crash reports, the OS's reports and the log's
/// warnings and errors, with each source's state.
pub fn list(listing: &Listing, limit: usize) -> Value {
    let (mut rows, crash) = crash_rows(listing);
    let (os, os_status) = os_rows(listing);
    let (log, log_status) = log_rows(listing);
    rows.extend(os);
    rows.extend(log);
    rows.sort_by_key(|r| std::cmp::Reverse(r["timeMs"].as_i64().unwrap_or(0)));
    rows.truncate(limit.clamp(1, MAX_ROWS));
    let mut sources = vec![crash, os_status, log_status];
    sources.extend(
        listing
            .withheld
            .iter()
            .map(|(source, reason)| source_status(source, "withheld", 0, Some(reason))),
    );
    json!({
        "rows": rows,
        "sources": sources,
        "generatedMs": unix_millis_now(),
    })
}

/// The folder where this system keeps its crash reports, for a host that opens it.
pub fn os_report_folder(home: &Path) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        os_reports::macos_report_dirs(home).pop()
    } else {
        os_reports::wer_report_dirs()
            .into_iter()
            .find(|dir| dir.is_dir())
    }
}

/// How often [`watch`] looks for new OS crash reports.
pub const SCAN_EVERY: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// One [`scan`] against the seen state the host keeps: `previous` is what it stored last time and
/// `store` writes what to store now.
///
/// # Errors
///
/// `store`'s failure.
pub fn pass(
    previous: Option<Vec<u8>>,
    home: &Path,
    prefixes: &[&str],
    found: impl FnMut(&OsReport),
    store: impl FnOnce(&[u8]) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let body = scan(previous.as_deref(), home, prefixes, found);
    match serde_json::to_vec(&body) {
        Ok(bytes) => store(&bytes),
        Err(_) => Ok(()),
    }
}

/// Runs `pass` at once and then every [`SCAN_EVERY`] for as long as the thread lives, while
/// `enabled` says so. `pause` waits out one interval.
pub fn watch(
    enabled: impl Fn() -> bool,
    pause: impl Fn(std::time::Duration),
    mut pass: impl FnMut(),
) -> ! {
    loop {
        if enabled() {
            pass();
        }
        pause(SCAN_EVERY);
    }
}

#[cfg(test)]
mod source_folder_tests {
    use super::*;

    #[test]
    fn each_source_opens_its_own_folder_only() {
        let words = Words {
            no_state_folder: "",
            folder_unreadable: "",
            unsupported: "",
            folders_unreadable: "",
            folder_partly_unreadable: "",
            log_unreadable: "",
            report_unreadable: |_| String::new(),
            report_summary: |_, _, _| String::new(),
            at: |_| String::new(),
        };
        let listing = Listing {
            crash_dir: Some(PathBuf::from("crash")),
            home: PathBuf::from("home"),
            prefixes: &[],
            log_source: "main-log",
            log_process: "main",
            log_tail: |_| Ok(String::new()),
            withheld: &[("other-log", "free text")],
            words: &words,
        };
        let logs = || PathBuf::from("logs");
        assert_eq!(
            source_folder(&listing, "rust-report", logs),
            Some("crash".into())
        );
        assert_eq!(
            source_folder(&listing, "main-log", logs),
            Some("logs".into())
        );
        assert_eq!(
            source_folder(&listing, "other-log", logs),
            Some("logs".into())
        );
        assert_eq!(source_folder(&listing, "unknown", logs), None);
    }
}
