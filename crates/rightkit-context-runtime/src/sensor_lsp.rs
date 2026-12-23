use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rightkit_repo_graph::diagnostic_problem::{normalize_message, Problem};
use serde_json::{json, Value};

const ANSWER_DEADLINE: Duration = Duration::from_secs(90);
const QUIET: Duration = Duration::from_secs(2);
const STEP: Duration = Duration::from_millis(100);
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_HEADER_BYTES: u64 = 8 * 1024;
const MESSAGE_CHARS: usize = 300;
const INITIALIZE_ID: u64 = 1;

type Input = Arc<Mutex<Box<dyn Write + Send>>>;

struct Published {
    sequence: u64,
    at: Instant,
    version: Option<i64>,
    diagnostics: Vec<Value>,
}

#[derive(Default)]
struct Inbox {
    initialized: bool,
    closed: bool,
    sequence: u64,
    published: BTreeMap<String, Published>,
}

pub(crate) struct LspSession {
    input: Input,
    inbox: Arc<Mutex<Inbox>>,
    versions: Mutex<BTreeMap<String, i64>>,
}

fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

fn send(input: &Input, message: &Value) -> Result<(), String> {
    let body = message.to_string();
    let mut writer = locked(input);
    write!(writer, "Content-Length: {}\r\n\r\n{body}", body.len())
        .and_then(|()| writer.flush())
        .map_err(|error| format!("analyser input closed: {error}"))
}

fn file_uri(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy().replace('\\', "/");
    let text = text.trim_start_matches("//?/");
    let mut uri = String::from(if text.starts_with('/') {
        "file://"
    } else {
        "file:///"
    });
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/:".contains(&byte) {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri
}

fn uri_key(uri: &str) -> String {
    let mut bytes = Vec::with_capacity(uri.len());
    let mut rest = uri.as_bytes();
    while let Some((&first, tail)) = rest.split_first() {
        let escaped = (first == b'%')
            .then(|| tail.get(..2))
            .flatten()
            .and_then(|pair| std::str::from_utf8(pair).ok())
            .and_then(|pair| u8::from_str_radix(pair, 16).ok());
        match escaped {
            Some(byte) => {
                bytes.push(byte);
                rest = &tail[2..];
            }
            None => {
                bytes.push(first);
                rest = tail;
            }
        }
    }
    let key = String::from_utf8_lossy(&bytes).into_owned();
    if cfg!(windows) {
        key.to_ascii_lowercase()
    } else {
        key
    }
}

fn read_frame(reader: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        let mut header = Read::take(&mut *reader, MAX_HEADER_BYTES);
        if header.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse::<usize>().ok();
            }
        }
    }
    let length = length.filter(|length| *length <= MAX_FRAME_BYTES)?;
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn receive(input: &Input, inbox: &Mutex<Inbox>, message: &Value) -> Result<(), String> {
    let method = message["method"].as_str();
    if let (Some(method), Some(id)) = (method, message.get("id")) {
        let result = match method {
            "workspace/configuration" => {
                let items = message["params"]["items"].as_array().map_or(0, Vec::len);
                Value::Array(vec![Value::Null; items])
            }
            _ => Value::Null,
        };
        return send(
            input,
            &json!({"jsonrpc": "2.0", "id": id, "result": result}),
        );
    }
    if method.is_none() && message["id"].as_u64() == Some(INITIALIZE_ID) {
        send(
            input,
            &json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}),
        )?;
        locked(inbox).initialized = true;
        return Ok(());
    }
    if method == Some("textDocument/publishDiagnostics") {
        let params = &message["params"];
        if let (Some(uri), Some(diagnostics)) =
            (params["uri"].as_str(), params["diagnostics"].as_array())
        {
            let mut inbox = locked(inbox);
            inbox.sequence += 1;
            let sequence = inbox.sequence;
            inbox.published.insert(
                uri_key(uri),
                Published {
                    sequence,
                    at: Instant::now(),
                    version: params["version"].as_i64(),
                    diagnostics: diagnostics.clone(),
                },
            );
        }
    }
    Ok(())
}

fn problems_from(tool: &str, relative: &str, diagnostics: &[Value]) -> Vec<Problem> {
    let symbol = relative.rsplit('/').next().unwrap_or_default();
    let mut seen: Vec<(String, String)> = Vec::new();
    diagnostics
        .iter()
        .map(|diagnostic| {
            let code = match &diagnostic["code"] {
                Value::String(code) => code.clone(),
                Value::Number(code) => code.to_string(),
                _ => String::new(),
            };
            let message: String = diagnostic["message"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(MESSAGE_CHARS)
                .collect();
            let identity = (code.clone(), normalize_message(&message));
            let ordinal = seen.iter().filter(|prior| **prior == identity).count();
            seen.push(identity);
            let line = diagnostic["range"]["start"]["line"].as_u64().unwrap_or(0);
            Problem {
                tool: tool.to_owned(),
                code,
                enclosing_symbol: symbol.to_owned(),
                message,
                path: relative.to_owned(),
                line: u32::try_from(line.saturating_add(1)).unwrap_or(u32::MAX),
                ordinal: u32::try_from(ordinal).unwrap_or(u32::MAX),
            }
        })
        .collect()
}

impl LspSession {
    pub(crate) fn start(
        input: Box<dyn Write + Send>,
        output: Box<dyn Read + Send>,
        root: PathBuf,
    ) -> Result<Self, String> {
        let input: Input = Arc::new(Mutex::new(input));
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let reader_input = input.clone();
        let reader_inbox = inbox.clone();
        std::thread::Builder::new()
            .name("sensor-lsp".into())
            .spawn(move || {
                let mut reader = BufReader::new(output);
                while let Some(message) = read_frame(&mut reader) {
                    if let Err(error) = receive(&reader_input, &reader_inbox, &message) {
                        stderr_line!("[sensor] {error}");
                        break;
                    }
                }
                locked(&reader_inbox).closed = true;
            })
            .map_err(|error| format!("analyser reader unavailable: {error}"))?;
        send(
            &input,
            &json!({"jsonrpc": "2.0", "id": INITIALIZE_ID, "method": "initialize", "params": {
                "processId": std::process::id(),
                "rootUri": file_uri(&root),
                "capabilities": {"textDocument": {"publishDiagnostics": {"versionSupport": true}}},
                "initializationOptions": {
                    "checkOnSave": false,
                    "cargo": {"buildScripts": {"enable": false}},
                    "procMacro": {"enable": false},
                },
            }}),
        )?;
        Ok(Self {
            input,
            inbox,
            versions: Mutex::new(BTreeMap::new()),
        })
    }

    pub(crate) fn check(
        &self,
        tool: &str,
        file: &Path,
        relative: &str,
    ) -> Result<Vec<Problem>, String> {
        let text = std::fs::read_to_string(file).map_err(|error| error.to_string())?;
        let deadline = Instant::now() + ANSWER_DEADLINE;
        let wait = rightkit_wait::named("sensor diagnostics");
        wait.poll_until(deadline, STEP, || {
            let inbox = locked(&self.inbox);
            (inbox.initialized || inbox.closed).then_some(())
        })
        .ok_or("analyser did not initialise")?;
        let uri = file_uri(file);
        let key = uri_key(&uri);
        let mark = locked(&self.inbox).sequence;
        let version = {
            let mut versions = locked(&self.versions);
            let version = versions.entry(key.clone()).or_insert(0);
            *version += 1;
            *version
        };
        let message = if version == 1 {
            let extension = file.extension().and_then(|extension| extension.to_str());
            let language = match extension {
                Some("rs") => "rust",
                Some("py" | "pyi") => "python",
                Some("swift") => "swift",
                Some("tsx") => "typescriptreact",
                Some("js" | "mjs" | "cjs") => "javascript",
                Some("jsx") => "javascriptreact",
                _ => "typescript",
            };
            json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {
                "textDocument": {"uri": uri, "languageId": language, "version": version, "text": text},
            }})
        } else {
            json!({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {
                "textDocument": {"uri": uri, "version": version},
                "contentChanges": [{"text": text}],
            }})
        };
        send(&self.input, &message)?;
        wait.poll_until(deadline, STEP, || {
            let inbox = locked(&self.inbox);
            if inbox.closed {
                return Some(Err("analyser exited".to_owned()));
            }
            inbox
                .published
                .get(&key)
                .filter(|published| {
                    published.sequence > mark
                        && published.version.unwrap_or(version) == version
                        && published.at.elapsed() >= QUIET
                })
                .map(|published| Ok(problems_from(tool, relative, &published.diagnostics)))
        })
        .ok_or_else(|| "analyser did not answer in time".to_owned())?
    }
}
