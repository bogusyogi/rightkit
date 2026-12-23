//! Membrane memories as one sync family: which memories travel, what stays on this computer (secrets,
//! repository text), how a received one is pushed, and the book that keeps both sides idempotent.
use crate::adapter::{Row, Rows};
use crate::families::item_id;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

fn millis_of(iso: &str) -> i64 {
    rightkit_time::DateTime::parse_rfc3339(iso)
        .map_or(0, |when| when.unix_seconds().saturating_mul(1000))
}

/// What the host lends the memory rows: where its state is, how to find Membrane, its secret
/// detector and its log.
#[derive(Clone)]
pub struct MemoryHost {
    /// The folder that holds `sync-memory.json` (the book) and `sync/tmp`.
    pub state_dir: PathBuf,
    /// The Membrane executable, when it is installed.
    pub binary: fn() -> Option<PathBuf>,
    /// Names the secret found in a text. A memory that carries one does not travel.
    pub secret: fn(&str) -> Option<&'static str>,
    pub warn: fn(&str, Value),
}

pub struct MemoryRows(MemoryHost);

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

const SYNCED_NAME: &str = "sync-";
const NAME_HEX: usize = 24;
const REFUSAL_TRIES: u8 = 3;
const REPOSITORY_LINE_CHARS: usize = 40;
const REPOSITORY_LINES: usize = 3;

fn temp_path(host: &MemoryHost) -> Result<PathBuf, String> {
    let dir = host.state_dir.join("sync").join("tmp");
    rightkit_fs::ensure_private_dir(&dir).map_err(|e| e.to_string())?;
    Ok(dir.join(format!(
        "m-{}-{}.jsonl",
        rightkit_time::unix_millis_now(),
        TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
    )))
}

fn membrane(host: &MemoryHost, args: &[&str], stdin: &[u8]) -> Result<Vec<u8>, (i32, String)> {
    let binary = (host.binary)().ok_or((1, "Membrane is not installed".to_string()))?;
    let options = rightkit_child_process::RunOptions::new(std::time::Duration::from_secs(60))
        .stdout_cap(64 * 1024 * 1024)
        .stderr_cap(64 * 1024);
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    let done = rightkit_child_process::run_with_stdin(binary, args, stdin, &options)
        .map_err(|e| (1, format!("Membrane could not be started: {e}")))?;
    if done.timed_out {
        return Err((1, "Membrane did not answer in time".into()));
    }
    if !done.status.success() {
        return Err((
            done.status.code().unwrap_or(1),
            "Membrane refused the request".into(),
        ));
    }
    Ok(done.stdout.bytes.to_vec())
}

fn memory_lines(host: &MemoryHost) -> Result<Vec<Value>, String> {
    let path = temp_path(host)?;
    let shown = path.to_string_lossy().into_owned();
    let result = membrane(host, &["memory", "export-neutral", &shown], &[]);
    let text = std::fs::read_to_string(&path);
    if let Err(error) = std::fs::remove_file(&path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            (host.warn)(
                "memory_export_temp",
                json!({ "message": error.to_string() }),
            );
        }
    }
    result.map_err(|(_, message)| message)?;
    let text = text.map_err(|e| e.to_string())?;
    parsed(&text)
}

/// One line that cannot be read fails the export: its memory would count as deleted.
fn parsed(text: &str) -> Result<Vec<Value>, String> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str(line)
                .map_err(|_| "Membrane exported a line that is not JSON".to_string())
        })
        .collect()
}

fn live(lines: &[Value]) -> HashSet<&str> {
    lines
        .iter()
        .filter(|line| line["content"].is_string())
        .filter_map(|line| line["id"].as_str())
        .collect()
}

/// Drops the book's copies of received rows when Membrane lost its memories. A copy that Membrane had
/// refused would otherwise still be listed, and the lost ones beside it would count as deleted.
fn forget_when_lost(book: &mut Book, lines: &[Value]) {
    if lost(book, lines) {
        book.received.clear();
    }
}

/// Whether the book knows memories and Membrane has none of them any more.
fn lost(book: &Book, lines: &[Value]) -> bool {
    let live = live(lines);
    let mut known = book
        .published
        .keys()
        .chain(book.received.values().filter_map(|r| r.memory.as_ref()))
        .peekable();
    known.peek().is_some() && !known.any(|memory| live.contains(memory.as_str()))
}

fn travels(line: &Value) -> bool {
    matches!(
        line["provenance"]["producer"].as_str(),
        Some("push:owner" | "push:outside" | "manual")
    )
}

fn memory_item_id(line: &Value) -> Option<String> {
    Some(item_id(&[
        "memory",
        line["id"].as_str()?,
        line["created"].as_str().unwrap_or(""),
        line["content"].as_str()?,
    ]))
}

fn texts<'a>(list: &'a Value) -> impl Iterator<Item = &'a Value> {
    list.as_array().into_iter().flatten()
}

fn folder_of_scope(scope: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    let (root, rest) = {
        let (drive, rest) = scope.split_once("--")?;
        (PathBuf::from(format!("{drive}:\\")), rest)
    };
    #[cfg(not(windows))]
    let (root, rest) = (PathBuf::from("/"), scope);
    folder_below(&root, rest)
}

fn folder_below(dir: &Path, rest: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let name = entry.file_name().to_str()?.replace(':', "-");
        rest.get(..name.len())
            .filter(|head| head.eq_ignore_ascii_case(&name))?;
        let path = entry.path();
        if !path.is_dir() {
            return None;
        }
        match &rest[name.len()..] {
            "" => Some(path),
            tail => folder_below(&path, tail.strip_prefix('-')?),
        }
    })
}

fn repository_lines(scope: &str, bodies: &[&str]) -> Option<&'static str> {
    let lines: BTreeSet<&str> = bodies
        .iter()
        .flat_map(|body| body.lines())
        .map(str::trim)
        .filter(|text| text.chars().count() >= REPOSITORY_LINE_CHARS)
        .collect();
    if lines.len() < REPOSITORY_LINES {
        return None;
    }
    let folder = folder_of_scope(scope)?;
    if !folder.ancestors().any(|dir| dir.join(".git").exists()) {
        return None;
    }
    let mut args: Vec<String> = vec!["-C".into(), folder.to_string_lossy().into_owned()];
    args.extend(
        [
            "grep",
            "-h",
            "-o",
            "-I",
            "-F",
            "--no-line-number",
            "--no-column",
            "--no-color",
            "-f",
            "-",
        ]
        .map(str::to_owned),
    );
    let patterns = lines.into_iter().collect::<Vec<_>>().join("\n");
    let options = rightkit_child_process::RunOptions::new(std::time::Duration::from_secs(20))
        .stdout_cap(1024 * 1024)
        .stderr_cap(64 * 1024);
    let found =
        rightkit_child_process::run_with_stdin("git", args, patterns.as_bytes(), &options).ok();
    match found {
        Some(done) if !done.timed_out && matches!(done.status.code(), Some(0 | 1)) => {
            let matched: BTreeSet<&[u8]> = done
                .stdout
                .bytes
                .split(|byte| *byte == b'\n')
                .filter(|text| !text.is_empty())
                .collect();
            (matched.len() >= REPOSITORY_LINES).then_some("repository_text")
        }
        _ => Some("repository_unchecked"),
    }
}

fn kept_back(host: &MemoryHost, line: &Value) -> Option<&'static str> {
    let bodies: Vec<&str> = line["content"]
        .as_str()
        .into_iter()
        .chain(
            texts(&line["provenance"]["agent_sources"])
                .filter_map(|source| source["raw_body"].as_str()),
        )
        .collect();
    let secret = bodies
        .iter()
        .find_map(|body| (host.secret)(body))
        .or_else(|| {
            texts(&line["keywords"])
                .filter_map(Value::as_str)
                .find_map(|keyword| {
                    (host.secret)(keyword).or_else(|| (host.secret)(&keyword.to_uppercase()))
                })
        });
    secret.or_else(|| {
        bodies
            .iter()
            .flat_map(|body| body.lines())
            .any(|text| {
                text.starts_with("diff --git ")
                    || (text.starts_with("@@ -") && text[4..].contains(" @@"))
            })
            .then_some("repository_text")
            .or_else(|| repository_lines(line["scope"].as_str()?, &bodies))
    })
}

#[derive(Default, Serialize, Deserialize)]
struct Book {
    received: BTreeMap<String, Received>,
    withheld: BTreeMap<String, String>,
    published: BTreeMap<String, Published>,
}

#[derive(Serialize, Deserialize)]
struct Published {
    row: String,
    created_ms: i64,
    updated_ms: i64,
    body: String,
    #[serde(default)]
    confirmed: bool,
}

#[derive(Serialize, Deserialize)]
struct Folded {
    memory: String,
    request: String,
}

#[derive(Serialize, Deserialize)]
struct Received {
    memory: Option<String>,
    #[serde(default)]
    folded: Option<Folded>,
    copy: bool,
    refusals: u8,
    created_ms: i64,
    updated_ms: i64,
    body: String,
}

static BOOK: Mutex<()> = Mutex::new(());

fn hold_book() -> MutexGuard<'static, ()> {
    BOOK.lock().unwrap_or_else(|e| e.into_inner())
}

fn book_path(host: &MemoryHost) -> PathBuf {
    host.state_dir.join("sync-memory.json")
}

fn load_book(host: &MemoryHost) -> Result<Book, String> {
    match std::fs::read(book_path(host)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Book::default()),
        Err(e) => Err(e.to_string()),
    }
}

fn save_book(host: &MemoryHost, book: &Book) -> Result<(), String> {
    let bytes = serde_json::to_vec(book).map_err(|e| e.to_string())?;
    rightkit_fs::atomic_write_private(&book_path(host), &bytes).map_err(|e| e.to_string())
}

fn answered(out: &[u8], key: &str) -> Option<String> {
    String::from_utf8_lossy(out)
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line.trim()).ok())
        .find_map(|doc| doc[key].as_str().map(str::to_owned))
}

fn push_received(
    host: &MemoryHost,
    id: &str,
    line: &Value,
    key_file: &mut Option<String>,
) -> Result<(Option<String>, bool, Option<Folded>), String> {
    let (Some(content), Some(scope)) = (line["content"].as_str(), line["scope"].as_str()) else {
        return Ok((None, false, None));
    };
    let name = format!("{SYNCED_NAME}{}", &id[..NAME_HEX.min(id.len())]);
    let tier = line["tier"].as_str().unwrap_or("semantic").to_lowercase();
    let mut args: Vec<String> = [
        "memory", "push", "--stdin", "--json", "--scope", scope, "--name", &name, "--tier", &tier,
    ]
    .iter()
    .map(|a| (*a).to_owned())
    .collect();
    for keyword in texts(&line["keywords"]).filter_map(Value::as_str) {
        args.push("--keyword".into());
        args.push(keyword.to_owned());
    }
    if line["provenance"]["producer"].as_str() == Some("push:owner") {
        if key_file.is_none() {
            *key_file = Some(owner_key_file(host)?);
        }
        if let Some(path) = key_file {
            args.push("--owner-key-file".into());
            args.push(path.clone());
        }
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    match membrane(host, &refs, content.as_bytes()) {
        Ok(out) => {
            let stored = answered(&out, "id")
                .ok_or_else(|| "Membrane named no stored memory".to_string())?;
            let same_text = answered(&out, "status").as_deref() == Some("stored")
                || memory_lines(host)?.iter().any(|kept| {
                    kept["id"].as_str() == Some(stored.as_str())
                        && kept["content"].as_str() == Some(content)
                });
            if same_text {
                return Ok((Some(stored), false, None));
            }
            let folded = answered(&out, "requestId").map(|request| Folded {
                memory: stored,
                request,
            });
            Ok((None, false, folded))
        }
        Err((2, _)) => Ok((None, true, None)),
        Err((_, message)) => Err(message),
    }
}

fn take_in(
    host: &MemoryHost,
    book: &mut Book,
    rows: &[Row],
    lines: &[Value],
) -> Result<(), String> {
    let existing: HashSet<&str> = lines
        .iter()
        .filter_map(|line| line["id"].as_str())
        .collect();
    let own: HashSet<String> = lines.iter().filter_map(memory_item_id).collect();
    let mut key_file: Option<String> = None;
    for row in rows {
        if own.contains(&row.id) {
            continue;
        }
        let line = serde_json::from_slice::<Value>(&row.body).unwrap_or(Value::Null);
        let (memory, refused, folded) = push_received(host, &row.id, &line, &mut key_file)?;
        if memory.is_none() {
            (host.warn)("sync.memory_refused", json!({ "row": row.id }));
        }
        let copy = memory.as_deref().is_some_and(|stored| {
            !existing.contains(stored)
                || book
                    .received
                    .get(&row.id)
                    .is_some_and(|before| before.copy && before.memory.as_deref() == Some(stored))
        });
        let refusals = if refused {
            book.received
                .get(&row.id)
                .map_or(0, |before| before.refusals)
                .saturating_add(1)
        } else {
            0
        };
        book.received.insert(
            row.id.clone(),
            Received {
                memory,
                folded,
                copy,
                refusals,
                created_ms: row.created_ms,
                updated_ms: row.updated_ms,
                body: String::from_utf8_lossy(&row.body).into_owned(),
            },
        );
        save_book(host, book)?;
    }
    Ok(())
}

impl MemoryRows {
    pub fn new(host: MemoryHost) -> MemoryRows {
        MemoryRows(host)
    }

    /// Marks what was published as confirmed. Call after a pass that synced.
    pub fn confirmed(&self) -> Result<(), String> {
        let _held = hold_book();
        let mut book = load_book(&self.0)?;
        if book.published.values().all(|sent| sent.confirmed) {
            return Ok(());
        }
        for sent in book.published.values_mut() {
            sent.confirmed = true;
        }
        save_book(&self.0, &book)
    }

    /// How many memories were kept from travelling, and how many received ones were refused.
    pub fn held_back(&self) -> Value {
        match load_book(&self.0) {
            Ok(book) => json!({
                "withheld": book.withheld.len(),
                "refused": book.received.values().filter(|r| r.memory.is_none()).count(),
            }),
            Err(_) => Value::Null,
        }
    }
}

impl Rows for MemoryRows {
    fn schema(&self) -> u32 {
        1
    }

    fn all(&self) -> Result<Vec<Row>, String> {
        let _held = hold_book();
        let mut lines = memory_lines(&self.0)?;
        let mut book = load_book(&self.0)?;
        forget_when_lost(&mut book, &lines);
        let retry: Vec<Row> = book
            .received
            .iter()
            .filter(|(_, received)| (1..REFUSAL_TRIES).contains(&received.refusals))
            .map(|(id, received)| Row {
                id: id.clone(),
                created_ms: received.created_ms,
                updated_ms: received.updated_ms,
                body: received.body.clone().into_bytes(),
            })
            .collect();
        if !retry.is_empty() {
            take_in(&self.0, &mut book, &retry, &lines)?;
            lines = memory_lines(&self.0)?;
        }
        let live = live(&lines);
        book.received.retain(|_, received| {
            received
                .memory
                .as_deref()
                .is_none_or(|memory| live.contains(memory))
        });
        let copies: HashSet<&str> = book
            .received
            .values()
            .filter(|received| received.copy)
            .filter_map(|received| received.memory.as_deref())
            .collect();
        let mut rows = BTreeMap::new();
        let mut withheld = BTreeMap::new();
        let mut published = BTreeMap::new();
        for line in &lines {
            let (Some(memory), Some(id)) = (line["id"].as_str(), memory_item_id(line)) else {
                continue;
            };
            if copies.contains(memory) || !travels(line) {
                continue;
            }
            if let Some(reason) = kept_back(&self.0, line) {
                if !book.withheld.contains_key(memory) {
                    (self.0.warn)(
                        "sync.memory_withheld",
                        json!({ "memory": memory, "reason": reason }),
                    );
                }
                withheld.insert(memory.to_owned(), reason.to_owned());
                if let Some(sent) = book
                    .published
                    .remove(memory)
                    .filter(|sent| sent.row == id && sent.confirmed)
                {
                    rows.insert(
                        id.clone(),
                        Row {
                            id,
                            created_ms: sent.created_ms,
                            updated_ms: sent.updated_ms,
                            body: sent.body.clone().into_bytes(),
                        },
                    );
                    published.insert(memory.to_owned(), sent);
                }
                continue;
            }
            let created = millis_of(line["created"].as_str().unwrap_or(""));
            let updated = line["updated"]
                .as_str()
                .map_or(created, millis_of)
                .max(created);
            let body = line.to_string();
            let confirmed = book
                .published
                .get(memory)
                .is_some_and(|sent| sent.row == id && sent.confirmed);
            published.insert(
                memory.to_owned(),
                Published {
                    row: id.clone(),
                    created_ms: created,
                    updated_ms: updated,
                    body: body.clone(),
                    confirmed,
                },
            );
            rows.insert(
                id.clone(),
                Row {
                    id,
                    created_ms: created,
                    updated_ms: updated,
                    body: body.into_bytes(),
                },
            );
        }
        for (id, received) in &book.received {
            rows.entry(id.clone()).or_insert_with(|| Row {
                id: id.clone(),
                created_ms: received.created_ms,
                updated_ms: received.updated_ms,
                body: received.body.clone().into_bytes(),
            });
        }
        book.withheld = withheld;
        book.published = published;
        save_book(&self.0, &book)?;
        Ok(rows.into_values().collect())
    }

    fn put(&self, rows: &[Row]) -> Result<(), String> {
        let _held = hold_book();
        let mut book = load_book(&self.0)?;
        let lines = memory_lines(&self.0)?;
        forget_when_lost(&mut book, &lines);
        take_in(&self.0, &mut book, rows, &lines)
    }

    fn remove(&self, id: &str) -> Result<(), String> {
        let _held = hold_book();
        let mut book = load_book(&self.0)?;
        let target = match book.received.get(id) {
            Some(received) => received.memory.clone(),
            None => memory_lines(&self.0)?
                .iter()
                .find(|line| memory_item_id(line).as_deref() == Some(id))
                .and_then(|line| line["id"].as_str())
                .filter(|memory| {
                    !book.withheld.contains_key(*memory)
                        || book
                            .published
                            .get(*memory)
                            .is_some_and(|sent| sent.row == id)
                })
                .map(str::to_owned),
        };
        if let Some(memory) = target {
            match membrane(&self.0, &["memory", "delete", "--erase", &memory], &[]) {
                Ok(_) | Err((3, _)) => {}
                Err((_, message)) => return Err(message),
            }
        }
        if let Some(folded) = book.received.get(id).and_then(|r| r.folded.as_ref()) {
            let args = [
                "memory",
                "delete",
                "--erase",
                "--source",
                &folded.request,
                &folded.memory,
            ];
            match membrane(&self.0, &args, &[]) {
                Ok(_) | Err((3, _)) => {}
                Err((_, message)) => return Err(message),
            }
        }
        if book.received.remove(id).is_some() {
            save_book(&self.0, &book)?;
        }
        Ok(())
    }
}

fn owner_key_file(host: &MemoryHost) -> Result<String, String> {
    let out = membrane(host, &["memory", "provenance-key"], &[]).map_err(|(_, message)| message)?;
    answered(&out, "path").ok_or_else(|| "Membrane named no owner key file".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_that_cannot_be_read_fails_the_export() {
        assert_eq!(parsed("{\"id\":\"a\"}\n\n").map(|lines| lines.len()), Ok(1));
        assert!(parsed("{\"id\":\"a\"}\n{\"id\":").is_err());
    }

    #[test]
    fn memories_are_lost_only_when_none_that_was_known_is_left() {
        let mut book = Book::default();
        assert!(!lost(&book, &[]));
        for memory in ["a", "b"] {
            let sent = Published {
                row: memory.to_string(),
                created_ms: 1,
                updated_ms: 1,
                body: String::new(),
                confirmed: true,
            };
            book.published.insert(memory.to_string(), sent);
        }
        let held = |id: &str| json!({ "id": id, "content": "text" });
        assert!(!lost(&book, &[held("a")]));
        assert!(lost(&book, &[]));
        assert!(lost(&book, &[held("new")]));

        let refused = Received {
            memory: None,
            folded: None,
            copy: false,
            refusals: 1,
            created_ms: 1,
            updated_ms: 1,
            body: String::new(),
        };
        book.received.insert("r".to_string(), refused);
        forget_when_lost(&mut book, &[held("a")]);
        assert_eq!(book.received.len(), 1);
        forget_when_lost(&mut book, &[]);
        assert!(book.received.is_empty());
    }
}
