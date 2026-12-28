//! The command folder a settings owner (a tray or notch app) watches for changes other processes
//! ask for, and the helpers a settings CLI needs around it. One JSON file per command, written
//! whole under a temporary name and renamed into place, then the owner is woken; the owner writes
//! a typed answer to `results/<stem>.json`. The app names the folder and the wake-up; nothing here
//! knows a product.
//!
//! Also here: the value helpers a settings CLI shares (type-checked parsing against the value the
//! owner publishes now, equality that treats `3` and `3.0` alike, and close-match suggestions for
//! a misspelt key).

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Why handing the owner a command failed.
#[derive(Debug)]
pub enum SendError {
    /// The command folder could not be created.
    Folder(std::io::Error),
    /// The command file could not be written.
    Write(std::io::Error),
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Folder(e) | Self::Write(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for SendError {}

/// A command folder (for example `<state folder>/hub-commands`).
#[derive(Clone, Debug)]
pub struct CommandFolder {
    dir: PathBuf,
}

impl CommandFolder {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The folder itself.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Writes `body` as `<nanoseconds since the epoch>.json`, whole, through an atomic replace,
    /// creating the folder first; returns the stem the owner answers under. The caller wakes the
    /// owner afterwards ([`wake_owner`]).
    pub fn send(&self, body: &Value) -> Result<String, SendError> {
        std::fs::create_dir_all(&self.dir).map_err(SendError::Folder)?;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let bytes = serde_json::to_vec(body)
            .map_err(|e| SendError::Write(std::io::Error::other(e.to_string())))?;
        crate::atomic_write(&self.dir.join(format!("{stamp}.json")), &bytes)
            .map_err(SendError::Write)?;
        Ok(stamp.to_string())
    }

    /// The owner's side: up to `max` waiting command files in name order, which is send order
    /// for files named by [`CommandFolder::send`]. Folders, links and pipes are left out: they
    /// are not commands and must not take a command's place or block its reader.
    pub fn pending(&self, max: usize) -> Vec<PendingCommand> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect();
        files.sort();
        files.truncate(max);
        files
            .into_iter()
            .map(|path| PendingCommand {
                stem: path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path,
            })
            .collect()
    }

    /// Writes `results/<stem>.json` whole, first removing results older than `kept`. A removal
    /// that fails is passed to `removal_failed` and does not stop the write.
    pub fn answer(
        &self,
        stem: &str,
        answer: &Value,
        kept: Duration,
        mut removal_failed: impl FnMut(std::io::Error),
    ) -> bool {
        let folder = self.dir.join("results");
        if std::fs::create_dir_all(&folder).is_err() {
            return false;
        }
        if let Ok(entries) = std::fs::read_dir(&folder) {
            for entry in entries.flatten() {
                let old = entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|at| at.elapsed().ok())
                    .is_some_and(|age| age > kept);
                if old {
                    if let Err(error) = std::fs::remove_file(entry.path()) {
                        removal_failed(error);
                    }
                }
            }
        }
        crate::atomic_write(
            &folder.join(format!("{stem}.json")),
            answer.to_string().as_bytes(),
        )
        .is_ok()
    }

    /// Polls `results/<stem>.json` every `poll` for up to `timeout`; returns the owner's `status`
    /// and `reason` once it is written, `None` when the owner gave no typed answer in time.
    pub fn wait_for_result(
        &self,
        stem: &str,
        timeout: Duration,
        poll: Duration,
    ) -> Option<(String, Option<String>)> {
        let file = self.dir.join("results").join(format!("{stem}.json"));
        let deadline = Instant::now() + timeout;
        loop {
            let body = std::fs::read(&file)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            if let Some(status) = body.as_ref().and_then(|b| b["status"].as_str()) {
                return Some((
                    status.to_string(),
                    body.as_ref()
                        .and_then(|b| b["reason"].as_str())
                        .map(str::to_string),
                ));
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(poll);
        }
    }
}

/// A command file the owner has not answered. Remove `path` once the answer is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingCommand {
    pub path: PathBuf,
    pub stem: String,
}

/// Whether `stem` is a send stamp: 1 to 32 digits.
pub fn is_command_stamp(stem: &str) -> bool {
    !stem.is_empty() && stem.len() <= 32 && stem.bytes().all(|b| b.is_ascii_digit())
}

/// Whether the send stamp `stem` (nanoseconds since the epoch) is within `window` of now, in
/// either direction.
pub fn command_stamp_is_fresh(stem: &str, window: Duration) -> bool {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    stem.parse::<u128>()
        .is_ok_and(|stamp| now.abs_diff(stamp) <= window.as_nanos())
}

/// Looks at the published state file at `path` every `poll` for up to `timeout` until
/// `settings[key]` shows `wanted` (numbers compare by value). One read-only view of the file is
/// kept, which re-reads only when the file's stamp changed; a view that cannot be opened yet (file
/// absent or damaged) is tried again on the next look. `namespace` is the view's schema namespace.
pub fn wait_for_setting(
    path: &Path,
    namespace: &str,
    key: &str,
    wanted: &Value,
    timeout: Duration,
    poll: Duration,
) -> bool {
    let deadline = Instant::now() + timeout;
    let mut view = None;
    loop {
        if view.is_none() {
            view = crate::open_published_state(path, namespace).ok().flatten();
        }
        if let Some(store) = &view {
            let shown = store.get()["settings"][key].clone();
            if !shown.is_null() && same_value(&shown, wanted) {
                return true;
            }
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(poll);
    }
}

/// Wakes the owner after a command was written. On macOS it posts the Darwin notification
/// `mac_notification`; on Windows it signals the auto-reset event `windows_event` (for example
/// `Local\<id>.command`), creating it when absent so an owner that starts later still sees the
/// request, then closes the handle. Elsewhere it does nothing.
#[allow(unused_variables)]
pub fn wake_owner(windows_event: &str, mac_notification: &str) {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn notify_post(name: *const std::ffi::c_char) -> u32;
        }
        if let Ok(name) = std::ffi::CString::new(mac_notification) {
            // SAFETY: `name` is a NUL-terminated string that outlives the call.
            unsafe { notify_post(name.as_ptr()) };
        }
    }
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateEventW(
                attributes: *const std::ffi::c_void,
                manual_reset: i32,
                initial_state: i32,
                name: *const u16,
            ) -> *mut std::ffi::c_void;
            fn SetEvent(event: *mut std::ffi::c_void) -> i32;
            fn CloseHandle(object: *mut std::ffi::c_void) -> i32;
        }
        let name: Vec<u16> = windows_event
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: NUL-terminated name; the handle is closed straight after the signal.
        unsafe {
            let event = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
            if !event.is_null() {
                SetEvent(event);
                CloseHandle(event);
            }
        }
    }
}

/// A value as a person reads it: text bare, a list joined with commas, anything else as JSON.
pub fn show_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(show_value).collect::<Vec<_>>().join(", "),
        other => other.to_string(),
    }
}

/// Parses `text` into the same JSON type as `current`, the value the owner publishes now. Lists
/// are comma-separated ids; a list of anything but text, a null or an object cannot be set. The
/// error continues the sentence "`<key>` ...".
pub fn parse_value_like(text: &str, current: &Value) -> Result<Value, String> {
    let trimmed = text.trim();
    match current {
        Value::Bool(_) => match trimmed.to_lowercase().as_str() {
            "true" | "on" => Ok(json!(true)),
            "false" | "off" => Ok(json!(false)),
            _ => Err(format!(
                "is a switch: give true or false (or on or off), not \"{trimmed}\""
            )),
        },
        Value::Number(number) if number.is_f64() => trimmed
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .ok_or_else(|| format!("is a number, and \"{trimmed}\" is not one")),
        Value::Number(_) => trimmed
            .parse::<i64>()
            .map(|whole| json!(whole))
            .map_err(|_| format!("is a whole number, and \"{trimmed}\" is not one")),
        Value::String(_) => Ok(json!(text)),
        Value::Array(published) => {
            if published.iter().any(|item| !item.is_string()) {
                return Err("is a list that the CLI can't set (its items are not text)".into());
            }
            let ids: Vec<Value> = text
                .split(',')
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(|id| Value::String(id.to_string()))
                .collect();
            Ok(Value::Array(ids))
        }
        Value::Null => {
            Err("has no value now, so there is no type to check a new value against".into())
        }
        Value::Object(_) => Err("is a group of values, not one value the CLI can set".into()),
    }
}

/// Equal as JSON values; numbers compare by value, so `3` and `3.0` match.
pub fn same_value(a: &Value, b: &Value) -> bool {
    if a.is_number() && b.is_number() {
        a.as_f64() == b.as_f64()
    } else {
        a == b
    }
}

/// Keys that contain or are contained in `wanted`, or are within three edits of it; closest
/// first, at most five.
pub fn close_matches<'a>(wanted: &str, keys: impl Iterator<Item = &'a String>) -> Vec<String> {
    let wanted = wanted.to_lowercase();
    let mut scored: Vec<(usize, String)> = keys
        .filter_map(|key| {
            let lower = key.to_lowercase();
            let related = lower.contains(wanted.as_str()) || wanted.contains(lower.as_str());
            let score = edit_distance(&wanted, &lower);
            (related || score <= 3).then(|| (score, key.clone()))
        })
        .collect();
    scored.sort_by_key(|(score, key)| (*score, key.clone()));
    scored.into_iter().take(5).map(|(_, key)| key).collect()
}

/// Edit distance between two strings (ASCII case ignored), one row at a time.
pub fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            let cost = usize::from(!ca.eq_ignore_ascii_case(cb));
            row[j + 1] = (above + 1).min(row[j] + 1).min(diagonal + cost);
            diagonal = above;
        }
    }
    row[b.len()]
}

// ------------------------------------------------------------------ command files

/// The value a command file carries.
#[derive(Clone, Debug, PartialEq)]
pub enum CommandArg {
    Null,
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<String>),
}

/// One command file: `{"command":..,"key":..,"provider":..,"value":..}`.
#[derive(Clone, Debug, PartialEq)]
pub struct HubCommand {
    pub name: String,
    pub key: Option<String>,
    pub provider: Option<String>,
    pub value: CommandArg,
}

/// The bounds [`parse_hub_command`] enforces on a command file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandLimits {
    /// Largest file, in bytes.
    pub max_bytes: usize,
    /// Most members in one object or elements in one array, at any depth.
    pub max_elements: usize,
    /// Deepest container nesting (the root is depth 0).
    pub max_depth: usize,
    /// Most items in a text list value.
    pub max_list_items: usize,
    /// Longest text item in a list value, in bytes.
    pub max_item_bytes: usize,
}

pub(crate) fn within_bounds(value: &Value, depth: usize, limits: &CommandLimits) -> bool {
    depth <= limits.max_depth
        && match value {
            Value::Array(items) => {
                items.len() <= limits.max_elements
                    && items
                        .iter()
                        .all(|item| within_bounds(item, depth + 1, limits))
            }
            Value::Object(members) => {
                members.len() <= limits.max_elements
                    && members
                        .values()
                        .all(|member| within_bounds(member, depth + 1, limits))
            }
            _ => true,
        }
}

/// A list of short ids with repeats dropped; `None` when an item is not text, is too long, or the
/// list is longer than `limits.max_list_items`.
fn command_text_list(items: &[Value], limits: &CommandLimits) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let text = item.as_str()?;
        if text.len() > limits.max_item_bytes || out.len() >= limits.max_list_items {
            return None;
        }
        if !out.iter().any(|seen| seen == text) {
            out.push(text.to_string());
        }
    }
    Some(out)
}

/// Parses one command file (a byte order mark is tolerated); `None` when it is oversized, repeats
/// a key anywhere, exceeds the nesting or element bounds, or is not an object with a `command`
/// text. A `value` of another shape reads as [`CommandArg::Null`].
pub fn parse_hub_command(bytes: &[u8], limits: &CommandLimits) -> Option<HubCommand> {
    if bytes.len() > limits.max_bytes || has_duplicate_keys(bytes) {
        return None;
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let root: Value = serde_json::from_slice(bytes).ok()?;
    if !within_bounds(&root, 0, limits) {
        return None;
    }
    let Value::Object(members) = root else {
        return None;
    };
    let text = |name: &str| {
        members
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let value = match members.get("value") {
        Some(Value::Bool(value)) => CommandArg::Bool(*value),
        Some(Value::Number(number)) => number.as_f64().map_or(CommandArg::Null, CommandArg::Number),
        Some(Value::String(text)) => CommandArg::Text(text.clone()),
        Some(Value::Array(items)) => {
            command_text_list(items, limits).map_or(CommandArg::Null, CommandArg::List)
        }
        _ => CommandArg::Null,
    };
    Some(HubCommand {
        name: text("command")?,
        key: text("key"),
        provider: text("provider"),
        value,
    })
}

/// Whether any object in the JSON document repeats a key, at any depth. Text that is not JSON is
/// not this check's concern (a reader refuses it); a byte order mark is tolerated.
pub fn has_duplicate_keys(bytes: &[u8]) -> bool {
    use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
    struct Scan(bool);
    impl<'de> Deserialize<'de> for Scan {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct Any;
            impl<'de> Visitor<'de> for Any {
                type Value = Scan;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("JSON")
                }
                fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Scan, A::Error> {
                    let mut seen = std::collections::BTreeSet::new();
                    let mut repeated = false;
                    while let Some(key) = map.next_key::<String>()? {
                        repeated |= !seen.insert(key);
                        repeated |= map.next_value::<Scan>()?.0;
                    }
                    Ok(Scan(repeated))
                }
                fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Scan, A::Error> {
                    let mut repeated = false;
                    while let Some(item) = seq.next_element::<Scan>()? {
                        repeated |= item.0;
                    }
                    Ok(Scan(repeated))
                }
                fn visit_bool<E>(self, _: bool) -> Result<Scan, E> {
                    Ok(Scan(false))
                }
                fn visit_i64<E>(self, _: i64) -> Result<Scan, E> {
                    Ok(Scan(false))
                }
                fn visit_u64<E>(self, _: u64) -> Result<Scan, E> {
                    Ok(Scan(false))
                }
                fn visit_f64<E>(self, _: f64) -> Result<Scan, E> {
                    Ok(Scan(false))
                }
                fn visit_str<E>(self, _: &str) -> Result<Scan, E> {
                    Ok(Scan(false))
                }
                fn visit_unit<E>(self) -> Result<Scan, E> {
                    Ok(Scan(false))
                }
            }
            deserializer.deserialize_any(Any)
        }
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    serde_json::from_slice::<Scan>(bytes).is_ok_and(|scan| scan.0)
}

// ------------------------------------------------------------------ in-memory command queue

/// Which way a setting is safer, for the confirmation an owner shows before another program's
/// change to it.
pub enum Safer {
    Off,
    On,
    /// These values, safest first.
    First(&'static [&'static str]),
}

impl Safer {
    fn order(&self) -> Value {
        match self {
            Safer::Off => json!([false, true]),
            Safer::On => json!([true, false]),
            Safer::First(values) => json!(values),
        }
    }
}

/// What the host names for its [`CommandQueue`].
pub struct QueueHost {
    /// The product, in the sentences a person reads.
    pub app: &'static str,
    /// The owner that takes the commands, in the same sentences.
    pub surface: &'static str,
    pub submit: &'static str,
    pub take: &'static str,
    pub done: &'static str,
    /// The caller that takes and answers.
    pub taker: &'static str,
    /// The caller that may submit any command.
    pub trusted: &'static str,
    /// The caller that may submit only `cli_commands`, with a guard on `tighten_only` settings.
    pub cli: &'static str,
    pub cli_commands: &'static [&'static str],
    /// What a waiting submit names itself as ([`rightkit_wait::named`]).
    pub awaiting: &'static str,
    /// `(key, label, safer)` of the settings whose change needs the person's confirmation.
    pub tighten_only: &'static [(&'static str, &'static str, Safer)],
    pub is_protected: fn(&str) -> bool,
    pub is_owner_command: fn(&Value) -> bool,
    /// The names [`wake_owner`] signals.
    pub windows_event: &'static str,
    pub mac_notification: &'static str,
}

/// Why the queue refused.
#[derive(Debug)]
pub struct QueueRefusal {
    pub code: &'static str,
    pub message: String,
}

fn queue_refusal(code: &'static str, message: impl Into<String>) -> QueueRefusal {
    QueueRefusal {
        code,
        message: message.into(),
    }
}

const MAX_QUEUED: usize = 64;
const MAX_COMMAND_BYTES: usize = 256 * 1024;
const MAX_SHOWN_CHARS: usize = 300;
const MAX_LIST_CHARS: usize = 4000;
const MAX_WAIT: Duration = Duration::from_secs(120);
const UNTAKEN_FOR: Duration = Duration::from_secs(30);
const ANSWER_EVERY: Duration = Duration::from_millis(40);

enum Stage {
    Waiting,
    Taken,
    Answered(Value),
}

struct Entry {
    id: u64,
    command: Value,
    guard: Value,
    awaited: bool,
    until: Option<Instant>,
    stage: Stage,
}

type Deliver = fn(&Value) -> Result<(), String>;

/// Commands handed between processes through one resident process, held in memory: waiting, taken
/// by the owner, then answered. An untaken command expires; the queue is bounded.
pub struct CommandQueue {
    host: QueueHost,
    entries: Mutex<Vec<Entry>>,
    next: AtomicU64,
    deliver: OnceLock<Deliver>,
}

impl CommandQueue {
    pub const fn new(host: QueueHost) -> Self {
        Self {
            host,
            entries: Mutex::new(Vec::new()),
            next: AtomicU64::new(1),
            deliver: OnceLock::new(),
        }
    }

    fn entries(&self) -> MutexGuard<'_, Vec<Entry>> {
        let mut queue = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        queue.retain(|entry| {
            !matches!(entry.stage, Stage::Waiting) || entry.until.is_none_or(|until| now < until)
        });
        queue
    }

    /// Sends what this process itself enqueues somewhere else (to the process that holds the
    /// queue). Only the first call takes; a later one gets its function back.
    pub fn deliver_with(&self, deliver: Deliver) -> Result<(), Deliver> {
        self.deliver.set(deliver)
    }

    /// The resident process's own command: no caller rules, no expiry, no answer awaited.
    pub fn enqueue(&self, command: Value) -> Result<(), String> {
        match self.deliver.get() {
            Some(deliver) => deliver(&command),
            None => self
                .push(command, Value::Null, false, None)
                .map(|_| ())
                .map_err(|refusal| refusal.message),
        }
    }

    fn push(
        &self,
        command: Value,
        guard: Value,
        awaited: bool,
        until: Option<Instant>,
    ) -> Result<u64, QueueRefusal> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        {
            let mut queue = self.entries();
            if queue.len() >= MAX_QUEUED {
                return Err(queue_refusal(
                    "notch_busy",
                    format!(
                        "the {} {} has too many commands waiting; try again shortly",
                        self.host.app, self.host.surface
                    ),
                ));
            }
            queue.push(Entry {
                id,
                command,
                guard,
                awaited,
                until,
                stage: Stage::Waiting,
            });
        }
        wake_owner(self.host.windows_event, self.host.mac_notification);
        Ok(id)
    }

    /// One queue method called by `caller`: submit, take or done.
    pub fn call(&self, caller: &str, method: &str, params: &Value) -> Result<Value, QueueRefusal> {
        let taker = caller == self.host.taker;
        if method == self.host.submit {
            self.submit(caller, params)
        } else if method == self.host.take && taker {
            Ok(self.take())
        } else if method == self.host.done && taker {
            self.done(params)
        } else {
            Err(queue_refusal(
                "request_not_allowed",
                format!(
                    "{method} is served only to the {} {}",
                    self.host.app, self.host.surface
                ),
            ))
        }
    }

    fn submit(&self, caller: &str, params: &Value) -> Result<Value, QueueRefusal> {
        let surface = self.host.surface;
        let command = &params["command"];
        let Some(name) = command["command"].as_str() else {
            return Err(queue_refusal(
                "invalid_command",
                format!("a {surface} command needs its name in \"command\""),
            ));
        };
        if command.to_string().len() > MAX_COMMAND_BYTES {
            return Err(queue_refusal(
                "invalid_command",
                format!("the {surface} command is too large"),
            ));
        }
        let key = command["key"].as_str().filter(|_| name == "set");
        if (self.host.is_owner_command)(command) || key.is_some_and(self.host.is_protected) {
            return Err(queue_refusal(
                "owner_channel_required",
                format!(
                    "only the owner can do that, in {}'s own window",
                    self.host.app
                ),
            ));
        }
        let guard = if caller == self.host.trusted {
            Value::Null
        } else if caller == self.host.cli && self.host.cli_commands.contains(&name) {
            match key {
                Some(key) => self.guard_for(key, &command["value"])?,
                None => Value::Null,
            }
        } else {
            return Err(queue_refusal(
                "request_not_allowed",
                format!("{name} is not open to this program"),
            ));
        };
        let wait = Duration::from_millis(params["waitMs"].as_u64().unwrap_or(0)).min(MAX_WAIT);
        let now = Instant::now();
        if wait.is_zero() {
            let id = self.push(command.clone(), guard, false, Some(now + UNTAKEN_FOR))?;
            return Ok(json!({ "id": id, "taken": null, "result": null }));
        }
        let deadline = now + wait;
        let id = self.push(command.clone(), guard, true, Some(deadline))?;
        let result =
            rightkit_wait::named(self.host.awaiting)
                .poll_until(deadline, ANSWER_EVERY, || self.answer(id));
        let taken = result.is_some() || self.forget(id);
        Ok(json!({ "id": id, "taken": taken, "result": result }))
    }

    fn guard_for(&self, key: &str, value: &Value) -> Result<Value, QueueRefusal> {
        let Some((_, label, safer)) = self
            .host
            .tighten_only
            .iter()
            .find(|(name, _, _)| *name == key)
        else {
            return Ok(Value::Null);
        };
        let words = value.as_str().into_iter().chain(
            value
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        );
        let mut shown = 0;
        for word in words {
            let length = word.chars().count();
            shown += length;
            if length > MAX_SHOWN_CHARS
                || shown > MAX_LIST_CHARS
                || word.chars().any(is_hidden_char)
            {
                let app = self.host.app;
                return Err(queue_refusal(
                    "value_not_showable",
                    format!(
                        "the new value is too long or has hidden characters, so {app} cannot show it for you to confirm; change it in {app}'s own settings"
                    ),
                ));
            }
        }
        Ok(json!({ "label": label, "order": safer.order() }))
    }

    fn answer(&self, id: u64) -> Option<Value> {
        let mut queue = self.entries();
        let at = queue
            .iter()
            .position(|entry| entry.id == id && matches!(entry.stage, Stage::Answered(_)))?;
        match queue.remove(at).stage {
            Stage::Answered(result) => Some(result),
            Stage::Waiting | Stage::Taken => None,
        }
    }

    fn forget(&self, id: u64) -> bool {
        let mut queue = self.entries();
        let Some(at) = queue.iter().position(|entry| entry.id == id) else {
            return false;
        };
        !matches!(queue.remove(at).stage, Stage::Waiting)
    }

    fn take(&self) -> Value {
        let mut queue = self.entries();
        let mut commands = Vec::new();
        for entry in queue.iter_mut() {
            if matches!(entry.stage, Stage::Waiting) {
                entry.stage = Stage::Taken;
                commands.push(json!({
                    "id": entry.id,
                    "command": entry.command,
                    "guard": entry.guard,
                }));
            }
        }
        queue.retain(|entry| entry.awaited);
        json!({ "commands": commands })
    }

    fn done(&self, params: &Value) -> Result<Value, QueueRefusal> {
        let (Some(id), true) = (params["id"].as_u64(), params["result"].is_object()) else {
            return Err(queue_refusal(
                "bad_request",
                format!("{} needs an id and a result", self.host.done),
            ));
        };
        let mut queue = self.entries();
        let waiting = queue
            .iter_mut()
            .find(|entry| entry.id == id && matches!(entry.stage, Stage::Taken));
        let kept = waiting.is_some();
        if let Some(entry) = waiting {
            entry.stage = Stage::Answered(params["result"].clone());
        }
        Ok(json!({ "ok": kept }))
    }
}

/// A control or invisible character, which would let a shown value differ from the stored one.
pub fn is_hidden_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00ad}'
                | '\u{034f}'
                | '\u{061c}'
                | '\u{115f}'..='\u{1160}'
                | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{3164}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{ffa0}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{e0000}'..='\u{e0fff}'
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_takes_commands_in_order_and_answers_them() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let folder = CommandFolder::new(dir);
        for name in ["2.json", "1.json", "ignored.tmp"] {
            std::fs::write(dir.join(name), b"{}").expect("write");
        }
        let pending = folder.pending(8);
        let stems: Vec<&str> = pending.iter().map(|c| c.stem.as_str()).collect();
        assert_eq!(stems, ["1", "2"]);
        assert_eq!(folder.pending(1).len(), 1);
        let answer = serde_json::json!({ "status": "applied" });
        assert!(folder.answer("1", &answer, Duration::from_secs(60), |_| {}));
        assert!(dir.join("results").join("1.json").is_file());
    }

    #[test]
    fn only_regular_files_take_a_commands_place() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        std::fs::create_dir(dir.join("0.json")).unwrap();
        std::fs::write(dir.join("2.json"), b"{}").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/dev/zero", dir.join("1.json")).unwrap();
        let pending = CommandFolder::new(dir).pending(1);
        let stems: Vec<&str> = pending.iter().map(|c| c.stem.as_str()).collect();
        assert_eq!(stems, ["2"]);
    }

    #[test]
    fn only_a_recent_digit_stamp_is_fresh() {
        let minute = Duration::from_secs(60);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        assert!(is_command_stamp(&now.to_string()));
        assert!(!is_command_stamp("12a"));
        assert!(!is_command_stamp(&"1".repeat(33)));
        assert!(command_stamp_is_fresh(&now.to_string(), minute));
        assert!(!command_stamp_is_fresh("1", minute));
    }

    #[test]
    fn a_command_that_repeats_a_field_is_refused() {
        let limits = CommandLimits {
            max_bytes: 1024,
            max_elements: 8,
            max_depth: 4,
            max_list_items: 4,
            max_item_bytes: 64,
        };
        let parse = |text: &str| parse_hub_command(text.as_bytes(), &limits);
        assert!(parse(r#"{"command":"set","key":"a","value":1}"#).is_some());
        assert!(parse(r#"{"command":"set","command":"quit"}"#).is_none());
        assert!(parse(r#"{"command":"set","key":"a","key":"b"}"#).is_none());
        assert!(parse(r#"{"command":"set","value":{"x":1,"x":2}}"#).is_none());
        assert!(parse(r#"{"command":"set","comm\u0061nd":"quit"}"#).is_none());
    }
}
