//! The four text verbs (Blueprint 01.4): `grep`, `read`, `outline` and `explore`.
//!
//! Each answers with a JSON object whose `text` field is shaped for an agent: the label line
//! first, the body, and a closing `next:` line that names the command that follows. A repeated
//! answer is byte-identical because every tie sorts by id or by position.
//!
//! `grep` runs the agent's own tool (`rg`, else `git grep`, else `grep`) for the match set, so the
//! matched lines are the native tool's, and adds the enclosing symbol after each marked line.
//! `read` returns bytes read from the disk at answer time with their digest. `outline` lists the
//! symbols of one file from the graph. `explore` renders `recall` as text inside a token budget.

use crate::api::BlueprintError;
use crate::freshness::content_digest;
use crate::git_command::plain_path;
use crate::graph_dir::graph_db_path;
use crate::model::Operation;
use crate::security::{canonical_root, is_confined_path};
use crate::store;
use rightkit_child_process::{
    run_command_capture, run_git_read, CaptureOptions, OwnedCommand, RunOutput,
};
use rightkit_db::rusqlite::{self, Connection};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SCHEMA: &str = "membrane.blueprint.text.v1";
const GREP_OUTPUT_CAP: usize = 8 * 1024 * 1024;
const GREP_TIMEOUT_MS: u64 = 10_000;
const GREP_ANNOTATION_CAP: usize = 300;
const LABEL_DEADLINE_MS: u64 = 1_500;
const DEFAULT_EXPLORE_TOKENS: usize = 2_000;
const EXPLORE_SYMBOL_CAP: usize = 12;
const EXPLORE_BODY_SYMBOLS: usize = 2;
const EXPLORE_BODY_LINES: usize = 40;
const MAX_READ_FILE_BYTES: u64 = 8 * 1024 * 1024;
const EXPLORE_EDGE_CAP: i64 = 3;
// The only flags passed on to the search tool. `rg` and `git grep` have flags that run a program or
// follow links, and git takes a shortened long name, so a name counts only when it is listed whole.
const SWITCH_LETTERS: &str = "niFwxvclqoHhsIaEP";
// The rest of a cluster after one of these letters is its value.
const VALUE_LETTERS: &str = "eABCmgt";
const SWITCH_NAMES: &str = "ignore-case case-sensitive smart-case line-number no-line-number \
    with-filename no-filename fixed-strings word-regexp line-regexp invert-match count \
    count-matches files files-with-matches files-without-match only-matching quiet no-messages \
    extended-regexp basic-regexp perl-regexp pcre2 multiline column vimgrep heading no-heading \
    hidden no-ignore untracked text";
// Also written `--name=value`.
const VALUE_NAMES: &str = "max-count max-depth context after-context before-context glob iglob \
    type type-not color regexp";
const LISTING_FLAGS: [&str; 11] = [
    "-l",
    "-c",
    "-q",
    "-o",
    "--files",
    "--files-with-matches",
    "--files-without-match",
    "--count",
    "--count-matches",
    "--only-matching",
    "--quiet",
];

fn root_of(repo_root: &str) -> Result<PathBuf, BlueprintError> {
    canonical_root(Path::new(repo_root)).map_err(|_| {
        BlueprintError::new(
            "root_escape",
            "repository root is unavailable or escapes its scope",
        )
    })
}

/// The whole file, read no further than one byte past the cap, so a huge file is refused
/// without being loaded.
fn read_capped(path: &Path, relative: &str) -> Result<Vec<u8>, BlueprintError> {
    let failed = |error: std::io::Error| {
        BlueprintError::new("blueprint_read_failed", format!("{relative}: {error}"))
    };
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_READ_FILE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(failed)?;
    if bytes.len() as u64 > MAX_READ_FILE_BYTES {
        return Err(BlueprintError::new(
            "blueprint_read_too_large",
            format!("{relative} is larger than {MAX_READ_FILE_BYTES} bytes"),
        ));
    }
    Ok(bytes)
}

fn confined(root: &Path, relative: &str) -> Result<PathBuf, BlueprintError> {
    let path = Path::new(relative);
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    is_confined_path(root, &candidate, false).map_err(|_| {
        BlueprintError::new("root_escape", "path escapes the canonical repository root")
    })
}

fn relative_text(root: &Path, target: &Path) -> String {
    target
        .strip_prefix(root)
        .unwrap_or(target)
        .to_string_lossy()
        .replace('\\', "/")
}

fn open_graph(root: &Path) -> Option<Connection> {
    let db = graph_db_path(root);
    if !db.exists() {
        return None;
    }
    store::open_store_read_only(&db).ok()
}

fn label_of(repo_root: &str) -> Value {
    crate::cli::status(repo_root.to_owned(), Some(LABEL_DEADLINE_MS))
        .ok()
        .and_then(|status| status.get("answerLabel").cloned())
        .unwrap_or(Value::Null)
}

fn label_line(verb: &str, label: &Value, precision: &str, completeness: &str) -> String {
    let freshness = label
        .pointer("/freshness/state")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let stale = label
        .pointer("/freshness/stalePathCount")
        .and_then(Value::as_u64)
        .map(|count| format!(" ({count} paths changed)"))
        .unwrap_or_default();
    let files = label
        .pointer("/coverage/filesIndexed")
        .and_then(Value::as_u64)
        .map(|count| format!("{count} files"))
        .unwrap_or_else(|| "unknown".to_owned());
    format!(
        "blueprint {verb} | freshness: {freshness}{stale} | coverage: {files} | precision: {precision} | completeness: {completeness}"
    )
}

fn answer(
    verb: &str,
    text: String,
    label: Value,
    mut extra: serde_json::Map<String, Value>,
) -> Value {
    extra.insert("schema".into(), json!(SCHEMA));
    extra.insert("verb".into(), json!(verb));
    extra.insert("text".into(), json!(text));
    extra.insert("answerLabel".into(), label);
    Value::Object(extra)
}

struct Symbol {
    kind: String,
    name: String,
    qualified: String,
    start: usize,
    end: usize,
}

fn path_symbols(conn: &Connection, path: &str) -> Result<Vec<Symbol>, BlueprintError> {
    let map = |error: rusqlite::Error| crate::engine::store_error(store::StoreError::Sqlite(error));
    let mut statement = conn
        .prepare("SELECT kind, name, qualified_name, evidence FROM symbols WHERE path = ?1 ORDER BY COALESCE(node_ordinal, rowid), id")
        .map_err(map)?;
    let rows = statement
        .query_map([path], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(map)?;
    let mut symbols = Vec::new();
    for row in rows {
        let (kind, name, qualified, evidence) = row.map_err(map)?;
        if kind == "file" {
            continue;
        }
        let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(&evidence) else {
            continue;
        };
        let Some(first) = entries.first() else {
            continue;
        };
        let start = first.get("startLine").and_then(Value::as_u64);
        let end = first.get("endLine").and_then(Value::as_u64);
        if let (Some(start), Some(end)) = (start, end) {
            symbols.push(Symbol {
                kind,
                name,
                qualified,
                start: start as usize,
                end: end as usize,
            });
        }
    }
    Ok(symbols)
}

fn enclosing(symbols: &[Symbol], line: usize) -> Option<&Symbol> {
    symbols
        .iter()
        .filter(|symbol| symbol.start <= line && line <= symbol.end)
        .min_by_key(|symbol| (symbol.end - symbol.start, symbol.start))
}

fn line_slice(bytes: &[u8], start: usize, end: usize) -> &[u8] {
    let mut line = 1usize;
    let mut from = None;
    let mut to = bytes.len();
    if start <= 1 {
        from = Some(0);
    }
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b'\n' {
            if line == end {
                to = index + 1;
                break;
            }
            line += 1;
            if line == start && from.is_none() {
                from = Some(index + 1);
            }
        }
    }
    match from {
        Some(from) if from <= to => &bytes[from..to],
        _ => &bytes[bytes.len()..],
    }
}

fn parse_range(text: &str) -> Option<(usize, usize)> {
    let (start, end) = match text.split_once('-') {
        Some((start, end)) => (start, end),
        None => (text, text),
    };
    let start: usize = start.parse().ok()?;
    let end: usize = end.parse().ok()?;
    (start >= 1 && end >= start).then_some((start, end))
}

fn split_spec(spec: &str) -> (&str, Option<(usize, usize)>, Option<&str>) {
    if let Some((file, symbol)) = spec.rsplit_once('#') {
        if !file.is_empty() && !symbol.is_empty() {
            return (file, None, Some(symbol));
        }
    }
    if let Some((file, range)) = spec.rsplit_once(':') {
        if !file.is_empty() {
            if let Some(parsed) = parse_range(range) {
                return (file, Some(parsed), None);
            }
        }
    }
    (spec, None, None)
}

/// `read <file>`, `read <file>:A-B` or `read <file>#Symbol`: bytes read from the disk now, with
/// their digest. The file must lie inside the repository and must not be a secret file.
pub fn read(repo_root: &str, spec: &str) -> Result<Value, BlueprintError> {
    let root = root_of(repo_root)?;
    let (file, range, symbol) = split_spec(spec.trim());
    let target = confined(&root, file)?;
    let leaf = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if crate::analysis_scope::is_secret_file(&leaf) {
        return Err(BlueprintError::new(
            "blueprint_read_denied",
            "secret files are never read",
        ));
    }
    let relative = relative_text(&root, &target);
    let bytes = read_capped(&target, &relative)?;
    let range = match symbol {
        Some(name) => {
            let conn = open_graph(&root).ok_or_else(|| {
                BlueprintError::new(
                    "blueprint_store_missing",
                    "no persisted Blueprint generation exists",
                )
            })?;
            let symbols = path_symbols(&conn, &relative)?;
            let found = symbols
                .iter()
                .find(|candidate| candidate.name == name || candidate.qualified == name)
                .ok_or_else(|| {
                    BlueprintError::new(
                        "blueprint_symbol_not_found",
                        format!("no symbol {name} in {relative}"),
                    )
                })?;
            Some((found.start, found.end))
        }
        None => range,
    };
    let slice = match range {
        Some((start, end)) => line_slice(&bytes, start, end),
        None => &bytes[..],
    };
    let valid = std::str::from_utf8(slice).is_ok();
    let source = String::from_utf8_lossy(slice).into_owned();
    let label = label_of(repo_root);
    let heading = match range {
        Some((start, end)) => format!("{relative}:{start}-{end}"),
        None => relative.clone(),
    };
    let mut text = label_line("read", &label, "source_bytes", "not_applicable");
    text.push('\n');
    text.push_str(&format!("{heading} {}\n", content_digest(slice)));
    text.push_str(&source);
    if !source.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&format!("next: blueprint outline {relative}\n"));
    let mut extra = serde_json::Map::new();
    extra.insert("path".into(), json!(relative));
    extra.insert(
        "range".into(),
        range.map_or(
            Value::Null,
            |(start, end)| json!({"startLine": start, "endLine": end}),
        ),
    );
    extra.insert("bytes".into(), json!(slice.len()));
    extra.insert("hash".into(), json!(content_digest(slice)));
    extra.insert("fileHash".into(), json!(content_digest(&bytes)));
    extra.insert("source".into(), json!(source));
    extra.insert("lossy".into(), json!(!valid));
    Ok(answer("read", text, label, extra))
}

/// `outline <file>`: one line per symbol, in file order.
pub fn outline(repo_root: &str, file: &str) -> Result<Value, BlueprintError> {
    let root = root_of(repo_root)?;
    let target = confined(&root, file.trim())?;
    let relative = relative_text(&root, &target);
    let conn = open_graph(&root).ok_or_else(|| {
        BlueprintError::new(
            "blueprint_store_missing",
            "no persisted Blueprint generation exists",
        )
    })?;
    let symbols = path_symbols(&conn, &relative)?;
    let label = label_of(repo_root);
    let mut text = label_line("outline", &label, "ast", "lower_bound");
    text.push('\n');
    text.push_str(&format!("{relative}: {} symbols\n", symbols.len()));
    for symbol in &symbols {
        text.push_str(&format!(
            "L{}-{} {} {}\n",
            symbol.start, symbol.end, symbol.kind, symbol.qualified
        ));
    }
    match symbols.first() {
        Some(first) => text.push_str(&format!("next: blueprint read {relative}#{}\n", first.name)),
        None => text.push_str(&format!("next: blueprint read {relative}\n")),
    }
    let mut extra = serde_json::Map::new();
    extra.insert("path".into(), json!(relative));
    extra.insert("symbolCount".into(), json!(symbols.len()));
    Ok(answer("outline", text, label, extra))
}

enum ToolFailure {
    Missing,
    Timeout,
    Failed(String),
}

fn run_tool(
    program: &str,
    cwd: &Path,
    args: &[String],
    timeout: Duration,
) -> Result<(i32, Vec<u8>, bool), ToolFailure> {
    let mut command = OwnedCommand::new(program);
    {
        let inner = command.command_mut();
        inner.args(args);
        inner.current_dir(cwd);
    }
    tool_answer(run_command_capture(command, None, &tool_options(timeout)))
}

fn tool_options(timeout: Duration) -> CaptureOptions {
    CaptureOptions::new()
        .stdout_cap(GREP_OUTPUT_CAP)
        .stderr_cap(0)
        .timeout(timeout)
}

fn tool_answer(run: std::io::Result<RunOutput>) -> Result<(i32, Vec<u8>, bool), ToolFailure> {
    let output = run.map_err(|error| match error.kind() {
        std::io::ErrorKind::TimedOut => ToolFailure::Timeout,
        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => ToolFailure::Missing,
        _ => ToolFailure::Failed(error.to_string()),
    })?;
    if output.timed_out {
        return Err(ToolFailure::Timeout);
    }
    let code = output.status.code().unwrap_or(2);
    Ok((code, output.stdout.bytes, output.stdout.truncated))
}

fn flag_allowed(flag: &str) -> bool {
    let listed = |names: &str, name: &str| names.split_whitespace().any(|entry| entry == name);
    if flag == "--" {
        return true;
    }
    if let Some(long) = flag.strip_prefix("--") {
        return match long.split_once('=') {
            Some((name, _)) => listed(VALUE_NAMES, name),
            None => listed(SWITCH_NAMES, long) || listed(VALUE_NAMES, long),
        };
    }
    for letter in flag.chars().skip(1) {
        if VALUE_LETTERS.contains(letter) {
            return true;
        }
        if !SWITCH_LETTERS.contains(letter) {
            return false;
        }
    }
    true
}

// Every word starting with `-` is checked, also a separate value or one after `--`: the three tools
// do not agree on which word is a value. A pattern starting with `-` is written `-e-pattern`.
fn refused(args: &[String], root: &Path) -> Result<(), BlueprintError> {
    for arg in args {
        if arg.starts_with('-') {
            if !flag_allowed(arg) {
                return Err(BlueprintError::new(
                    "blueprint_grep_flag_refused",
                    format!("{arg} is not a flag this search passes on"),
                ));
            }
            continue;
        }
        let candidate = root.join(arg);
        let secret = candidate
            .file_name()
            .is_some_and(|leaf| crate::analysis_scope::is_secret_file(&leaf.to_string_lossy()));
        if secret && candidate.is_file() {
            return Err(BlueprintError::new(
                "blueprint_read_denied",
                "secret files are never read",
            ));
        }
        if candidate.exists() && is_confined_path(root, &candidate, true).is_err() {
            return Err(BlueprintError::new(
                "root_escape",
                "a grep path escapes the canonical repository root",
            ));
        }
    }
    Ok(())
}

fn match_position(line: &[u8]) -> Option<(usize, usize)> {
    let mut colon = 0usize;
    while let Some(offset) = line[colon..].iter().position(|byte| *byte == b':') {
        let at = colon + offset;
        let digits = line[at + 1..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if at > 0 && digits > 0 && line.get(at + 1 + digits) == Some(&b':') {
            let number = std::str::from_utf8(&line[at + 1..at + 1 + digits])
                .ok()?
                .parse()
                .ok()?;
            return Some((at, number));
        }
        colon = at + 1;
        if colon >= line.len() {
            break;
        }
    }
    None
}

/// `grep <flags> <pattern> [paths]`: the native tool's match set, with the enclosing symbol added
/// after each marked line when the graph is built.
pub fn grep(repo_root: &str, args: &[String]) -> Result<Value, BlueprintError> {
    if args.is_empty() {
        return Err(BlueprintError::new(
            "invalid_request",
            "grep requires a pattern: grep <flags> <pattern> [paths]",
        ));
    }
    let root = root_of(repo_root)?;
    refused(args, &root)?;
    let cwd = plain_path(&root);
    let listing = args.iter().any(|arg| LISTING_FLAGS.contains(&arg.as_str()));
    let timeout = Duration::from_millis(GREP_TIMEOUT_MS);
    // The names `read` refuses are left out of a folder search too: `option` words the exclusion
    // for the tool. They go after the caller's own flags, so no glob of the caller takes them back.
    let with_args = |base: &[&str], option: &dyn Fn(&str) -> String, at_end: bool| -> Vec<String> {
        // `--hidden` is rg's word; the grep tools search hidden files anyway and refuse it.
        let skip_hidden = !base.contains(&"--color");
        let split = match args.iter().position(|arg| arg == "--") {
            Some(split) if !at_end => split,
            _ => args.len(),
        };
        base.iter()
            .map(|flag| (*flag).to_owned())
            .chain(
                args[..split]
                    .iter()
                    .filter(|arg| !(skip_hidden && arg.as_str() == "--hidden"))
                    .cloned(),
            )
            .chain(
                crate::analysis_scope::SECRET_DENY_PATTERNS
                    .iter()
                    .map(|name| option(name)),
            )
            .chain(args[split..].iter().cloned())
            .collect()
    };
    let rg_exclude = |name: &str| format!("--iglob=!{name}");
    let git_exclude = |name: &str| format!(":(exclude,icase,glob)**/{name}");
    let grep_exclude = |name: &str| format!("--exclude={name}");
    let rg_base: &[&str] = if listing {
        &["--color", "never"]
    } else {
        &[
            "--color",
            "never",
            "--no-heading",
            "--with-filename",
            "--line-number",
        ]
    };
    let (tool, outcome) =
        match run_tool("rg", &cwd, &with_args(rg_base, &rg_exclude, false), timeout) {
            Err(ToolFailure::Missing) => {
                let git_base: &[&str] = if listing {
                    &["grep", "--no-color"]
                } else {
                    &["grep", "--no-color", "-n", "-I"]
                };
                let in_repository = cwd.join(".git").exists();
                if in_repository {
                    (
                        "git grep",
                        tool_answer(run_git_read(
                            &cwd,
                            with_args(git_base, &git_exclude, true),
                            &tool_options(timeout),
                        )),
                    )
                } else {
                    let grep_base: &[&str] = if listing {
                        &["--color=never", "-r"]
                    } else {
                        &["--color=never", "-r", "-n", "-H"]
                    };
                    (
                        "grep",
                        run_tool(
                            "grep",
                            &cwd,
                            &with_args(grep_base, &grep_exclude, false),
                            timeout,
                        ),
                    )
                }
            }
            other => ("rg", other),
        };
    let (code, bytes, truncated) = match outcome {
        Ok(output) => output,
        Err(ToolFailure::Missing) => {
            return Err(BlueprintError::new(
                "blueprint_grep_unavailable",
                "no rg, git grep or grep could be started",
            ))
        }
        Err(ToolFailure::Timeout) => {
            return Err(BlueprintError::new(
                "deadline_exceeded",
                "the search tool did not finish inside its deadline",
            ))
        }
        Err(ToolFailure::Failed(message)) => {
            return Err(BlueprintError::new("blueprint_grep_failed", message))
        }
    };
    // With lines found, a status of 2 means a folder could not be read or a file vanished on the
    // way; a pattern or a flag that is wrong finds nothing.
    if code >= 2 && bytes.is_empty() {
        return Err(BlueprintError::new(
            "blueprint_grep_failed",
            format!("{tool} exited with status {code}"),
        ));
    }
    let conn = if listing { None } else { open_graph(&root) };
    let mut cache: HashMap<String, Vec<Symbol>> = HashMap::new();
    let mut body: Vec<u8> = Vec::new();
    let mut matches = 0usize;
    let mut annotated = 0usize;
    let mut first_hit: Option<(String, usize)> = None;
    for raw in bytes.split_inclusive(|byte| *byte == b'\n') {
        body.extend_from_slice(raw);
        if listing {
            continue;
        }
        let line = raw.strip_suffix(b"\n").unwrap_or(raw);
        let Some((at, number)) = match_position(line) else {
            continue;
        };
        matches += 1;
        let path = String::from_utf8_lossy(&line[..at])
            .trim_start_matches("./")
            .replace('\\', "/");
        if first_hit.is_none() {
            first_hit = Some((path.clone(), number));
        }
        if !raw.ends_with(b"\n") {
            body.push(b'\n');
        }
        if let (Some(conn), true) = (conn.as_ref(), annotated < GREP_ANNOTATION_CAP) {
            if !cache.contains_key(&path) {
                cache.insert(path.clone(), path_symbols(conn, &path)?);
            }
            if let Some(symbol) = cache
                .get(&path)
                .and_then(|symbols| enclosing(symbols, number))
            {
                annotated += 1;
                let role = if symbol.start == number {
                    "defines"
                } else {
                    "in"
                };
                body.extend_from_slice(
                    format!(
                        "    [{role} {} {} L{}-{}]\n",
                        symbol.kind, symbol.qualified, symbol.start, symbol.end
                    )
                    .as_bytes(),
                );
            }
        }
    }
    let invalid = std::str::from_utf8(&body).is_err();
    let label = label_of(repo_root);
    let mut text = label_line(
        "grep",
        &label,
        if conn.is_some() {
            "text_match+ast"
        } else {
            "text_match"
        },
        "lower_bound",
    );
    text.push('\n');
    text.push_str(&String::from_utf8_lossy(&body));
    if !body.is_empty() && !body.ends_with(b"\n") {
        text.push('\n');
    }
    match first_hit {
        Some((path, line)) => {
            let from = line.saturating_sub(5).max(1);
            text.push_str(&format!(
                "next: blueprint read {path}:{from}-{}\n",
                line + 20
            ));
        }
        None => text.push_str("next: blueprint search <words>\n"),
    }
    let mut extra = serde_json::Map::new();
    extra.insert("tool".into(), json!(tool));
    extra.insert("matchCount".into(), json!(matches));
    extra.insert("annotated".into(), json!(annotated));
    extra.insert("exitStatus".into(), json!(code));
    extra.insert("truncated".into(), json!(truncated));
    extra.insert("lossy".into(), json!(invalid));
    Ok(answer("grep", text, label, extra))
}

fn neighbour_names(
    conn: &Connection,
    id: &str,
    callers: bool,
) -> Result<Vec<String>, BlueprintError> {
    let statement = if callers {
        "SELECT s.qualified_name FROM edges e JOIN symbols s ON s.id = e.source WHERE e.target = ?1 AND e.kind = 'CALLS' ORDER BY s.id LIMIT ?2"
    } else {
        "SELECT s.qualified_name FROM edges e JOIN symbols s ON s.id = e.target WHERE e.source = ?1 AND e.kind = 'CALLS' ORDER BY s.id LIMIT ?2"
    };
    let map = |error: rusqlite::Error| crate::engine::store_error(store::StoreError::Sqlite(error));
    let mut prepared = conn.prepare(statement).map_err(map)?;
    let rows = prepared
        .query_map(rusqlite::params![id, EXPLORE_EDGE_CAP], |row| {
            row.get::<_, String>(0)
        })
        .map_err(map)?;
    let mut names = Vec::new();
    for row in rows {
        names.push(row.map_err(map)?);
    }
    Ok(names)
}

/// `explore "<question>"`: `recall` rendered as text inside a token budget: ranked symbols with
/// their sites, a few callers and callees, and the bodies of the top two.
pub fn explore(
    repo_root: &str,
    question: &str,
    budget_tokens: Option<usize>,
    deadline_ms: Option<u64>,
) -> Result<Value, BlueprintError> {
    let question = question.trim();
    if question.is_empty() {
        return Err(BlueprintError::new(
            "invalid_request",
            "explore requires a question: explore \"<question>\"",
        ));
    }
    let root = root_of(repo_root)?;
    let recalled = crate::cli::run_query(
        "cli-explore",
        Operation::Recall,
        repo_root.to_owned(),
        json!({"task": question}),
        deadline_ms,
    )?;
    let label = recalled.get("answerLabel").cloned().unwrap_or(Value::Null);
    let candidates = recalled
        .pointer("/candidateSet/candidates")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let budget = budget_tokens.unwrap_or(DEFAULT_EXPLORE_TOKENS).max(100) * 4;
    let completeness = label
        .pointer("/completeness/level")
        .and_then(Value::as_str)
        .unwrap_or("ranked")
        .to_owned();
    let edges_counted = label
        .pointer("/precision/edgesCounted")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let mut text = label_line(
        "explore",
        &label,
        &format!("{edges_counted} edges counted"),
        &completeness,
    );
    text.push('\n');
    let conn = open_graph(&root);
    let mut shown = 0usize;
    let mut top: Option<(String, String)> = None;
    for (index, candidate) in candidates.iter().take(EXPLORE_SYMBOL_CAP).enumerate() {
        let id = candidate.get("id").and_then(Value::as_str).unwrap_or("");
        let kind = candidate.get("kind").and_then(Value::as_str).unwrap_or("");
        let name = candidate.get("name").and_then(Value::as_str).unwrap_or(id);
        let path = candidate.get("path").and_then(Value::as_str).unwrap_or("");
        let evidence = candidate.pointer("/evidence/0");
        let start = evidence
            .and_then(|entry| entry.get("startLine"))
            .and_then(Value::as_u64)
            .unwrap_or(1) as usize;
        let end = evidence
            .and_then(|entry| entry.get("endLine"))
            .and_then(Value::as_u64)
            .unwrap_or(start as u64) as usize;
        let mut block = format!("{}. {kind} {name} {path}:{start}-{end}\n", index + 1);
        if let Some(conn) = conn.as_ref() {
            let callers = neighbour_names(conn, id, true)?;
            let callees = neighbour_names(conn, id, false)?;
            if !callers.is_empty() {
                block.push_str(&format!("   callers: {}\n", callers.join(", ")));
            }
            if !callees.is_empty() {
                block.push_str(&format!("   calls: {}\n", callees.join(", ")));
            }
        }
        if index < EXPLORE_BODY_SYMBOLS && !path.is_empty() {
            if let Ok(target) = confined(&root, path) {
                if let Ok(bytes) = read_capped(&target, path) {
                    let last = end.min(start + EXPLORE_BODY_LINES - 1);
                    let body = String::from_utf8_lossy(line_slice(&bytes, start, last));
                    for line in body.lines() {
                        block.push_str("   | ");
                        block.push_str(line);
                        block.push('\n');
                    }
                }
            }
        }
        if text.len() + block.len() > budget && shown > 0 {
            break;
        }
        text.push_str(&block);
        shown += 1;
        if top.is_none() {
            top = Some((path.to_owned(), name.to_owned()));
        }
    }
    if shown == 0 {
        text.push_str("no symbol matched; an empty answer is not proof\n");
    }
    match top {
        Some((path, name)) => text.push_str(&format!(
            "next: blueprint read {path}#{name} | blueprint impact {name}\n"
        )),
        None => text.push_str("next: blueprint search <words>\n"),
    }
    let mut extra = serde_json::Map::new();
    extra.insert("symbolsShown".into(), json!(shown));
    extra.insert("budgetBytes".into(), json!(budget));
    Ok(answer("explore", text, label, extra))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listed_search_flags_are_passed_on() {
        let root = std::env::temp_dir();
        let refuses = |arg: &str| refused(&[arg.to_owned()], &root).is_err();
        for arg in [
            "-nOtouch pwned",
            "--open-files-in=touch pwned",
            "-Osh",
            "--open-files-in-pager=sh",
            "--pre=sh",
            "--hostname-bin=sh",
            "-z",
            "-L",
            "--follow",
            "-f/etc/passwd",
        ] {
            assert!(refuses(arg), "{arg} is passed on");
        }
        // What the hook's rewrite writes, then clusters and attached values.
        for arg in [
            "-n",
            "-i",
            "-F",
            "-w",
            "-l",
            "-H",
            "-s",
            "-v",
            "-c",
            "--no-filename",
            "--files-without-match",
            "--no-messages",
            "--with-filename",
            "-inw",
            "-A3",
            "-e-Ox",
            "--glob=*.rs",
            "--",
        ] {
            assert!(!refuses(arg), "{arg} is refused");
        }
    }
}

#[cfg(test)]
mod secret_grep_tests {
    use super::*;

    #[test]
    fn a_folder_search_leaves_secret_files_out() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["credentials.json", ".env", "server.pem", "notes.txt"] {
            std::fs::write(dir.path().join(name), "KEY=1\n").unwrap();
        }
        let root = dir.path().canonicalize().unwrap();
        let args = ["--hidden".to_string(), "KEY".to_string(), ".".to_string()];
        let answer = grep(&root.to_string_lossy(), &args).unwrap();
        // The matched lines alone: the answer's label also lists the names that are left out.
        let text = answer["text"].as_str().unwrap();
        assert!(text.contains("notes.txt"), "{text}");
        for name in ["credentials.json", ".env", "server.pem"] {
            assert!(!text.contains(name), "{name}: {text}");
        }
    }

    #[test]
    fn grep_refuses_a_secret_file_as_read_does() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".env"), "KEY=1\n").unwrap();
        let root = dir.path().canonicalize().unwrap();
        let args = ["KEY".to_string(), ".env".to_string()];
        assert!(refused(&args, &root).is_err());
    }
}

#[cfg(test)]
mod read_cap_tests {
    use super::*;

    #[test]
    fn a_file_past_the_read_cap_is_refused_without_being_loaded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("huge.bin");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(MAX_READ_FILE_BYTES + 1)
            .unwrap();
        let refused = read_capped(&path, "huge.bin").err().map(|error| error.code);
        assert_eq!(refused.as_deref(), Some("blueprint_read_too_large"));
    }
}
