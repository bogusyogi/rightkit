//! Architecture guard for `#[tauri::command]` bodies.
//!
//! A plain (non-async) command runs on the main thread, so one blocking call there freezes the
//! window (an 81 s freeze in the field). An async command runs on a runtime worker, so its
//! blocking calls must sit inside a blocking wrapper. Plain text scanning of `src/`.

use std::path::{Path, PathBuf};

/// Calls that block on the OS verification prompt or the credential store.
const BLOCKING: &[&str] = &["verify_user(", "credentials::"];

/// Wrappers whose call arguments run on the blocking pool.
const WRAPPERS: &[&str] = &["run_blocking(", "spawn_blocking("];

/// `(file suffix, fn name, reason)`. The ONLY plain (non-async) commands allowed:
/// they run on the main thread, so each must need it or be trivially cheap.
const PLAIN_FN_ALLOWLIST: &[(&str, &str, &str)] = &[
    (
        "/commands/settings.rs",
        "data_dir_path",
        "path computation, no I/O wait",
    ),
    (
        "/auto_lock.rs",
        "set_auto_lock",
        "sends one message on a channel",
    ),
];

#[derive(Debug)]
struct Cmd {
    name: String,
    line: usize,
    is_async: bool,
    body: String,
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read_dir") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The number of `#` of the raw string that starts at `i`, if one does.
fn raw_string_hashes(b: &[char], i: usize) -> Option<usize> {
    let ident = |at: usize| b[at].is_alphanumeric() || b[at] == '_';
    let start = if i > 0 && b[i - 1] == 'b' { i - 1 } else { i };
    if b[i] != 'r' || (start > 0 && ident(start - 1)) {
        return None;
    }
    let hashes = b[i + 1..].iter().take_while(|c| **c == '#').count();
    (b.get(i + 1 + hashes) == Some(&'"')).then_some(hashes)
}

/// Blank out comments, string and char literals (keeping length/newlines) so
/// brace matching and token search only see code.
fn strip_non_code(src: &str) -> String {
    let b: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let next = b.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            while i < b.len() && b[i] != '\n' {
                out.push(' ');
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            while i < b.len() && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                out.push(if b[i] == '\n' { '\n' } else { ' ' });
                i += 1;
            }
            out.push_str("  ");
            i += 2;
        } else if let Some(hashes) = raw_string_hashes(&b, i) {
            // r"\", r#"..."#: no escapes, so a backslash does not hide the closing quote.
            let body = i + 1 + hashes + 1;
            let mut end = body;
            while end < b.len()
                && !(b[end] == '"'
                    && b[end + 1..].iter().take_while(|h| **h == '#').count() >= hashes)
            {
                end += 1;
            }
            end = (end + 1 + hashes).min(b.len());
            for ch in &b[i..end] {
                out.push(if *ch == '\n' { '\n' } else { ' ' });
            }
            i = end;
        } else if c == '"' {
            out.push('"');
            i += 1;
            while i < b.len() && b[i] != '"' {
                if b[i] == '\\' {
                    out.push(' ');
                    i += 1;
                }
                if i < b.len() {
                    out.push(if b[i] == '\n' { '\n' } else { ' ' });
                    i += 1;
                }
            }
            out.push('"');
            i += 1;
        } else if c == '\'' && b.get(i + 2) == Some(&'\'') {
            // simple char literal like '{' or 'a'
            out.push_str("   ");
            i += 3;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// Index just past the delimiter that closes the one opened at `open`.
fn matching_close(code: &str, open: usize, open_ch: char, close_ch: char) -> usize {
    let mut depth = 0usize;
    for (off, ch) in code[open..].char_indices() {
        if ch == open_ch {
            depth += 1;
        } else if ch == close_ch {
            depth -= 1;
            if depth == 0 {
                return open + off + 1;
            }
        }
    }
    code.len()
}

/// Every `#[tauri::command...]` fn, including multi-line attributes and the
/// `#[tauri::command(async)]` form.
fn commands_in(src: &str) -> Vec<Cmd> {
    let code = strip_non_code(src);
    let mut found = Vec::new();
    let mut search_from = 0;
    while let Some(rel) = code[search_from..].find("#[tauri::command") {
        let attr_at = search_from + rel;
        search_from = attr_at + 1;
        let attr_end = matching_close(&code, attr_at + 1, '[', ']');
        let attr = &code[attr_at..attr_end];
        let attr_async = attr.contains("async");
        let Some(fn_rel) = code[attr_end..].find("fn ") else {
            continue;
        };
        let fn_at = attr_end + fn_rel;
        // `async` may sit before `fn` after other attributes/visibility.
        let header = &code[attr_end..fn_at];
        let is_async = attr_async || header.contains("async");
        let name: String = code[fn_at + 3..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        let Some(open_rel) = code[fn_at..].find('{') else {
            continue;
        };
        let open = fn_at + open_rel;
        let end = matching_close(&code, open, '{', '}');
        found.push(Cmd {
            name,
            line: code[..fn_at].matches('\n').count() + 1,
            is_async,
            body: code[open..end].to_string(),
        });
    }
    found
}

/// Byte ranges (within `body`) covered by wrapper-call arguments.
fn protected_ranges(body: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    for w in WRAPPERS {
        let mut from = 0;
        while let Some(rel) = body[from..].find(w) {
            let open = from + rel + w.len() - 1;
            ranges.push((open, matching_close(body, open, '(', ')')));
            from = open + 1;
        }
    }
    ranges
}

/// Returns the first offending token for a command, if any. A plain command has no worker to
/// hand work to, so a wrapper does not excuse it.
fn offender(cmd: &Cmd) -> Option<&'static str> {
    let ranges = if cmd.is_async {
        protected_ranges(&cmd.body)
    } else {
        Vec::new()
    };
    BLOCKING.iter().copied().find(|token| {
        cmd.body
            .match_indices(token)
            .any(|(at, _)| !ranges.iter().any(|(s, e)| at > *s && at < *e))
    })
}

fn all_sources() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect_rs(&root, &mut files);
    assert!(files.len() > 30, "scan found too few source files");
    files
        .iter()
        // This file's own sample text contains `#[tauri::command]` literals.
        .filter(|f| !f.ends_with("command_guard_tests.rs"))
        .map(|f| {
            (
                f.to_string_lossy().replace('\\', "/"),
                std::fs::read_to_string(f).expect("read source"),
            )
        })
        .collect()
}

#[test]
fn no_command_blocks_its_thread_on_credentials_or_verification() {
    let mut violations = Vec::new();
    for (rel, src) in all_sources() {
        for cmd in commands_in(&src) {
            if let Some(token) = offender(&cmd) {
                violations.push(format!(
                    "{rel}:{} `{}` uses `{token}` outside a blocking wrapper",
                    cmd.line, cmd.name
                ));
            }
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn plain_fn_commands_are_only_the_allowlisted_main_thread_ones() {
    let sources = all_sources();
    let mut violations = Vec::new();
    for (rel, src) in &sources {
        for cmd in commands_in(src) {
            if cmd.is_async {
                continue;
            }
            let allowed = PLAIN_FN_ALLOWLIST
                .iter()
                .any(|(suffix, name, _)| rel.ends_with(suffix) && *name == cmd.name);
            if !allowed {
                violations.push(format!(
                    "{rel}:{} plain `fn` command `{}` runs on the main thread; make it \
                     `async` or add it to PLAIN_FN_ALLOWLIST with a reason",
                    cmd.line, cmd.name
                ));
            }
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
    for (suffix, name, reason) in PLAIN_FN_ALLOWLIST {
        assert!(
            !reason.trim().is_empty(),
            "allowlist `{name}` needs a reason"
        );
        assert!(
            sources.iter().any(|(p, s)| p.ends_with(suffix)
                && commands_in(s)
                    .iter()
                    .any(|c| c.name == *name && !c.is_async)),
            "stale plain-fn allowlist entry {suffix}::{name} (missing or now async)"
        );
    }
}

/// Command names listed inside the `mail_commands! { ... }` invocation.
fn registered_commands(src: &str) -> Vec<String> {
    let code = strip_non_code(src);
    let start = code.find("mail_commands! {").expect("the command list");
    let open = start + "mail_commands! ".len();
    let end = matching_close(&code, open, '{', '}');
    code[open + 1..end - 1]
        .split(',')
        // Drop `#[cfg(..)]` attributes preceding an entry.
        .map(|item| item.rsplit(']').next().unwrap_or(item))
        .filter_map(|item| item.trim().rsplit("::").next())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

#[test]
fn every_registered_command_is_seen_by_the_scanner() {
    let sources = all_sources();
    let scanned: std::collections::HashSet<String> = sources
        .iter()
        .flat_map(|(_, s)| commands_in(s))
        .map(|c| c.name)
        .collect();
    let registered = registered_commands(include_str!("lib.rs"));
    assert!(
        registered.len() > 100,
        "expected >100 registered commands, parsed {}",
        registered.len()
    );
    let missing: Vec<_> = registered
        .iter()
        .filter(|n| !scanned.contains(*n))
        .collect();
    assert!(
        missing.is_empty(),
        "registered commands the scanner did not find (new attribute shape?): {missing:?}"
    );
}

/// A raw string ending in a backslash hid every command after it (five in compose_assets.rs).
#[test]
fn a_raw_string_ending_in_a_backslash_hides_no_command() {
    let sample = r##"
fn slashes(raw: &str) -> String {
    raw.replace('/', r"\").replace(r#"\"#, br"\{")
}
#[tauri::command]
pub async fn after() -> bool {
    verify_user("x")
}
"##;
    let commands = commands_in(sample);
    assert_eq!(commands.len(), 1, "{commands:?}");
    assert!(offender(&commands[0]).is_some());
}

/// The guard must not pass because the scanner stopped seeing anything.
#[test]
fn scanner_flags_unwrapped_blocking_calls() {
    let sample = r#"
#[tauri::command]
pub fn plain() -> bool {
    run_blocking("w", || verify_user("x"))
}

#[tauri::command(async)]
pub fn attribute_async() -> bool {
    verify_user("x")
}

#[tauri::command(
    rename_all = "snake_case",
)]
pub async fn multiline() -> bool {
    credentials::read_named("x")
}

#[tauri::command]
pub async fn wrapped() -> bool {
    // verify_user( in a comment, and "credentials::" in a string
    run_blocking("credentials::", move || verify_user("x")).await
}

#[tauri::command]
pub async fn mixed() -> bool {
    run_blocking("ok", move || verify_user("x")).await;
    verify_user("x")
}
"#;
    let commands = commands_in(sample);
    assert_eq!(commands.len(), 5, "{commands:?}");
    let flagged: Vec<&str> = commands
        .iter()
        .filter(|c| offender(c).is_some())
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(flagged, ["plain", "attribute_async", "multiline", "mixed"]);
}
