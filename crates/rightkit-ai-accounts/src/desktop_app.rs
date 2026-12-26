//! Claude Desktop as installed for the current user on Windows: its data folder, whether it is
//! running, the signed-in account, the organization and account folders, and the newest usage
//! response it cached. Read only; no credential is read.

use crate::desktop_usage_cache::{self, is_account_id};
use crate::usage_live::{
    DesktopReading, LimitWindow, Wording, claude_reset_credits, claude_windows,
};
use crate::usage_windows::ResetCredits;
use rightkit_launcher::json;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

const SHARING_VIOLATION: i32 = 32;
const CONFIG_MAX_BYTES: u64 = 512 * 1024;
const FRESH_SECONDS: u64 = 30 * 60;
const FUTURE_SLACK_SECONDS: u64 = 5 * 60;

pub fn data_dir() -> Option<PathBuf> {
    rightkit_env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|path| path.join("Claude"))
}

pub fn read_bounded(path: &Path, max: u64) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    std::fs::read(path).ok()
}

pub fn running() -> bool {
    let Some(dir) = data_dir() else {
        return false;
    };
    match std::fs::OpenOptions::new()
        .write(true)
        .open(dir.join("lockfile"))
    {
        Ok(_) => false,
        Err(error) => error.raw_os_error() == Some(SHARING_VIOLATION),
    }
}

type AccountRead = ((SystemTime, u64), Option<String>);

static ACCOUNT: Mutex<Option<AccountRead>> = Mutex::new(None);

/// `on_read` is told the size of each config file read; an unchanged file is not read again.
pub fn signed_in_account(on_read: &dyn Fn(u64)) -> Option<String> {
    if !running() {
        return None;
    }
    let path = data_dir()?.join("config.json");
    let meta = std::fs::metadata(&path).ok()?;
    let stamp = (meta.modified().ok()?, meta.len());
    let mut held = ACCOUNT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((read, account)) = held.as_ref()
        && *read == stamp
    {
        return account.clone();
    }
    let bytes = read_bounded(&path, CONFIG_MAX_BYTES)?;
    on_read(bytes.len() as u64);
    let account = string_member(&bytes, "lastKnownAccountUuid")
        .map(|id| id.to_ascii_lowercase())
        .filter(|id| is_account_id(id));
    *held = Some((stamp, account.clone()));
    account
}

pub fn organizations(account: &str) -> Vec<String> {
    let Some(root) = data_dir() else {
        return Vec::new();
    };
    let mut found: Vec<String> = Vec::new();
    for parent in ["claude-code-sessions", "local-agent-mode-sessions"] {
        let Ok(entries) = std::fs::read_dir(root.join(parent).join(account)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if is_account_id(&name) && !found.contains(&name) {
                found.push(name);
            }
        }
    }
    found
}

pub fn account_folders() -> Vec<(String, u64)> {
    let Some(root) = data_dir() else {
        return Vec::new();
    };
    let mut found: Vec<(String, u64)> = Vec::new();
    for parent in ["claude-code-sessions", "local-agent-mode-sessions"] {
        let Ok(entries) = std::fs::read_dir(root.join(parent)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !is_account_id(&name) {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_dir() {
                continue;
            }
            let modified = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |since| since.as_secs());
            match found.iter_mut().find(|(id, _)| *id == name) {
                Some(slot) => slot.1 = slot.1.max(modified),
                None => found.push((name, modified)),
            }
        }
    }
    found
}

fn skip_space(text: &[u8], mut at: usize) -> usize {
    while text.get(at).is_some_and(|byte| byte.is_ascii_whitespace()) {
        at += 1;
    }
    at
}

fn member_value(text: &[u8], key: &str) -> Option<usize> {
    let needle = format!("\"{key}\"");
    let needle = needle.as_bytes();
    let mut from = 0usize;
    while let Some(found) = text
        .get(from..)?
        .windows(needle.len())
        .position(|window| window == needle)
    {
        let at = skip_space(text, from + found + needle.len());
        if text.get(at) == Some(&b':') {
            return Some(skip_space(text, at + 1));
        }
        from += found + 1;
    }
    None
}

fn string_member(text: &[u8], key: &str) -> Option<String> {
    let start = member_value(text, key)?;
    let rest = text.get(start..)?.strip_prefix(b"\"")?;
    let end = rest.iter().position(|byte| *byte == b'"')?;
    let value = rest.get(..end)?;
    if value.contains(&b'\\') {
        return None;
    }
    String::from_utf8(value.to_vec()).ok()
}

pub fn object_member<'a>(text: &'a [u8], key: &str) -> Option<&'a [u8]> {
    let start = member_value(text, key)?;
    let rest = text.get(start..)?;
    if rest.first() != Some(&b'{') {
        return None;
    }
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (index, byte) in rest.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if *byte == b'\\' {
                escaped = true;
            } else if *byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match *byte {
            b'"' => in_string = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return rest.get(..=index);
                }
            }
            _ => {}
        }
    }
    None
}

pub fn cached_usage(
    wording: &dyn Wording,
    organizations: &[String],
    now: u64,
    not_before: u64,
) -> Result<DesktopReading, &'static str> {
    if organizations.is_empty() {
        return Err("no organization is filed under the account");
    }
    let dir = data_dir()
        .map(|dir| dir.join("Cache").join("Cache_Data"))
        .filter(|dir| dir.is_dir())
        .ok_or("no Claude Desktop cache folder")?;
    let cached = desktop_usage_cache::usage_responses(&dir, organizations)
        .ok_or("the cache index could not be read")?;
    let mut newest: Option<DesktopReading> = None;
    let mut resets: Option<(u64, Option<ResetCredits>)> = None;
    for response in &cached {
        let Some(root) = json::parse(&response.body, desktop_usage_cache::MAX_JSON_BYTES) else {
            continue;
        };
        if root
            .get("cedar_ember")
            .is_some_and(|block| !matches!(block, json::Value::Null))
            && resets.is_none_or(|(captured, _)| response.captured > captured)
        {
            resets = Some((response.captured, claude_reset_credits(&root, now)));
        }
        let windows = claude_windows(wording, &root);
        if windows.is_empty() {
            continue;
        }
        let reading = DesktopReading {
            windows,
            captured: response.captured,
            aged: false,
            resets: None,
        };
        if newest
            .as_ref()
            .is_none_or(|best| reading.captured > best.captured)
        {
            newest = Some(reading);
        }
    }
    let mut reading = newest.ok_or("no usage response is cached for the account")?;
    reading.resets = resets.and_then(|(_, found)| found);
    if reading.captured > now + FUTURE_SLACK_SECONDS {
        return Err("the cached reading is dated in the future");
    }
    reading.aged = now.saturating_sub(reading.captured) > FRESH_SECONDS;
    if reading.captured < not_before {
        return Err("the cached reading predates the account change");
    }
    let reset = |window: &LimitWindow| window.resets_at.is_some_and(|reset| reset <= now);
    if reading.windows.iter().any(reset) {
        reading.aged = true;
        for window in reading.windows.iter_mut().filter(|window| reset(window)) {
            window.fraction = 0.0;
            window.resets_at = None;
            window.unknown = true;
        }
    }
    Ok(reading)
}
