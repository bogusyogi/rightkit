//! An activity history merged from several logs: a per-source cap, the sources that could not be
//! read, paging over a frozen snapshot, week and month totals, the host's own event log and the
//! readings of other programs' records. The host words every row.

use std::num::{NonZeroU64, NonZeroUsize};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

use crate::timeline::{self, source_id as row_id};
use crate::RecentJsonl;

pub use crate::timeline::{clip, size};

/// Most rows one page holds.
const MAX_LIMIT: usize = 200;
/// Snapshots kept for paging, and how long an unused one lasts.
const SNAPSHOTS: usize = 4;
const SNAPSHOT_IDLE: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Serialize)]
pub struct Row {
    pub id: String,
    /// Seconds since the Unix epoch.
    pub at: i64,
    pub kind: &'static str,
    pub summary: String,
    /// The page that shows this row's subject.
    pub open: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct Timeline {
    pub rows: Vec<Row>,
    pub unreadable: Vec<String>,
    pub totals: Vec<Total>,
}

impl Timeline {
    /// The newest `limit` rows older than `before`.
    pub fn newest_before(mut self, limit: u32, before: Option<i64>) -> Timeline {
        self.rows = timeline::latest(self.rows, |row| row.at, before, limit, MAX_LIMIT);
        self
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Total {
    pub period: &'static str,
    pub from: i64,
    pub to: i64,
    pub events: usize,
    pub transfers: usize,
    pub moved_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct PageMetadata {
    unreadable: Vec<String>,
    totals: Vec<Total>,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum TimelinePage {
    Available(timeline::Page<Row, PageMetadata>),
    Expired { expired: bool },
}

/// The paging snapshots of one history.
#[derive(Default)]
pub struct History {
    snapshots: OnceLock<Mutex<timeline::Snapshots<Row, PageMetadata>>>,
}

impl History {
    pub const fn new() -> Self {
        Self {
            snapshots: OnceLock::new(),
        }
    }

    /// The first page of a fresh reading from `retained`, or the page after `cursor`.
    pub fn page(
        &self,
        limit: u32,
        cursor: Option<&str>,
        retained: impl FnOnce() -> Timeline,
    ) -> Result<TimelinePage, String> {
        let snapshots = self.snapshots.get_or_init(|| {
            Mutex::new(timeline::Snapshots::new(
                NonZeroUsize::new(SNAPSHOTS).unwrap_or(NonZeroUsize::MIN),
                SNAPSHOT_IDLE,
            ))
        });
        let limit =
            NonZeroUsize::new((limit as usize).clamp(1, MAX_LIMIT)).unwrap_or(NonZeroUsize::MIN);
        let lock = || {
            snapshots
                .lock()
                .map_err(|_| "Activity history is unavailable.".to_string())
        };
        if let Some(cursor) = cursor {
            return Ok(match lock()?.resume(cursor, limit)? {
                Some(page) => TimelinePage::Available(page),
                None => TimelinePage::Expired { expired: true },
            });
        }
        let Timeline {
            rows,
            unreadable,
            totals,
        } = retained();
        let snapshot = timeline::Snapshot::new(
            rows,
            PageMetadata { unreadable, totals },
            |row| row.at,
            |row| &mut row.id,
        )
        .map_err(|e| e.to_string())?;
        Ok(TimelinePage::Available(lock()?.start(snapshot, limit)))
    }
}

/// Gathers the sources of one reading, in the order the host adds them.
pub struct Collector {
    per_source: usize,
    max_file_bytes: u64,
    rows: Vec<Row>,
    unreadable: Vec<String>,
    moved: Vec<(i64, u64)>,
}

impl Collector {
    pub fn new(per_source: usize, max_file_bytes: u64) -> Self {
        Self {
            per_source,
            max_file_bytes,
            rows: Vec::new(),
            unreadable: Vec::new(),
            moved: Vec::new(),
        }
    }

    pub fn unreadable(&mut self, label: impl Into<String>) {
        self.unreadable.push(label.into());
    }

    /// Bytes moved at `at`, counted in the totals.
    pub fn moved(&mut self, at: i64, bytes: u64) {
        self.moved.push((at, bytes));
    }

    /// Adds one source's rows, keeping its newest up to the cap.
    pub fn add(&mut self, rows: Vec<Row>) {
        self.rows
            .extend(timeline::newest(rows, |row| row.at, self.per_source));
    }

    /// A source kept as one JSON document. A missing file adds nothing.
    pub fn json_file<T: DeserializeOwned>(
        &mut self,
        label: &str,
        path: &Path,
        rows_of: impl FnOnce(T) -> Vec<Row>,
    ) {
        match self.read_text(path, false) {
            Ok(Some(text)) => match serde_json::from_str::<T>(&text) {
                Ok(document) => self.add(rows_of(document)),
                Err(_) => self.unreadable(label),
            },
            Ok(None) => {}
            Err(()) => self.unreadable(label),
        }
    }

    /// A source kept as lines, oldest file first. The end of each file is read.
    pub fn line_files(
        &mut self,
        label: &str,
        paths: &[PathBuf],
        parse: impl Fn(&str) -> Option<Row>,
    ) {
        let mut rows = Vec::new();
        let mut failed = false;
        for path in paths {
            match self.read_text(path, true) {
                Ok(Some(text)) => rows.extend(text.lines().filter_map(&parse)),
                Ok(None) => {}
                Err(()) => failed = true,
            }
        }
        if failed {
            self.unreadable(label);
        }
        self.add(rows);
    }

    fn read_text(&self, path: &Path, tail: bool) -> Result<Option<String>, ()> {
        crate::read_capped_text(path, self.max_file_bytes, tail).map_err(|_| ())
    }

    /// The merged rows with the week's and month's totals; rows of `transfer_kind` count as
    /// transfers.
    pub fn finish(self, transfer_kind: &str) -> Timeline {
        let now = now_secs();
        let (week_from, month_from) = period_starts(now);
        let total = |period: &'static str, from: i64| Total {
            period,
            from,
            to: now,
            events: self.rows.iter().filter(|row| row.at >= from).count(),
            transfers: self
                .rows
                .iter()
                .filter(|row| row.at >= from && row.kind == transfer_kind)
                .count(),
            moved_bytes: self
                .moved
                .iter()
                .filter(|(at, _)| *at >= from)
                .map(|(_, bytes)| *bytes)
                .sum(),
        };
        let totals = vec![total("week", week_from), total("month", month_from)];
        Timeline {
            rows: self.rows,
            unreadable: self.unreadable,
            totals,
        }
    }
}

fn period_starts(now: i64) -> (i64, i64) {
    let days = now.div_euclid(86_400);
    let monday = days - (days + 3).rem_euclid(7);
    let (year, month, _) = rightkit_time::civil_from_days(days);
    let first = rightkit_time::days_from_civil(year, month, 1);
    (monday * 86_400, first * 86_400)
}

fn now_secs() -> i64 {
    crate::now_ms() / 1000
}

// ---- records other parts keep --------------------------------------------------------------

/// The row id of a record, from its `id_field` or, without one, from its bytes.
fn record_id(source: &str, record: &Value, id_field: &str) -> String {
    row_id(source, record[id_field].as_str(), || record.to_string())
}

/// The row id of a cleanup run.
pub fn cleanup_id(id: &str, at: u64, paths: Vec<&str>) -> String {
    row_id("cleanup", Some(id), || json!([at, paths]).to_string())
}

pub struct Uninstall {
    pub id: String,
    pub at: i64,
    pub app: Option<String>,
    pub moved: usize,
    pub failed: usize,
    pub bytes: u64,
}

pub fn uninstall(entry: &Value) -> Option<Uninstall> {
    let at = entry["time"].as_i64()?;
    Some(Uninstall {
        id: record_id("uninstall", entry, "id"),
        at,
        app: entry["app"]
            .as_str()
            .filter(|name| !name.is_empty())
            .map(str::to_string),
        moved: entry["moved"].as_array().map_or(0, Vec::len),
        failed: entry["failed"].as_array().map_or(0, Vec::len),
        bytes: entry["moved_bytes"].as_u64().unwrap_or(0),
    })
}

pub struct Alert {
    pub id: String,
    pub at: i64,
    pub disk: Option<String>,
    pub message: String,
}

pub fn alert(alert: &Value) -> Option<Alert> {
    let at = alert["at"].as_i64()?;
    let message = alert["message"].as_str().filter(|m| !m.trim().is_empty())?;
    Some(Alert {
        id: record_id("drive", alert, "id"),
        at,
        disk: alert["disk"].as_str().map(str::to_string),
        message: message.trim().to_string(),
    })
}

pub struct Scan {
    pub id: String,
    pub at: i64,
    pub root: String,
    pub entries: Option<u64>,
    pub folders: Option<u64>,
}

/// A finished scan from one line of a `scan_log` JSONL file.
pub fn scan(line: &str) -> Option<Scan> {
    let record: Value = serde_json::from_str(line).ok()?;
    if record["event"].as_str()? != "scan_log" {
        return None;
    }
    let message = record["message"].as_str()?;
    let rest = message.strip_prefix("scan ")?;
    let (root, fields) = rest.split_once(" done: ")?;
    let mut entries = None;
    let mut folders = None;
    for field in fields.split(", ") {
        let mut parts = field.split_whitespace();
        let number = parts.next().and_then(|t| t.parse::<u64>().ok());
        match (number, parts.next()) {
            (Some(n), Some("entries")) => entries = Some(n),
            (Some(n), Some("folders")) => folders = Some(n),
            _ => {}
        }
    }
    let at = (record["ts_ms"].as_i64()? / 1000).max(0);
    Some(Scan {
        id: record_id("scan", &record, "event_id"),
        at,
        root: root.to_string(),
        entries,
        folders,
    })
}

pub struct Chat {
    pub id: String,
    pub at: i64,
    pub device: String,
}

/// A received message from one line of a chat journal.
pub fn chat(line: &str) -> Option<Chat> {
    let record: Value = serde_json::from_str(line).ok()?;
    let device = record["o"].as_str().filter(|d| !d.is_empty())?;
    let ms = record["ts"].as_u64()?;
    let message_key = record["id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .map(|id| json!([device, id]).to_string());
    Some(Chat {
        id: row_id("chat", message_key.as_deref(), || record.to_string()),
        at: ((ms / 1000) as i64).max(0),
        device: device.to_string(),
    })
}

pub struct Remote {
    pub id: String,
    pub at: i64,
    pub tool: String,
    pub client: Option<String>,
    pub outcome: String,
    pub root: Option<u64>,
    pub ext: Option<String>,
    pub bytes: Option<u64>,
    pub returned: Option<u64>,
}

/// A remote tool call from one line of an audit log.
pub fn remote(line: &str) -> Option<Remote> {
    let record: Value = serde_json::from_str(line).ok()?;
    let at = record["at"].as_i64()?.max(0);
    let tool = record["tool"].as_str().filter(|t| !t.is_empty())?;
    let client = record["client"].as_str().filter(|c| !c.is_empty());
    let outcome = record["outcome"].as_str()?;
    Some(Remote {
        id: record_id("remote", &record, "event_id"),
        at,
        tool: tool.to_string(),
        client: client.map(str::to_string),
        outcome: outcome.to_string(),
        root: record["root"].as_u64(),
        ext: record["ext"]
            .as_str()
            .filter(|e| !e.is_empty())
            .map(str::to_string),
        bytes: record["bytes"].as_u64(),
        returned: record["returned"].as_u64(),
    })
}

// ---- the host's own event log --------------------------------------------------------------

/// One event read back from an [`ActivityLog`].
pub struct Logged {
    pub id: String,
    pub at: i64,
    pub event: LogEvent,
}

pub enum LogEvent {
    Transfer {
        sent: bool,
        peer: Option<String>,
        files: usize,
        outcome: TransferOutcome,
    },
    /// `None` when healthy, else the reasons.
    FileIndexHealth(Option<Vec<String>>),
    HubHealth(Option<Vec<String>>),
    /// The memory and limit in MB when the memory cap ended the engine.
    EngineRestart(Option<(u64, u64)>),
    HubReport {
        kind: String,
        process: Option<String>,
        date: Option<String>,
    },
    AppUpdate {
        app: Option<String>,
        done: bool,
    },
    SelfUpdate {
        version: String,
        done: bool,
    },
    Undo {
        items: usize,
    },
}

pub enum TransferOutcome {
    Done,
    Failed,
    Declined,
    Cancelled,
}

fn health(record: &Value) -> Option<Option<Vec<String>>> {
    if record["state"].as_str()? == "healthy" {
        return Some(None);
    }
    Some(Some(
        record["reasons"]
            .as_array()?
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
    ))
}

pub fn logged(line: &str) -> Option<Logged> {
    let record: Value = serde_json::from_str(line).ok()?;
    let at = record["at"].as_i64()?.max(0);
    let text = |key: &str| record[key].as_str().map(str::to_string);
    let event = match record["kind"].as_str()? {
        "transfer" => {
            let sent = match record["direction"].as_str()? {
                "sent" => true,
                "received" => false,
                _ => return None,
            };
            let peer = text("peer").filter(|p| !p.is_empty());
            let files = usize::try_from(record["files"].as_u64()?).ok()?;
            let outcome = match record["outcome"].as_str()? {
                "done" => TransferOutcome::Done,
                "failed" => TransferOutcome::Failed,
                "declined" => TransferOutcome::Declined,
                _ => TransferOutcome::Cancelled,
            };
            LogEvent::Transfer {
                sent,
                peer,
                files,
                outcome,
            }
        }
        "file-index-health" => LogEvent::FileIndexHealth(health(&record)?),
        "hub-health" => LogEvent::HubHealth(health(&record)?),
        "engine-restart" => LogEvent::EngineRestart(match record["why"].as_str()? {
            "memory_cap" => Some((record["footprintMb"].as_u64()?, record["capMb"].as_u64()?)),
            _ => None,
        }),
        "hub-report" => LogEvent::HubReport {
            kind: text("type")?,
            process: text("process"),
            date: text("date"),
        },
        "app-update" => LogEvent::AppUpdate {
            app: text("app").filter(|name| !name.is_empty()),
            done: record["outcome"].as_str()? == "done",
        },
        "self-update" => LogEvent::SelfUpdate {
            version: text("version")?,
            done: record["outcome"].as_str()? == "done",
        },
        "undo" => LogEvent::Undo {
            items: usize::try_from(record["items"].as_u64()?).ok()?,
        },
        _ => return None,
    };
    Some(Logged {
        id: record_id("log", &record, "event_id"),
        at,
        event,
    })
}

/// A finished or unfinished file transfer as the host's sharing layer knows it.
pub struct TransferRecord<'a> {
    pub clipboard: bool,
    pub message: bool,
    pub files_total: usize,
    pub state: &'a str,
    pub direction: &'a str,
    /// Milliseconds since the Unix epoch.
    pub finished: Option<u64>,
    pub started: u64,
    pub peer: &'a str,
    pub total_bytes: u64,
}

/// The host's own event log: the last `lines` events, within `max_bytes`.
pub struct ActivityLog {
    recent: RecentJsonl,
    path: fn() -> PathBuf,
    /// Hears of an append that failed.
    failed: fn(std::io::Error),
}

impl ActivityLog {
    pub const fn new(
        lines: NonZeroUsize,
        max_bytes: NonZeroU64,
        path: fn() -> PathBuf,
        failed: fn(std::io::Error),
    ) -> Self {
        Self {
            recent: RecentJsonl::new(lines, max_bytes),
            path,
            failed,
        }
    }

    pub fn lines(&self) -> std::io::Result<Vec<String>> {
        self.recent.read(&(self.path)())
    }

    fn append(&self, mut record: Value) {
        record["event_id"] = json!(crate::identity::random_uuid());
        if let Err(error) = self.recent.append(&(self.path)(), &record) {
            (self.failed)(error);
        }
    }

    /// Records a file transfer once it ended; clipboard and message transfers are left out.
    pub fn transfer(&self, transfer: TransferRecord<'_>) {
        if transfer.clipboard || transfer.message || transfer.files_total == 0 {
            return;
        }
        if !matches!(transfer.state, "done" | "failed" | "cancelled" | "declined") {
            return;
        }
        let direction = if transfer.direction == "send" {
            "sent"
        } else {
            "received"
        };
        let at = transfer.finished.unwrap_or(transfer.started) / 1000;
        self.append(json!({
            "v": 1,
            "kind": "transfer",
            "at": at,
            "direction": direction,
            "peer": transfer.peer,
            "files": transfer.files_total,
            "bytes": transfer.total_bytes,
            "outcome": transfer.state,
        }));
    }

    pub fn undo(&self, items: usize, bytes: u64) {
        if items == 0 {
            return;
        }
        self.append(json!({
            "v": 1,
            "kind": "undo",
            "at": now_secs(),
            "items": items,
            "bytes": bytes,
        }));
    }

    pub fn app_update(&self, app: &str, updated: bool) {
        self.append(json!({
            "v": 1,
            "kind": "app-update",
            "at": now_secs(),
            "app": app,
            "outcome": if updated { "done" } else { "failed" },
        }));
    }

    pub fn self_update(&self, version: &str, updated: bool) {
        self.append(json!({
            "v": 1,
            "kind": "self-update",
            "at": now_secs(),
            "version": version,
            "outcome": if updated { "done" } else { "failed" },
        }));
    }

    fn health(&self, kind: &str, state: &str, reasons: &[String]) {
        self.append(json!({
            "v": 1,
            "kind": kind,
            "at": now_secs(),
            "state": state,
            "reasons": reasons,
        }));
    }

    pub fn file_index_health(&self, state: &str, reasons: &[String]) {
        self.health("file-index-health", state, reasons);
    }

    pub fn hub_health(&self, state: &str, reasons: &[String]) {
        self.health("hub-health", state, reasons);
    }

    pub fn engine_restart(&self, why: &str, footprint_mb: u64, cap_mb: u64) {
        self.append(json!({
            "v": 1,
            "kind": "engine-restart",
            "at": now_secs(),
            "why": why,
            "footprintMb": footprint_mb,
            "capMb": cap_mb,
        }));
    }

    pub fn hub_report(&self, kind: &str, process: &str, date: &str) {
        self.append(json!({
            "v": 1,
            "kind": "hub-report",
            "at": now_secs(),
            "type": kind,
            "process": process,
            "date": date,
        }));
    }
}

/// Which step of [`note_running_version`] failed.
pub enum VersionStep {
    Read,
    Write,
}

/// Remembers the running version in `path` and calls `updated` when it is newer than the one
/// remembered.
pub fn note_running_version(
    path: &Path,
    current: &str,
    updated: impl FnOnce(),
    failed: impl Fn(VersionStep, &dyn std::fmt::Display),
) {
    let previous = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return failed(VersionStep::Read, &error),
    };
    if previous.as_deref() == Some(current) {
        return;
    }
    if previous.is_some_and(|old| version_parts(current) > version_parts(&old)) {
        updated();
    }
    if let Err(error) = rightkit_fs::atomic_write_private(path, current.as_bytes()) {
        failed(VersionStep::Write, &error);
    }
}

fn version_parts(version: &str) -> Vec<u64> {
    version
        .split('.')
        .map_while(|part| part.trim().parse().ok())
        .collect()
}

/// What a source of actions that moved files holds: the newest first, up to the cap asked.
#[derive(Default)]
pub struct Moves {
    pub rows: Vec<Row>,
    /// When each action that moved something ran, and how many bytes it moved.
    pub moved: Vec<(i64, u64)>,
    pub warnings: Vec<String>,
}

impl Moves {
    /// The moves of a store's runs, newest first, up to `cap`: every run gets its `row`, and one
    /// for which `moved` answers `(unix seconds, bytes)` also counts as having moved something.
    /// `warnings` are what the store could not read.
    pub fn from_runs<T>(
        cap: usize,
        runs: &[T],
        moved: impl Fn(&T) -> Option<(u64, u64)>,
        row: impl Fn(&T) -> Row,
        warnings: Vec<String>,
    ) -> Self {
        let taken = &runs[..runs.len().min(cap)];
        Self {
            moved: taken
                .iter()
                .filter_map(&moved)
                .map(|(at, bytes)| (i64::try_from(at).unwrap_or(i64::MAX), bytes))
                .collect(),
            rows: taken.iter().map(row).collect(),
            warnings,
        }
    }
}

/// One place a history is read from. `label` names it in [`Timeline::unreadable`].
pub enum Source<'a> {
    /// Read by the host's own store, given the per-source cap.
    Moves {
        label: &'a str,
        read: &'a dyn Fn(usize) -> Result<Moves, ()>,
    },
    /// A JSON array of entries.
    Entries {
        label: &'a str,
        path: PathBuf,
        row: fn(&Value) -> Option<Row>,
    },
    /// A published drive health file: its alerts are at `data.alerts`.
    DriveAlerts {
        label: &'a str,
        path: PathBuf,
        row: fn(&Value) -> Option<Row>,
    },
    /// Line logs, oldest first; `None` when their folder cannot be named.
    Lines {
        label: &'a str,
        paths: Option<Vec<PathBuf>>,
        row: fn(&str) -> Option<Row>,
    },
    /// The host's own event log, already read.
    Log {
        label: &'a str,
        lines: std::io::Result<Vec<String>>,
        row: fn(&str) -> Option<Row>,
    },
}

/// Reads `sources` in order into one timeline.
pub fn assemble(
    per_source: usize,
    max_file_bytes: u64,
    transfer_kind: &str,
    sources: Vec<Source<'_>>,
) -> Timeline {
    let mut all = Collector::new(per_source, max_file_bytes);
    for source in sources {
        match source {
            Source::Moves { label, read } => match read(per_source) {
                Ok(found) => {
                    for (at, bytes) in found.moved {
                        all.moved(at, bytes);
                    }
                    all.add(found.rows);
                    for warning in &found.warnings {
                        all.unreadable(format!("{label}: {warning}"));
                    }
                }
                Err(()) => all.unreadable(label),
            },
            Source::Entries { label, path, row } => {
                all.json_file(label, &path, |entries: Vec<Value>| {
                    entries.iter().filter_map(row).collect()
                });
            }
            Source::DriveAlerts { label, path, row } => {
                all.json_file(label, &path, |saved: Value| {
                    saved["data"]["alerts"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(row)
                        .collect()
                });
            }
            Source::Lines { label, paths, row } => match paths {
                Some(paths) => all.line_files(label, &paths, row),
                None => all.unreadable(label),
            },
            Source::Log { label, lines, row } => match lines {
                Ok(lines) => all.add(lines.iter().filter_map(|line| row(line)).collect()),
                Err(_) => all.unreadable(label),
            },
        }
    }
    all.finish(transfer_kind)
}

#[cfg(test)]
mod from_runs_tests {
    use super::*;

    #[test]
    fn the_cap_applies_before_the_empty_runs_are_dropped() {
        let runs = [(10u64, 0u64), (20, 5), (30, 7)];
        let found = Moves::from_runs(
            2,
            &runs,
            |(at, bytes)| (*bytes > 0).then_some((*at, *bytes)),
            |(at, _)| Row {
                id: at.to_string(),
                at: 0,
                kind: "run",
                summary: String::new(),
                open: None,
            },
            vec!["one".into()],
        );
        assert_eq!(found.moved, vec![(20, 5)]);
        assert_eq!(found.rows.len(), 2);
        assert_eq!(found.warnings, vec!["one".to_string()]);
    }
}
