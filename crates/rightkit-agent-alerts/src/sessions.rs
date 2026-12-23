//! Watching the coding agents on this computer through the files they write: which sessions are
//! busy, which finished and which stopped to ask. Claude Code keeps a record per running
//! session; Codex keeps a rollout file per session. Nothing here spawns or watches: the caller
//! steps the scanners and tells them which folders were written.

use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Claude Code's provider index.
pub const CLAUDE: usize = 0;
/// Codex's provider index.
pub const CODEX: usize = 1;

const STALE_SECONDS: u64 = 8;
const CLAUDE_TAIL_BYTES: u64 = 64 * 1024;
const CODEX_WINDOW_BYTES: u64 = 256 * 1024;
const CODEX_WINDOWS: u64 = 4;
const POLL: Duration = Duration::from_secs(3);
const LEASED_POLL: Duration = Duration::from_secs(1);
const QUIET_SCAN_SECONDS: u64 = 60;
const FOLDER_SCAN_SECONDS: u64 = 60;
const NEWEST: usize = 5;
const FIRST_LINE_BYTES: u64 = 1024 * 1024;
const RECORD_BYTES: usize = 64 * 1024;
/// The name of a session whose record states neither a name nor a folder.
const UNNAMED: &str = "Claude";

/// What the scanners ask of the machine.
pub trait SessionHost {
    fn process_alive(&self, pid: u32, started_ms: Option<u64>) -> bool;
    fn bytes_read(&self, bytes: u64);
    /// Where each Claude Code profile keeps its running-session records.
    fn claude_session_dirs(&self) -> Vec<PathBuf>;
    /// Where Codex keeps its rollout files.
    fn codex_sessions_dir(&self) -> Option<PathBuf>;
}

/// One of the newest sessions of a provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    pub name: String,
    pub working: bool,
    pub waiting: bool,
    /// Process id and start time, where the record states them.
    pub process: Option<(u32, u64)>,
}

/// What one scan of one provider found.
#[derive(Clone, Debug)]
pub struct ProviderScan {
    pub provider: usize,
    pub working: bool,
    pub newest: Vec<Session>,
    /// A session that was busy at the last scan and is now done, with its process.
    pub finished: Option<Option<(u32, u64)>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Turn {
    Aborted,
    Ended,
    Open,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Live {
    Busy,
    Done,
    Idle,
    Waiting,
}

struct Seen {
    key: PathBuf,
    name: String,
    state: Live,
    at: SystemTime,
    expires: Option<SystemTime>,
    process: Option<(u32, u64)>,
}

struct Tail {
    modified: SystemTime,
    len: u64,
    turn: Option<Option<Turn>>,
    unheld: bool,
}

impl Tail {
    fn at(cache: &mut HashMap<PathBuf, Tail>, path: &Path, modified: SystemTime, len: u64) -> Tail {
        match cache.remove(path) {
            Some(tail) if tail.modified == modified && tail.len == len => tail,
            _ => Tail {
                modified,
                len,
                turn: None,
                unheld: false,
            },
        }
    }

    fn turn(&mut self, host: &dyn SessionHost, provider: usize, path: &Path) -> Option<Turn> {
        *self
            .turn
            .get_or_insert_with(|| turn_of(host, provider, path))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rec {
    Busy,
    Waiting,
    Idle,
}

#[derive(Clone)]
struct ClaudeRecord {
    pid: u32,
    started_ms: Option<u64>,
    session_id: Option<String>,
    cwd: String,
    status: Option<Rec>,
    name: String,
}

struct RecordFile {
    modified: SystemTime,
    len: u64,
    record: Option<ClaudeRecord>,
}

#[derive(Default)]
struct Records {
    files: HashMap<PathBuf, RecordFile>,
    transcripts: HashMap<String, Option<PathBuf>>,
}

impl Records {
    fn transcript(&mut self, base: &Path, id: &str, cwd: &str) -> Option<PathBuf> {
        if let Some(Some(path)) = self.transcripts.get(id) {
            return Some(path.clone());
        }
        let projects = base.join("projects");
        let file = format!("{id}.jsonl");
        let direct = projects.join(project_slug(cwd)).join(&file);
        if direct.is_file() {
            self.transcripts
                .insert(id.to_string(), Some(direct.clone()));
            return Some(direct);
        }
        if self.transcripts.contains_key(id) {
            return None;
        }
        let found = std::fs::read_dir(&projects)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path().join(&file))
            .find(|path| path.is_file());
        self.transcripts.insert(id.to_string(), found.clone());
        found
    }
}

/// Finds which sessions are busy and which just finished.
#[derive(Default)]
pub struct FinishScanner {
    previous: [HashMap<PathBuf, Live>; 2],
    seeded: [bool; 2],
    written: [bool; 2],
    read_at: [u64; 2],
    expires: [Option<SystemTime>; 2],
    tails: [HashMap<PathBuf, Tail>; 2],
    helpers: HashMap<PathBuf, bool>,
    records: Records,
    session_dirs: Vec<PathBuf>,
    discovered_at: u64,
}

impl FinishScanner {
    /// How long to sleep before the next step; `leased` checks oftener.
    pub fn next_wait(&self, leased: bool) -> Duration {
        let now = SystemTime::now();
        let poll = if leased { LEASED_POLL } else { POLL };
        self.expires
            .iter()
            .flatten()
            .map(|at| at.duration_since(now).unwrap_or_default())
            .min()
            .map_or(poll, |until| until.min(poll))
            .max(Duration::from_millis(100))
    }

    /// When it is time to look for profiles again, the folders to watch and whose they are.
    pub fn folders(
        &mut self,
        host: &dyn SessionHost,
        now_secs: u64,
    ) -> Option<Vec<(PathBuf, usize)>> {
        if now_secs.saturating_sub(self.discovered_at) < FOLDER_SCAN_SECONDS {
            return None;
        }
        self.discovered_at = now_secs;
        self.session_dirs = host.claude_session_dirs();
        let mut wanted: Vec<(PathBuf, usize)> = self
            .session_dirs
            .iter()
            .filter_map(|dir| dir.parent())
            .map(|base| (base.join("projects"), CLAUDE))
            .collect();
        if let Some(dir) = host.codex_sessions_dir() {
            wanted.push((dir, CODEX));
        }
        Some(wanted)
    }

    /// A file under `provider`'s folders changed, or its folder is newly watched.
    pub fn mark_written(&mut self, provider: usize) {
        if let Some(written) = self.written.get_mut(provider) {
            *written = true;
        }
    }

    /// Reads the providers that have something new: written, busy, gone stale or quiet too
    /// long.
    pub fn scan(&mut self, host: &dyn SessionHost, now_secs: u64) -> Vec<ProviderScan> {
        let now = SystemTime::now();
        let mut out = Vec::new();
        for provider in [CLAUDE, CODEX] {
            let written = std::mem::take(&mut self.written[provider]);
            let due = now_secs.saturating_sub(self.read_at[provider]) >= QUIET_SCAN_SECONDS;
            let stale = self.expires[provider].is_some_and(|at| now >= at);
            let busy = self.previous[provider]
                .values()
                .any(|state| *state == Live::Busy);
            if !(written || due || stale || busy) {
                continue;
            }
            self.read_at[provider] = now_secs;
            let seen = if provider == CLAUDE {
                claude_sessions(
                    host,
                    &self.session_dirs,
                    &mut self.records,
                    &mut self.tails[CLAUDE],
                )
            } else {
                codex_sessions(host, now, &mut self.tails[CODEX], &mut self.helpers)
            };
            self.expires[provider] = seen.iter().filter_map(|session| session.expires).min();
            let working = seen.iter().any(|session| session.state == Live::Busy);
            let mut newest: Vec<&Seen> = seen.iter().collect();
            newest.sort_by_key(|session| std::cmp::Reverse(session.at));
            let newest = newest
                .iter()
                .take(NEWEST)
                .map(|session| Session {
                    name: session.name.clone(),
                    working: session.state == Live::Busy,
                    waiting: session.state == Live::Waiting,
                    process: session.process,
                })
                .collect();
            let finished = seen
                .iter()
                .find(|session| {
                    self.seeded[provider]
                        && matches!(session.state, Live::Done | Live::Idle)
                        && self.previous[provider].get(&session.key) == Some(&Live::Busy)
                })
                .map(|session| session.process);
            self.previous[provider] = seen
                .into_iter()
                .map(|session| (session.key, session.state))
                .collect();
            self.seeded[provider] = true;
            out.push(ProviderScan {
                provider,
                working,
                newest,
                finished,
            });
        }
        out
    }
}

fn record_status(record: &Value) -> Option<Rec> {
    let tempo = record.get("tempo").and_then(Value::as_str);
    let status = record.get("status").and_then(Value::as_str);
    match (tempo, status) {
        (Some("blocked"), _) | (_, Some("waiting")) => Some(Rec::Waiting),
        (Some("active"), _) | (_, Some("busy")) => Some(Rec::Busy),
        (Some("idle"), _) | (_, Some("idle")) => Some(Rec::Idle),
        _ => None,
    }
}

const MAX_DEPTH: usize = 12;
const MAX_ITEMS: usize = 512;

/// One JSON document of at most `most` bytes, `MAX_DEPTH` levels and `MAX_ITEMS` members in
/// any one array or object. A UTF-8 BOM is tolerated.
pub(crate) fn parse_bounded(bytes: &[u8], most: usize) -> Option<Value> {
    if bytes.len() > most {
        return None;
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let value: Value = serde_json::from_slice(bytes).ok()?;
    within_bounds(&value, 0).then_some(value)
}

fn within_bounds(value: &Value, depth: usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    match value {
        Value::Array(items) => {
            items.len() <= MAX_ITEMS && items.iter().all(|item| within_bounds(item, depth + 1))
        }
        Value::Object(members) => {
            members.len() <= MAX_ITEMS
                && members
                    .values()
                    .all(|member| within_bounds(member, depth + 1))
        }
        _ => true,
    }
}

fn project_slug(cwd: &str) -> String {
    cwd.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn record_name(record: &Value) -> String {
    record
        .get("name")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| {
            record
                .get("cwd")
                .and_then(Value::as_str)
                .and_then(|cwd| Path::new(cwd).file_name())
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| UNNAMED.to_string())
}

type RecordKey = (PathBuf, String);

/// A session that stopped to ask, or one whose stop could not be placed in time.
#[derive(Debug, Default)]
pub struct Blocked {
    /// Names of the sessions that newly wait for an answer.
    pub names: Vec<String>,
    /// Process ids whose waiting state could not be shown to be new.
    pub unproven: Vec<String>,
}

/// Finds Claude Code sessions that stopped to ask.
#[derive(Default)]
pub struct BlockedScanner {
    seen: HashMap<RecordKey, Rec>,
    seeded: bool,
    discovered_at: u64,
    read_at_ms: u64,
}

impl BlockedScanner {
    /// Forgets everything; the next read only learns the present state.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// When it is time to look for profiles again, the folders to watch.
    pub fn folders(&mut self, host: &dyn SessionHost, now_secs: u64) -> Option<Vec<PathBuf>> {
        if now_secs.saturating_sub(self.discovered_at) < FOLDER_SCAN_SECONDS {
            return None;
        }
        self.discovered_at = now_secs;
        Some(host.claude_session_dirs())
    }

    /// Whether the quiet time since the last read has run out.
    pub fn due(&self, now_secs: u64) -> bool {
        now_secs.saturating_sub(self.read_at_ms / 1000) >= QUIET_SCAN_SECONDS
    }

    pub fn read(&mut self, dirs: &[PathBuf], now_ms: u64) -> Blocked {
        let before = std::mem::replace(&mut self.read_at_ms, now_ms);
        let mut out = Blocked::default();
        let mut current: HashMap<RecordKey, Rec> = HashMap::new();
        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(dir) else {
                for (key, old) in self.seen.iter() {
                    if key.0 == *dir {
                        current.insert(key.clone(), *old);
                    }
                }
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .is_none_or(|ext| !ext.eq_ignore_ascii_case("json"))
                {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    continue;
                };
                let Some(record) = parse_bounded(&bytes, RECORD_BYTES) else {
                    continue;
                };
                let file = entry.file_name().to_string_lossy().into_owned();
                let key: RecordKey = (dir.clone(), file);
                let state = record_status(&record).unwrap_or(Rec::Idle);
                let updated_ms = record
                    .get("statusUpdatedAt")
                    .and_then(Value::as_f64)
                    .map_or(0, |v| v as u64);
                let old = self.seen.get(&key).copied();
                if self.seeded && state == Rec::Waiting {
                    let observed = match old {
                        Some(Rec::Busy) => Some(true),
                        Some(Rec::Waiting) => None,
                        _ if updated_ms > before => Some(false),
                        _ => None,
                    };
                    match observed {
                        Some(true) => out.names.push(record_name(&record)),
                        Some(false) => out.unproven.push(
                            path.file_stem()
                                .map_or_else(String::new, |s| s.to_string_lossy().into_owned()),
                        ),
                        None => {}
                    }
                }
                current.insert(key, state);
            }
        }
        self.seen = current;
        self.seeded = true;
        out
    }
}

fn read_record(host: &dyn SessionHost, path: &Path) -> Option<ClaudeRecord> {
    let bytes = std::fs::read(path).ok()?;
    host.bytes_read(bytes.len() as u64);
    let record = parse_bounded(&bytes, RECORD_BYTES)?;
    let pid = record
        .get("pid")
        .and_then(Value::as_f64)
        .map(|v| v as u32)
        .or_else(|| path.file_stem()?.to_str()?.parse().ok())?;
    Some(ClaudeRecord {
        pid,
        started_ms: record
            .get("startedAt")
            .and_then(Value::as_f64)
            .map(|v| v as u64),
        session_id: record
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_string),
        cwd: record.get("cwd")?.as_str()?.to_string(),
        status: record_status(&record),
        name: record_name(&record),
    })
}

fn claude_sessions(
    host: &dyn SessionHost,
    dirs: &[PathBuf],
    records: &mut Records,
    tails: &mut HashMap<PathBuf, Tail>,
) -> Vec<Seen> {
    let mut files = HashMap::new();
    let mut live: Vec<(PathBuf, PathBuf, SystemTime, ClaudeRecord)> = Vec::new();
    for dir in dirs {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_none_or(|ext| !ext.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            let file = match records.files.remove(&path) {
                Some(file) if file.modified == modified && file.len == meta.len() => file,
                _ => RecordFile {
                    modified,
                    len: meta.len(),
                    record: read_record(host, &path),
                },
            };
            if let Some(record) = &file.record
                && host.process_alive(record.pid, record.started_ms)
            {
                live.push((dir.clone(), path.clone(), modified, record.clone()));
            }
            files.insert(path, file);
        }
    }
    records.files = files;
    let mut chosen: Vec<(PathBuf, PathBuf, SystemTime, ClaudeRecord)> = Vec::new();
    let mut by_id: HashMap<String, usize> = HashMap::new();
    for item in live {
        let Some(id) = item.3.session_id.clone() else {
            chosen.push(item);
            continue;
        };
        match by_id.get(&id) {
            Some(&at) => {
                if item.3.started_ms.unwrap_or(0) > chosen[at].3.started_ms.unwrap_or(0) {
                    chosen[at] = item;
                }
            }
            None => {
                by_id.insert(id, chosen.len());
                chosen.push(item);
            }
        }
    }
    records.transcripts.retain(|id, _| by_id.contains_key(id));
    let mut kept = HashMap::new();
    let mut out = Vec::new();
    for (dir, file, written, record) in chosen {
        let mut state = match record.status {
            Some(Rec::Busy) => Live::Busy,
            Some(Rec::Waiting) => Live::Waiting,
            Some(Rec::Idle) | None => Live::Idle,
        };
        let mut at = written;
        if record.status.is_none()
            && let Some(id) = &record.session_id
            && let Some(base) = dir.parent()
            && let Some(path) = records.transcript(base, id, &record.cwd)
            && let Ok(meta) = std::fs::metadata(&path)
        {
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            let mut tail = Tail::at(tails, &path, modified, meta.len());
            match tail.turn(host, CLAUDE, &path) {
                Some(Turn::Open) => state = Live::Busy,
                Some(Turn::Ended | Turn::Aborted) => state = Live::Idle,
                None => {}
            }
            at = modified;
            kept.insert(path, tail);
        }
        let key = match &record.session_id {
            Some(id) => dir.join(id),
            None => file,
        };
        out.push(Seen {
            key,
            name: record.name,
            state,
            at,
            expires: None,
            process: record.started_ms.map(|started| (record.pid, started)),
        });
    }
    *tails = kept;
    out
}

fn codex_sessions(
    host: &dyn SessionHost,
    now: SystemTime,
    tails: &mut HashMap<PathBuf, Tail>,
    helpers: &mut HashMap<PathBuf, bool>,
) -> Vec<Seen> {
    let stale = Duration::from_secs(STALE_SECONDS);
    let mut files = Vec::new();
    if let Some(dir) = host.codex_sessions_dir() {
        list_codex(&dir, 3, &mut files);
    }
    let mut kept = HashMap::new();
    let mut out = Vec::new();
    for (path, modified, len) in files {
        let mut tail = Tail::at(tails, &path, modified, len);
        let recent = now.duration_since(modified).unwrap_or_default() <= stale;
        let state = if recent {
            Some(if tail.turn(host, CODEX, &path) == Some(Turn::Ended) {
                Live::Done
            } else {
                Live::Busy
            })
        } else if tail.unheld || tail.turn.is_some_and(|turn| turn != Some(Turn::Open)) {
            None
        } else if !held_for_writing(&path) {
            tail.unheld = true;
            None
        } else {
            (tail.turn(host, CODEX, &path) == Some(Turn::Open)).then_some(Live::Busy)
        };
        let helper = state.is_some()
            && match helpers.get(&path) {
                Some(&helper) => helper,
                None => {
                    let found = is_subagent(&path);
                    if let Some(helper) = found {
                        helpers.insert(path.clone(), helper);
                    }
                    found.unwrap_or(false)
                }
            };
        if let Some(state) = state
            && !helper
        {
            out.push(Seen {
                key: path.clone(),
                name: path
                    .file_stem()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                state,
                at: modified,
                expires: recent.then(|| modified + stale + Duration::from_millis(100)),
                process: None,
            });
        }
        kept.insert(path, tail);
    }
    helpers.retain(|path, _| kept.contains_key(path));
    *tails = kept;
    out
}

fn is_subagent(path: &Path) -> Option<bool> {
    use std::io::{BufRead, BufReader, Read};
    let file = std::fs::File::open(path).ok()?;
    let mut line = Vec::new();
    BufReader::new(file.take(FIRST_LINE_BYTES))
        .read_until(b'\n', &mut line)
        .ok()?;
    if line.last() != Some(&b'\n') {
        return (line.len() as u64 >= FIRST_LINE_BYTES).then_some(false);
    }
    let Some(record) = parse_bounded(&line, FIRST_LINE_BYTES as usize) else {
        return Some(false);
    };
    if record.get("type").and_then(Value::as_str) != Some("session_meta") {
        return Some(false);
    }
    Some(record.pointer("/payload/source/subagent").is_some())
}

/// A writer that still has the file open refuses a reader that denies writers.
#[cfg(windows)]
fn held_for_writing(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const SHARING_VIOLATION: i32 = 32;
    match std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
    {
        Ok(_) => false,
        Err(error) => error.raw_os_error() == Some(SHARING_VIOLATION),
    }
}

/// Other systems do not say who holds a file.
#[cfg(not(windows))]
fn held_for_writing(_path: &Path) -> bool {
    false
}

fn list_codex(dir: &Path, levels: u32, found: &mut Vec<(PathBuf, SystemTime, u64)>) {
    if levels == 0 {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "jsonl")
                && let Ok(meta) = std::fs::metadata(&path)
                && let Ok(modified) = meta.modified()
            {
                found.push((path, modified, meta.len()));
            }
        }
        return;
    }
    let mut names: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    names.sort();
    for path in names.iter().rev().take(2) {
        list_codex(path, levels - 1, found);
    }
}

fn turn_of(host: &dyn SessionHost, provider: usize, path: &Path) -> Option<Turn> {
    use std::io::{Read, Seek, SeekFrom};
    let (window, windows) = if provider == CLAUDE {
        (CLAUDE_TAIL_BYTES, 1)
    } else {
        (CODEX_WINDOW_BYTES, CODEX_WINDOWS)
    };
    let limit = (window * windows) as usize;
    let mut file = std::fs::File::open(path).ok()?;
    let mut end = file.seek(SeekFrom::End(0)).ok()?;
    let mut carried: Vec<u8> = Vec::new();
    for _ in 0..windows {
        if end == 0 {
            break;
        }
        let start = end.saturating_sub(window);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut buf = Vec::with_capacity((end - start) as usize);
        (&mut file).take(end - start).read_to_end(&mut buf).ok()?;
        host.bytes_read(buf.len() as u64);
        if buf.len() as u64 == end - start {
            buf.extend_from_slice(&carried);
        }
        let cut = if start > 0 && buf.first() != Some(&b'\n') {
            buf.iter()
                .position(|&byte| byte == b'\n')
                .unwrap_or(buf.len())
        } else {
            0
        };
        for line in buf[cut..].rsplit(|&byte| byte == b'\n') {
            let Some(record) = parse_bounded(line, limit) else {
                continue;
            };
            let turn = if provider == CLAUDE {
                claude_record(&record)
            } else {
                codex_record(&record)
            };
            if turn.is_some() {
                return turn;
            }
        }
        buf.truncate(cut);
        carried = buf;
        end = start;
    }
    None
}

fn claude_record(record: &Value) -> Option<Turn> {
    if record.get("isSidechain").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    match record.get("type")?.as_str()? {
        "assistant" => {
            let stop = record
                .pointer("/message/stop_reason")
                .and_then(Value::as_str);
            Some(if stop == Some("tool_use") {
                Turn::Open
            } else {
                Turn::Ended
            })
        }
        "user" => Some(if is_interruption(record) {
            Turn::Ended
        } else {
            Turn::Open
        }),
        _ => None,
    }
}

fn is_interruption(record: &Value) -> bool {
    const INTERRUPTION: &str = "[Request interrupted by user";
    match record.pointer("/message/content") {
        Some(Value::String(text)) => text.starts_with(INTERRUPTION),
        Some(Value::Array(blocks)) => blocks.iter().any(|block| {
            block
                .get("text")
                .and_then(Value::as_str)
                .is_some_and(|text| text.starts_with(INTERRUPTION))
        }),
        _ => false,
    }
}

fn codex_record(record: &Value) -> Option<Turn> {
    if record.get("type")?.as_str()? != "event_msg" {
        return None;
    }
    match record.pointer("/payload/type")?.as_str()? {
        "task_started" => Some(Turn::Open),
        "task_complete" => Some(Turn::Ended),
        "turn_aborted" => Some(Turn::Aborted),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_tool_use_stop_keeps_the_turn_open() {
        let record = json!({"type": "assistant", "message": {"stop_reason": "tool_use"}});
        assert!(claude_record(&record) == Some(Turn::Open));
        let record = json!({"type": "assistant", "message": {"stop_reason": "end_turn"}});
        assert!(claude_record(&record) == Some(Turn::Ended));
    }

    #[test]
    fn an_interruption_ends_the_turn_and_a_side_chain_is_ignored() {
        let record =
            json!({"type": "user", "message": {"content": "[Request interrupted by user]"}});
        assert!(claude_record(&record) == Some(Turn::Ended));
        let record = json!({"type": "user", "isSidechain": true});
        assert!(claude_record(&record).is_none());
    }

    #[test]
    fn tempo_outranks_nothing_and_waiting_wins() {
        assert!(record_status(&json!({"status": "waiting"})) == Some(Rec::Waiting));
        assert!(
            record_status(&json!({"tempo": "blocked", "status": "busy"})) == Some(Rec::Waiting)
        );
        assert!(record_status(&json!({})).is_none());
    }
}
