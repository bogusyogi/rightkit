//! Claude Code's saved sessions: list, read, rename and fork the transcripts under
//! `<config dir>/projects/<project>/<session id>.jsonl`, so a session started in Claude Code
//! can be picked up. `config_dir` is the account's `CLAUDE_CONFIG_DIR` (by default
//! `~/.claude`). Nothing here deletes a session.
//!
//! Unverified: the transcript field names, including the `custom-title` line a rename appends,
//! follow the Agent SDK, not a recorded session.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

use serde_json::{json, Value};

const MAX_TITLE_BYTES: usize = 256;

/// A listed summary, keyed by path, modification time and length: a changed file is re-read.
type SummaryKey = (PathBuf, Option<SystemTime>, u64);

/// The summaries of the last listing only, so a deleted session leaves nothing behind.
static SUMMARIES: Mutex<BTreeMap<SummaryKey, SavedSession>> = Mutex::new(BTreeMap::new());

/// One saved session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedSession {
    pub session_id: String,
    pub path: PathBuf,
    /// The working directory the session recorded.
    pub cwd: Option<String>,
    pub git_branch: Option<String>,
    /// The title set by a rename.
    pub custom_title: Option<String>,
    /// The CLI's own summary.
    pub summary: Option<String>,
    pub first_prompt: Option<String>,
    pub modified: Option<SystemTime>,
}

/// One message of a saved session.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedMessage {
    /// `user` or `assistant`.
    pub role: String,
    pub uuid: String,
    pub parent_uuid: Option<String>,
    pub timestamp: Option<String>,
    /// The `message` object as saved.
    pub message: Value,
}

/// Every saved session of `config_dir`, newest first. `cwd` keeps only the sessions that
/// recorded that working directory. A missing folder lists nothing; an unreadable transcript
/// is left out.
pub fn list_sessions(config_dir: &Path, cwd: Option<&Path>) -> io::Result<Vec<SavedSession>> {
    let previous = std::mem::take(&mut *summaries());
    let mut cache = BTreeMap::new();
    let mut sessions = Vec::new();
    for project in project_dirs(config_dir)? {
        let Ok(entries) = fs::read_dir(&project) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() || path.extension().is_none_or(|ext| ext != "jsonl") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if check_session_id(id).is_err() {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            let key = (path.clone(), meta.modified().ok(), meta.len());
            let session = match previous.get(&key) {
                Some(hit) => hit.clone(),
                None => {
                    let Ok(session) = summarize(id, &path) else {
                        continue;
                    };
                    session
                }
            };
            cache.insert(key, session.clone());
            if cwd.is_some_and(|wanted| {
                session
                    .cwd
                    .as_deref()
                    .is_none_or(|recorded| Path::new(recorded) != wanted)
            }) {
                continue;
            }
            sessions.push(session);
        }
    }
    *summaries() = cache;
    sessions.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    Ok(sessions)
}

fn summaries() -> MutexGuard<'static, BTreeMap<SummaryKey, SavedSession>> {
    SUMMARIES.lock().unwrap_or_else(|e| e.into_inner())
}

/// The listing entry of one session.
pub fn session_info(config_dir: &Path, session_id: &str) -> io::Result<SavedSession> {
    let path = find_session(config_dir, session_id)?;
    summarize(session_id, &path)
}

/// The user and assistant messages of one session in file order, without subagent and meta
/// lines. Branches left behind by a rewind are included; `parent_uuid` tells them apart.
pub fn read_session(config_dir: &Path, session_id: &str) -> io::Result<Vec<SavedMessage>> {
    let path = find_session(config_dir, session_id)?;
    let mut messages = Vec::new();
    for_each_line(&path, |line| {
        let Some(role @ ("user" | "assistant")) = line.get("type").and_then(Value::as_str) else {
            return;
        };
        if is_side_line(&line) {
            return;
        }
        let (Some(uuid), Some(message)) = (text(&line, "uuid"), line.get("message")) else {
            return;
        };
        messages.push(SavedMessage {
            role: role.to_string(),
            uuid,
            parent_uuid: text(&line, "parentUuid"),
            timestamp: text(&line, "timestamp"),
            message: message.clone(),
        });
    })?;
    Ok(messages)
}

/// The title without surrounding spaces, if it is 1 to 256 bytes on one line.
pub(crate) fn session_title(title: &str) -> Option<&str> {
    let title = title.trim();
    let ok =
        !title.is_empty() && title.len() <= MAX_TITLE_BYTES && !title.chars().any(char::is_control);
    ok.then_some(title)
}

/// Give a session a title by appending a `custom-title` line.
pub fn rename_session(config_dir: &Path, session_id: &str, title: &str) -> io::Result<()> {
    let Some(title) = session_title(title) else {
        return Err(invalid("title must be 1 to 256 bytes on one line"));
    };
    let path = find_session(config_dir, session_id)?;
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(invalid("session transcript is not a regular file"));
    }
    let mut file = OpenOptions::new().read(true).append(true).open(&path)?;
    let mut record = String::new();
    if file.seek(SeekFrom::End(0))? > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0u8; 1];
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            record.push('\n');
        }
    }
    record.push_str(
        &json!({"type": "custom-title", "customTitle": title, "sessionId": session_id}).to_string(),
    );
    record.push('\n');
    file.write_all(record.as_bytes())
}

/// Copy a session under a new id, in the same project folder, and return that id. Lines that
/// are not whole JSON, such as one still being written, are left out.
pub fn fork_session(config_dir: &Path, session_id: &str) -> io::Result<String> {
    let source = find_session(config_dir, session_id)?;
    let new_id = rightkit_agent_engine_protocol::uuid_v7();
    let target = source.with_file_name(format!("{new_id}.jsonl"));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)?;
    let mut out = io::BufWriter::new(file);
    let mut failure: Option<io::Error> = None;
    let read = for_each_line(&source, |mut line| {
        if let Some(id) = line.get_mut("sessionId") {
            *id = Value::String(new_id.clone());
        }
        if failure.is_none() {
            if let Err(error) = writeln!(out, "{line}") {
                failure = Some(error);
            }
        }
    });
    let written = match failure {
        Some(error) => Err(error),
        None => out.flush(),
    };
    if let Err(error) = read.and(written) {
        drop(out);
        let _ = fs::remove_file(&target);
        return Err(error);
    }
    Ok(new_id)
}

fn invalid(reason: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, reason.to_string())
}

/// A session id names a file, so it must not carry a path.
fn check_session_id(id: &str) -> io::Result<()> {
    if !id.is_empty()
        && id.len() <= 128
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        Ok(())
    } else {
        Err(invalid("not a session id"))
    }
}

fn project_dirs(config_dir: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(config_dir.join("projects")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    Ok(entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect())
}

fn find_session(config_dir: &Path, session_id: &str) -> io::Result<PathBuf> {
    check_session_id(session_id)?;
    let name = format!("{session_id}.jsonl");
    project_dirs(config_dir)?
        .into_iter()
        .map(|project| project.join(&name))
        .find(|path| path.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such session"))
}

fn for_each_line(path: &Path, mut each: impl FnMut(Value)) -> io::Result<()> {
    for line in BufReader::new(File::open(path)?).split(b'\n') {
        if let Ok(value) = serde_json::from_slice::<Value>(&line?) {
            each(value);
        }
    }
    Ok(())
}

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_string)
}

fn is_side_line(line: &Value) -> bool {
    ["isSidechain", "isMeta"]
        .iter()
        .any(|key| line.get(*key).and_then(Value::as_bool) == Some(true))
}

/// The typed text of a user line: a string, or its first text block.
fn prompt_text(line: &Value) -> Option<String> {
    let content = line.pointer("/message/content")?;
    if let Some(prompt) = content.as_str() {
        return Some(prompt.to_string());
    }
    content
        .as_array()?
        .iter()
        .find_map(|block| text(block, "text"))
}

fn summarize(session_id: &str, path: &Path) -> io::Result<SavedSession> {
    let mut session = SavedSession {
        session_id: session_id.to_string(),
        path: path.to_path_buf(),
        cwd: None,
        git_branch: None,
        custom_title: None,
        summary: None,
        first_prompt: None,
        modified: fs::metadata(path)?.modified().ok(),
    };
    for_each_line(path, |line| {
        if session.cwd.is_none() {
            session.cwd = text(&line, "cwd");
        }
        if let Some(branch) = text(&line, "gitBranch") {
            session.git_branch = Some(branch);
        }
        match line.get("type").and_then(Value::as_str) {
            Some("custom-title") => session.custom_title = text(&line, "customTitle"),
            Some("summary") => session.summary = text(&line, "summary"),
            Some("user") if session.first_prompt.is_none() && !is_side_line(&line) => {
                session.first_prompt = prompt_text(&line);
            }
            _ => {}
        }
    })?;
    Ok(session)
}
