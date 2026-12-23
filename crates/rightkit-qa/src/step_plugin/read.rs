use super::link::Link;
use super::params::{bool_of, budget, req_str, str_list, str_of, u64_of, Params};
use super::{paths, sys, Product};
use serde_json::{json, Map, Value};
use std::fs::Metadata;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

const DEFAULT_LIST_LIMIT: u64 = 200;
const DEFAULT_TAIL_LINES: u64 = 100;
const TAIL_WINDOW: u64 = 4 * 1024 * 1024;
const SEARCH_FILE_MAX: u64 = 32 * 1024 * 1024;
const SEARCH_CHUNK: usize = 1024 * 1024;
const SEARCH_HITS_SHOWN: usize = 50;
const SEARCH_DEFAULT_S: u64 = 100;

fn mtime_ms(meta: &Metadata) -> Value {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| u64::try_from(d.as_millis()).ok())
        .map_or(Value::Null, |ms| json!(ms))
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn path_expand(product: &Product, p: &Params) -> Result<Value, String> {
    let path = product.resolve(p)?;
    Ok(json!({"path": shown(&path), "exists": path.exists()}))
}

fn file_stat(product: &Product, p: &Params) -> Result<Value, String> {
    let path = product.resolve(p)?;
    match std::fs::metadata(&path) {
        Ok(meta) => Ok(json!({
            "path": shown(&path),
            "exists": true,
            "is_dir": meta.is_dir(),
            "size": meta.len(),
            "mtime_ms": mtime_ms(&meta),
        })),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(json!({"path": shown(&path), "exists": false}))
        }
        Err(e) => Err(format!("stat {}: {e}", path.display())),
    }
}

fn dir_list(product: &Product, p: &Params) -> Result<Value, String> {
    let dir = product.resolve(p)?;
    let files_only = bool_of(p, "files_only");
    let limit = u64_of(p, "limit")?.unwrap_or(DEFAULT_LIST_LIMIT);
    let mut found: Vec<(String, PathBuf, Metadata)> = Vec::new();
    let listing = std::fs::read_dir(&dir).map_err(|e| format!("list {}: {e}", dir.display()))?;
    for entry in listing.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if files_only
            && (!meta.is_file()
                || meta.len() == 0
                || name.starts_with('.')
                || name.eq_ignore_ascii_case("desktop.ini"))
        {
            continue;
        }
        found.push((name, path, meta));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let entries: Vec<Value> = found
        .iter()
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
        .map(|(name, path, meta)| {
            json!({
                "name": name,
                "path": shown(path),
                "size": meta.len(),
                "is_dir": meta.is_dir(),
                "mtime_ms": mtime_ms(meta),
            })
        })
        .collect();
    Ok(json!({"path": shown(&dir), "count": entries.len(), "entries": entries}))
}

fn file_head(product: &Product, p: &Params) -> Result<Value, String> {
    let path = product.resolve(p)?;
    let wanted = u64_of(p, "bytes")?.unwrap_or(200);
    let file = std::fs::File::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut buf = Vec::new();
    file.take(wanted)
        .read_to_end(&mut buf)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(json!({
        "path": shown(&path),
        "bytes": buf.len(),
        "text": String::from_utf8_lossy(&buf),
    }))
}

pub fn tail_lines(path: &Path) -> Result<Vec<String>, String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let size = file
        .metadata()
        .map_err(|e| format!("stat {}: {e}", path.display()))?
        .len();
    let start = size.saturating_sub(TAIL_WINDOW);
    file.seek(SeekFrom::Start(start))
        .map_err(|e| format!("seek {}: {e}", path.display()))?;
    let mut raw = Vec::new();
    file.read_to_end(&mut raw)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    Ok(lines
        .into_iter()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect())
}

fn file_tail(product: &Product, p: &Params) -> Result<Value, String> {
    let path = product.resolve(p)?;
    let wanted = usize::try_from(u64_of(p, "lines")?.unwrap_or(DEFAULT_TAIL_LINES))
        .map_err(|_| "`lines` is too large".to_string())?;
    let fields = str_list(p, "fields")?;
    let lines = tail_lines(&path)?;
    let start = str_of(p, "after")
        .and_then(|marker| lines.iter().rposition(|line| line == marker))
        .map_or(0, |at| at + 1);
    let lines = &lines[start..];
    let from = lines.len().saturating_sub(wanted);
    let last = &lines[from..];
    let bad = last
        .iter()
        .filter(|line| {
            let Ok(Value::Object(map)) = serde_json::from_str::<Value>(line) else {
                return true;
            };
            fields.iter().any(|f| !map.contains_key(f))
        })
        .count();
    Ok(json!({
        "path": shown(&path),
        "count": last.len(),
        "bad": bad,
        "parsed_ok": !last.is_empty() && bad == 0,
        "last_line": last.last().map_or("", String::as_str),
        "text": last.join("\n"),
    }))
}

pub fn log_fields(line: &str) -> Map<String, Value> {
    if !cfg!(windows) {
        return serde_json::from_str(line).unwrap_or_default();
    }
    let mut fields = Map::new();
    for (key, value) in line.split_whitespace().filter_map(|w| w.split_once('=')) {
        fields
            .entry(key.to_string())
            .or_insert_with(|| json!(value));
    }
    fields
}

fn log_events(product: &Product, p: &Params) -> Result<Value, String> {
    let events = str_list(p, "events")?;
    if events.is_empty() {
        return Err("the step needs a non-empty `events` array".to_string());
    }
    let since = str_of(p, "since").unwrap_or("");
    let path = product.data_home()?.join(product.event_log);
    let mut last_at = String::new();
    let mut count = 0u64;
    for line in tail_lines(&path)? {
        let fields = log_fields(&line);
        let Some(at) = fields.get("ts").and_then(Value::as_str) else {
            continue;
        };
        let named = fields
            .get("event")
            .and_then(Value::as_str)
            .is_some_and(|event| events.iter().any(|e| e == event));
        if named && at > since {
            count += 1;
        }
        if at > last_at.as_str() {
            last_at = at.to_string();
        }
    }
    Ok(json!({"path": shown(&path), "last_at": last_at, "count": count}))
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn file_has(path: &Path, needle: &[u8], fold: bool) -> std::io::Result<bool> {
    let mut file = std::fs::File::open(path)?;
    let keep = needle.len().saturating_sub(1);
    let mut carry: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; SEARCH_CHUNK];
    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            return Ok(false);
        }
        let mut window = std::mem::take(&mut carry);
        window.extend_from_slice(&chunk[..read]);
        if fold {
            window.make_ascii_lowercase();
        }
        if contains(&window, needle) {
            return Ok(true);
        }
        let from = window.len().saturating_sub(keep);
        carry = window.split_off(from);
    }
}

fn text_search(product: &Product, p: &Params) -> Result<Value, String> {
    let term = req_str(p, "term")?;
    let fold = bool_of(p, "ignore_case");
    let needle: Vec<u8> = if fold {
        term.to_ascii_lowercase().into_bytes()
    } else {
        term.as_bytes().to_vec()
    };
    let roots = str_list(p, "roots")?;
    if roots.is_empty() {
        return Err("the step needs a non-empty `roots` array".to_string());
    }
    let deadline = Instant::now() + budget(p, SEARCH_DEFAULT_S);
    let name_term = if fold {
        term.to_lowercase()
    } else {
        term.to_string()
    };
    let mut stack: Vec<PathBuf> = roots
        .iter()
        .map(|r| product.root_dir(r))
        .collect::<Result<_, _>>()?;
    let (mut scanned, mut skipped_large, mut unreadable) = (0u64, 0u64, 0u64);
    let mut hits: Vec<String> = Vec::new();
    while let Some(dir) = stack.pop() {
        if Instant::now() > deadline {
            return Err(format!(
                "the search was not finished in time at {}",
                dir.display()
            ));
        }
        let Ok(listing) = std::fs::read_dir(&dir) else {
            unreadable += 1;
            continue;
        };
        for entry in listing.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                unreadable += 1;
                continue;
            };
            let name = entry.file_name().to_string_lossy().into_owned();
            let named = if fold {
                name.to_lowercase().contains(&name_term)
            } else {
                name.contains(&name_term)
            };
            if named {
                hits.push(shown(&path));
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                if meta.len() > SEARCH_FILE_MAX {
                    skipped_large += 1;
                    continue;
                }
                scanned += 1;
                match file_has(&path, &needle, fold) {
                    Ok(true) if !named => hits.push(shown(&path)),
                    Ok(_) => {}
                    Err(_) => unreadable += 1,
                }
            }
        }
    }
    Ok(json!({
        "count": hits.len(),
        "hits": hits.iter().take(SEARCH_HITS_SHOWN).collect::<Vec<_>>(),
        "files_scanned": scanned,
        "skipped_large": skipped_large,
        "unreadable": unreadable,
    }))
}

fn app_exists(product: &Product, p: &Params) -> Result<Value, String> {
    let name = req_str(p, "path")?;
    let mut places: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        places.push(
            product
                .install_dir()?
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
        );
    } else {
        places.push(PathBuf::from("/Applications"));
        places.push(paths::user_home()?.join("Applications"));
    }
    let found = places
        .iter()
        .map(|d| d.join(name))
        .find(|candidate| candidate.exists());
    Ok(json!({
        "exists": found.is_some(),
        "path": found.as_deref().map(shown),
    }))
}

fn number_of(p: &Params, key: &str) -> Result<Option<f64>, String> {
    match p.get(key).filter(|v| !v.is_null()) {
        None => Ok(None),
        Some(Value::Number(n)) => n
            .as_f64()
            .map(Some)
            .ok_or_else(|| format!("`{key}` is not a finite number")),
        Some(Value::String(text)) => text
            .trim()
            .trim_end_matches('%')
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(Some)
            .ok_or_else(|| format!("`{key}` must be a number, got `{text}`")),
        Some(_) => Err(format!("`{key}` must be a number")),
    }
}

fn first_number(text: &str) -> Option<f64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let rest = &text[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    rest[..end].trim_end_matches('.').parse().ok()
}

fn band_of(value: f64, watch: f64, critical: f64) -> &'static str {
    if value >= critical {
        "red"
    } else if value >= watch {
        "orange"
    } else {
        "green"
    }
}

fn field_matches(row: &Value, field: &str, equals: &Value) -> bool {
    match row.get(field) {
        Some(found) if found == equals => true,
        Some(Value::String(text)) => equals.as_str() == Some(text.as_str()),
        Some(found) => equals.as_str().is_some_and(|text| {
            let shown = found.to_string();
            shown == text
        }),
        None => false,
    }
}

fn counted(rows: &[Value], p: &Params) -> usize {
    match (str_of(p, "field"), p.get("equals")) {
        (Some(field), Some(equals)) => rows
            .iter()
            .filter(|row| field_matches(row, field, equals))
            .count(),
        _ => rows.len(),
    }
}

fn calc(p: &Params) -> Result<Value, String> {
    let mut out = serde_json::Map::new();
    if let Some(value) = number_of(p, "value")? {
        let minus = number_of(p, "minus")?.unwrap_or(0.0).abs();
        let plus = number_of(p, "plus")?.unwrap_or(0.0).abs();
        let slack = number_of(p, "percent")?.map_or(0.0, |pc| value.abs() * pc.abs() / 100.0);
        out.insert("value".into(), json!(value));
        out.insert("rounded".into(), json!(value.round() as i64));
        out.insert("low".into(), json!(value - minus - slack));
        out.insert("high".into(), json!(value + plus + slack));
        let watch = number_of(p, "watch")?;
        let critical = number_of(p, "critical")?;
        let scale = number_of(p, "scale")?.unwrap_or(1.0);
        if let (Some(watch), Some(critical)) = (watch, critical) {
            out.insert(
                "band".into(),
                json!(band_of(value, watch * scale, critical * scale)),
            );
        }
    }
    if let (Some(free), Some(total)) = (number_of(p, "free")?, number_of(p, "total")?) {
        if total <= 0.0 {
            return Err("`total` must be above zero".into());
        }
        let used = (total - free) / total * 100.0;
        let level = if used >= 90.0 {
            "90"
        } else if used >= 70.0 {
            "70"
        } else {
            "none"
        };
        out.insert("used_percent".into(), json!(used));
        out.insert("drive_level".into(), json!(level));
        out.insert("drive_alerts".into(), json!(u8::from(level != "none")));
    }
    match p.get("items") {
        None | Some(Value::Null) => {}
        Some(Value::Array(rows)) => {
            out.insert("count".into(), json!(counted(rows, p)));
        }
        Some(Value::Object(fields)) => {
            out.insert("count".into(), json!(fields.len()));
        }
        Some(Value::String(text)) => {
            let parsed = serde_json::from_str::<Value>(text)
                .map_err(|e| format!("`items` is not JSON: {e}"))?;
            let count = parsed
                .as_array()
                .map(|rows| counted(rows, p))
                .or_else(|| parsed.as_object().map(serde_json::Map::len))
                .ok_or("`items` must hold an array or an object")?;
            out.insert("count".into(), json!(count));
        }
        Some(_) => return Err("`items` must be an array, an object or JSON text".into()),
    }
    if let Some(text) = str_of(p, "text") {
        let number = first_number(text).ok_or_else(|| format!("no number in `{text}`"))?;
        out.insert("number".into(), json!(number));
    }
    if let Some(text) = str_of(p, "json").filter(|t| !t.trim().is_empty()) {
        let parsed =
            serde_json::from_str::<Value>(text).map_err(|e| format!("`json` is not JSON: {e}"))?;
        out.insert("parsed".into(), parsed);
    }
    if out.is_empty() {
        return Err("calc needs `value`, `free` and `total`, `items`, `text` or `json`".into());
    }
    Ok(Value::Object(out))
}

/// The `os_read` kind; an app answers its own `what` values first.
pub fn os_read(product: &Product, link: &mut Link, p: &Params) -> Result<Value, String> {
    match req_str(p, "what")? {
        "path_expand" => path_expand(product, p),
        "calc" => calc(p),
        "work_area" => sys::work_area(link, p),
        "file_stat" => file_stat(product, p),
        "dir_list" => dir_list(product, p),
        "file_head" => file_head(product, p),
        "file_tail" => file_tail(product, p),
        "log_events" => log_events(product, p),
        "text_search" => text_search(product, p),
        "app_exists" => app_exists(product, p),
        "signature" => sys::signature(product, link, p),
        "nvidia_smi" => sys::nvidia_smi(link, p),
        "token_elevated" => sys::token_elevated(link, p),
        "startup_entry" => sys::startup_entry(product, link, p),
        "clipboard_read" => sys::clipboard_read(link, p),
        "github_latest_release" => sys::github_latest_release(product, link, p),
        "macos_shortcuts_list" => sys::macos_shortcuts_list(link, p),
        "dictionary_lookup" => sys::dictionary_lookup(link, p),
        "tcc_state" => sys::tcc_state(product, link, p),
        "tcc_entries_for_removed_apps" => sys::tcc_entries_for_removed_apps(link, p),
        "helper_registration" => sys::helper_registration(product, link, p),
        other => Err(format!("os_read does not know `what = \"{other}\"`")),
    }
}
