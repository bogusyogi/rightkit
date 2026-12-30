//! Deterministic reduction of shell tool output BEFORE it enters the LLM context.
//!
//! Pure: no I/O, no LLM, no async. Two stages:
//!   1. universal `strip_ansi` + an optional per-command rule (the rule table)
//!   2. failure-aware head+tail line cap, then a char-boundary-safe byte ceiling.
//!
//! Errors cluster at the tail of a failing command, so a non-zero exit biases the
//! kept lines (and the byte ceiling) toward the END. This is what stops a verbose
//! build from truncating its own error away.
//!
//! NOT a config engine: rules are compiled in, there are a handful, and adding one
//! is a table arm + a function. No JSON layers, no user rule dirs.

/// Hard ceiling on reduced output size. Mirrors the prior `shell.rs` MAX_OUTPUT_BYTES.
pub const MAX_OUTPUT_BYTES: usize = 50 * 1024;

/// Line budget for a successful command: generous head, small tail.
const OK_HEAD_LINES: usize = 200;
const OK_TAIL_LINES: usize = 40;
/// Line budget for a failed command: errors cluster at the tail, so keep more tail.
const FAIL_HEAD_LINES: usize = 40;
const FAIL_TAIL_LINES: usize = 200;

/// Reduce raw combined stdout+stderr for context.
/// `success` = the process exited 0. `command` selects a per-command rule.
pub fn reduce_output(raw: &str, success: bool, command: &str) -> String {
    // With `set_output_keeps_tail`, progress bars that redraw with `\r` keep only each line's
    // final state.
    let stripped = if crate::tool_options::output_keeps_tail() {
        collapse_carriage_returns(&strip_ansi(raw))
    } else {
        strip_ansi(raw)
    };
    let ruled = apply_command_rule(&stripped, command);
    // 7b: mask secrets before the head/tail cap runs, so a secret that would
    // otherwise land in the elided middle is still caught if it happens to
    // survive into the kept head or tail.
    let masked = mask_secrets(&ruled);
    cap_head_tail(&masked, success)
}

/// Root of the host app's own per-session shell-output recovery copies:
/// `<state root>/sessions`. Each session writes
/// under `<root>/<session>/shell-output/`. Never inside a user workspace.
pub fn session_store_root() -> Option<std::path::PathBuf> {
    SESSION_STORE_ROOT
        .get()
        .cloned()
        .or_else(|| Some(rightkit_agent_config::state_root()?.join("sessions")))
}

static SESSION_STORE_ROOT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Keep the sessions' files under `root` instead of the state root: for a host whose database
/// follows the environment's data folder, so that a run's stored output stays with the rest of
/// what it stored. Set once, before the first command; a later call changes nothing.
pub fn set_session_store_root(root: std::path::PathBuf) {
    drop(SESSION_STORE_ROOT.set(root));
}

/// True when `path` canonically resolves inside a `shell-output` recovery
/// directory under the session store (symlink/junction escapes rejected).
pub fn is_shell_output_recovery_path(path: &std::path::Path, session_id: &str) -> bool {
    let Some(root) = session_store_root().and_then(|root| root.canonicalize().ok()) else {
        return false;
    };
    let Ok(canonical) = path.canonicalize() else {
        return false;
    };
    let session_dir = session_store_dir_name(session_id);
    match canonical.strip_prefix(&root) {
        Ok(rest) => {
            let mut parts = rest.components();
            parts
                .next()
                .is_some_and(|c| c.as_os_str() == session_dir.as_str())
                && parts
                    .next()
                    .is_some_and(|c| c.as_os_str() == "shell-output")
                && parts.next().is_some()
        }
        Err(_) => false,
    }
}

/// Directory name under [`session_store_root`] that holds one session's
/// the host app-owned files; only that session may read them back.
pub fn session_store_dir_name(session_id: &str) -> String {
    let dir: String = session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if dir.is_empty() {
        "detached".to_string()
    } else {
        dir
    }
}

/// The full, ANSI-stripped, secret-masked copy of `raw` that is safe to keep
/// durably so omitted output can be recovered after [`reduce_output`].
pub fn recovery_copy(raw: &str) -> String {
    mask_secrets(&strip_ansi(raw))
}

/// True when reduction dropped content the model can no longer see
/// (elided middle, byte ceiling, or a command rule that summarised output).
pub fn reduction_omitted_content(recovery: &str, reduced: &str) -> bool {
    recovery.trim_end().len() > reduced.trim_end().len()
}

/// Keep head+tail lines (failure-aware), then enforce the byte ceiling.
fn cap_head_tail(s: &str, success: bool) -> String {
    let lines: Vec<&str> = s.lines().collect();
    let (head_n, tail_n) = if success {
        (OK_HEAD_LINES, OK_TAIL_LINES)
    } else {
        (FAIL_HEAD_LINES, FAIL_TAIL_LINES)
    };

    let reduced = if lines.len() > head_n + tail_n {
        let elided = lines.len() - head_n - tail_n;
        let mut out = String::with_capacity(s.len().min(MAX_OUTPUT_BYTES));
        for l in &lines[..head_n] {
            out.push_str(l);
            out.push('\n');
        }
        out.push_str(&format!("\n[… {elided} lines elided …]\n\n"));
        for l in &lines[lines.len() - tail_n..] {
            out.push_str(l);
            out.push('\n');
        }
        out
    } else {
        s.to_string()
    };

    cap_bytes(reduced, success)
}

/// Final safety net for pathological single-huge-line output. Char-boundary safe.
/// Success keeps the head; failure keeps the tail (where the error is).
///
/// 7b: the marker states the real original size and cap rather than a bare
/// ellipsis, so the model knows how much it isn't seeing. Kept deliberately
/// compact (not the shared `truncation_marker()` phrasing used elsewhere in
/// this module) because this is the last-resort byte ceiling for a single
/// pathological line and must stay small relative to `MAX_OUTPUT_BYTES`.
fn cap_bytes(s: String, success: bool) -> String {
    if s.len() <= MAX_OUTPUT_BYTES {
        return s;
    }
    let original_bytes = s.len();
    if success && crate::tool_options::output_keeps_tail() {
        // The summary of a build or test run is at the end, so keep the tail too.
        let half = MAX_OUTPUT_BYTES / 2;
        let mut end = half;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        let mut start = s.len() - half;
        while start < s.len() && !s.is_char_boundary(start) {
            start += 1;
        }
        let dropped = start - end;
        let mut out = s[..end].to_string();
        out.push_str(&format!(
            "\n[… {dropped} bytes dropped from the middle; full {original_bytes}B, shown {}B …]\n",
            end + (s.len() - start)
        ));
        out.push_str(&s[start..]);
        out
    } else if success {
        let mut end = MAX_OUTPUT_BYTES;
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        let mut out = s[..end].to_string();
        out.push_str(&format!(
            "\n[full {original_bytes}B, shown {MAX_OUTPUT_BYTES}B]"
        ));
        out
    } else {
        let mut start = s.len() - MAX_OUTPUT_BYTES;
        while start < s.len() && !s.is_char_boundary(start) {
            start += 1;
        }
        let mut out = format!("[full {original_bytes}B, shown {MAX_OUTPUT_BYTES}B]\n");
        out.push_str(&s[start..]);
        out
    }
}

/// Collapse `\r`-overwritten text to the last non-empty segment of each line,
/// so a progress bar does not become one enormous line.
fn collapse_carriage_returns(s: &str) -> String {
    if !s.contains('\r') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    for (i, line) in s.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let line = line.trim_end_matches('\r');
        out.push_str(line.rsplit('\r').find(|seg| !seg.is_empty()).unwrap_or(""));
    }
    out
}

/// Remove ANSI escape sequences (CSI color codes etc.). UTF-8 safe.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            match chars.peek() {
                // CSI: ESC '[' … final byte in 0x40..=0x7e
                Some('[') => {
                    chars.next();
                    while let Some(&nc) = chars.peek() {
                        chars.next();
                        if ('\u{40}'..='\u{7e}').contains(&nc) {
                            break;
                        }
                    }
                }
                // Any other ESC x: drop ESC and the following char.
                Some(_) => {
                    chars.next();
                }
                None => {}
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Executable basename of a command, `.exe` stripped. `""` if empty.
/// Honors a leading-quoted path so a space inside `"C:\Program Files\…"` is kept.
fn argv0(command: &str) -> &str {
    let command = command.trim_start();
    let first = if let Some(rest) = command.strip_prefix(['"', '\'']) {
        let quote = command.as_bytes()[0] as char;
        rest.split(quote).next().unwrap_or(rest)
    } else {
        command.split_whitespace().next().unwrap_or("")
    };
    let base = first.rsplit(['/', '\\']).next().unwrap_or(first);
    base.strip_suffix(".exe").unwrap_or(base)
}

/// Once-per-process host option: the command-aware rules for cargo, pytest and unittest, jest,
/// vitest and tsc, npm and pnpm install, git log, diff and push, and pip. `false` (the default)
/// leaves those commands to the generic head and tail cap exactly as before; only the older
/// `git status` rule stays on. The first call decides; later calls change nothing and return
/// `false`. A host sets it at start-up, before the first tool call.
static COMMAND_AWARE_RULES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Choose whether the command-aware rules run. Returns `false` when a choice was already made.
pub fn set_command_aware_rules(on: bool) -> bool {
    COMMAND_AWARE_RULES.set(on).is_ok()
}

/// Whether the command-aware rules run (`false` until the host turns them on).
pub fn command_aware_rules() -> bool {
    COMMAND_AWARE_RULES.get().copied().unwrap_or(false)
}

/// Commands the rule table knows. One variant per rule function.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CommandKind {
    GitStatus,
    Cargo,
    Pytest,
    Unittest,
    Jest,
    Tsc,
    PackageInstall,
    GitLog,
    GitDiff,
    GitPush,
    Pip,
}

/// Basename of one word, quotes and a `.exe` or `.cmd` suffix removed, lowercased.
fn word_base(word: &str) -> String {
    let word = word.trim_matches(|c| c == '"' || c == '\'');
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let lower = base.to_ascii_lowercase();
    for suffix in [".exe", ".cmd"] {
        if let Some(stripped) = lower.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    lower
}

/// Split a command line at `&&`, `||`, `;` and `|` into simple commands, so `cd app && pnpm test`
/// is read as the `pnpm test` it runs.
fn command_segments(command: &str) -> Vec<&str> {
    command
        .split(['&', '|', ';'])
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .collect()
}

/// Name the rule for one simple command, or `None`.
fn classify_segment(segment: &str) -> Option<CommandKind> {
    let words: Vec<String> = segment.split_whitespace().map(word_base).collect();
    let first = words.first()?.as_str();
    let rest: Vec<&str> = words.iter().skip(1).map(String::as_str).collect();
    let has = |names: &[&str]| rest.iter().any(|w| names.contains(w));
    // A launcher passes the real tool as an argument: `npx jest`, `pnpm exec vitest`,
    // `python -m pytest`, `uv run pytest`.
    let launcher = matches!(
        first,
        "npx" | "pnpx" | "bunx" | "pnpm" | "npm" | "yarn" | "python" | "python3" | "py" | "uv"
    );
    match first {
        "git" => {
            let sub = rest.iter().find(|w| !w.starts_with('-'))?;
            match *sub {
                "status" => Some(CommandKind::GitStatus),
                "log" => Some(CommandKind::GitLog),
                "diff" => Some(CommandKind::GitDiff),
                "push" => Some(CommandKind::GitPush),
                _ => None,
            }
        }
        "cargo" => {
            let sub = rest
                .iter()
                .find(|w| !w.starts_with('-') && !w.starts_with('+'))?;
            matches!(
                *sub,
                "build" | "b" | "check" | "c" | "test" | "t" | "clippy" | "nextest" | "bench"
            )
            .then_some(CommandKind::Cargo)
        }
        "pytest" | "py.test" => Some(CommandKind::Pytest),
        "jest" | "vitest" => Some(CommandKind::Jest),
        "tsc" => Some(CommandKind::Tsc),
        "pip" | "pip3" => has(&["install", "download", "uninstall"]).then_some(CommandKind::Pip),
        _ if launcher => {
            if has(&["pytest", "py.test"]) {
                Some(CommandKind::Pytest)
            } else if has(&["unittest"]) {
                Some(CommandKind::Unittest)
            } else if has(&["jest", "vitest"]) {
                Some(CommandKind::Jest)
            } else if has(&["tsc"]) {
                Some(CommandKind::Tsc)
            } else if has(&["pip", "pip3"]) && has(&["install", "download", "uninstall"]) {
                Some(CommandKind::Pip)
            } else if matches!(first, "npm" | "pnpm" | "yarn")
                && rest
                    .iter()
                    .find(|w| !w.starts_with('-'))
                    .is_some_and(|w| matches!(*w, "install" | "i" | "add" | "ci" | "update"))
            {
                Some(CommandKind::PackageInstall)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Name the rule for a command line. The first simple command that has a rule decides.
fn classify_command(command: &str) -> Option<CommandKind> {
    command_segments(command)
        .into_iter()
        .find_map(classify_segment)
}

/// Whether the rule of this command rewrites lines rather than dropping them: `git status` or
/// `git log` run alone. In a compound command the other parts' output is not theirs to rewrite.
#[doc(hidden)]
pub fn rewrites_output(command: &str) -> bool {
    matches!(
        command_segments(command).as_slice(),
        [only] if matches!(
            classify_segment(only),
            Some(CommandKind::GitStatus | CommandKind::GitLog)
        )
    )
}

/// The lines a known command prints only to show progress; `None` for a command without a rule.
/// Unlike [`reduce_output`] this does not depend on [`set_command_aware_rules`].
#[doc(hidden)]
pub fn progress_noise(command: &str) -> Option<fn(&str) -> bool> {
    Some(match classify_command(command)? {
        CommandKind::Cargo => cargo_noise,
        CommandKind::Pytest => pytest_noise,
        CommandKind::Unittest => unittest_noise,
        CommandKind::Jest => jest_noise,
        CommandKind::PackageInstall => install_noise,
        CommandKind::GitPush => git_push_noise,
        CommandKind::Pip => pip_noise,
        CommandKind::GitStatus | CommandKind::GitLog | CommandKind::GitDiff | CommandKind::Tsc => {
            return None
        }
    })
}

/// Per-command noise rule. Compiled-in; one arm per command worth special-casing. The `git status`
/// rule always runs; every other rule runs only once the host has turned on
/// [`set_command_aware_rules`]. No rule removes a line that names a failure: failing test names,
/// error and warning locations and result summaries pass through unchanged, and a line carrying
/// `FAILED` or `panicked` is never dropped. The process exit status is not part of the text; the
/// caller reports it. The handle of the full output is appended by the caller whenever a rule
/// dropped or collapsed anything.
#[doc(hidden)]
pub fn apply_command_rule(s: &str, command: &str) -> String {
    let lower = command.to_ascii_lowercase();
    if argv0(command) == "git" && lower.contains(" status") {
        return git_status_reduce(s);
    }
    if !command_aware_rules() {
        return s.to_string();
    }
    let reduced = match classify_command(command) {
        Some(CommandKind::GitStatus) => git_status_reduce(s),
        Some(CommandKind::Cargo) => drop_lines(s, "build and passing-test", cargo_noise),
        Some(CommandKind::Pytest) => drop_lines(s, "progress", pytest_noise),
        Some(CommandKind::Unittest) => drop_lines(s, "progress", unittest_noise),
        Some(CommandKind::Jest) => drop_lines(s, "passing-test", jest_noise),
        Some(CommandKind::Tsc) => s.to_string(),
        Some(CommandKind::PackageInstall) => drop_lines(s, "install progress", install_noise),
        Some(CommandKind::GitLog) => git_log_reduce(s),
        Some(CommandKind::GitDiff) => drop_lines(s, "index", git_diff_noise),
        Some(CommandKind::GitPush) => drop_lines(s, "transfer progress", git_push_noise),
        Some(CommandKind::Pip) => drop_lines(s, "download and build progress", pip_noise),
        // An unrecognised command keeps every line, but a run of three or more identical lines
        // (a progress tick, a retry loop) still folds into one line and its count. Output with no
        // such run is returned byte for byte.
        None if has_repeat_run(s) => return collapse_repeats(s),
        None => return s.to_string(),
    };
    collapse_repeats(&reduced)
}

/// Drop every line `noise` names (never one that carries `FAILED` or `panicked`) and say how many
/// went, at the top of the result. Lines outside the predicate pass through byte for byte.
fn drop_lines(s: &str, label: &str, noise: fn(&str) -> bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut dropped = 0usize;
    for line in s.lines() {
        if noise(line) && !line.contains("FAILED") && !line.contains("panicked") {
            dropped += 1;
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if dropped == 0 {
        return out;
    }
    format!("[{dropped} {label} lines omitted]\n{out}")
}

/// Whether `s` holds a run of three or more identical non-blank lines.
fn has_repeat_run(s: &str) -> bool {
    let mut previous: Option<&str> = None;
    let mut run = 0usize;
    for line in s.lines() {
        if previous == Some(line) {
            run += 1;
        } else {
            previous = Some(line);
            run = 1;
        }
        if run >= 3 && !line.trim().is_empty() {
            return true;
        }
    }
    false
}

/// Fold a run of three or more identical non-blank lines into the line and a count.
fn collapse_repeats(s: &str) -> String {
    let lines: Vec<&str> = s.lines().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < lines.len() {
        let mut j = i + 1;
        while j < lines.len() && lines[j] == lines[i] {
            j += 1;
        }
        let run = j - i;
        out.push_str(lines[i]);
        if run >= 3 && !lines[i].trim().is_empty() {
            out.push_str(&format!("  [repeated {run} times]\n"));
        } else {
            out.push('\n');
            for line in &lines[i + 1..j] {
                out.push_str(line);
                out.push('\n');
            }
        }
        i = j;
    }
    out
}

/// cargo build, check, test, clippy: per-crate progress and one line per passing test. Warnings,
/// errors, `-->` locations, `FAILED` tests and the result summary all stay.
fn cargo_noise(line: &str) -> bool {
    let t = line.trim_start();
    const PROGRESS: &[&str] = &[
        "Compiling ",
        "Checking ",
        "Downloading ",
        "Downloaded ",
        "Fresh ",
        "Updating ",
        "Locking ",
        "Blocking ",
        "Adding ",
        "Documenting ",
        "Unpacking ",
    ];
    PROGRESS.iter().any(|p| t.starts_with(p)) || (t.starts_with("test ") && t.ends_with(" ... ok"))
}

/// True for a word made only of pytest result marks (`.`, `s`, `x`, `X`).
fn is_pytest_marks(word: &str) -> bool {
    !word.is_empty() && word.chars().all(|c| matches!(c, '.' | 's' | 'x' | 'X'))
}

/// True for a `[ 10%]` percentage, which split on spaces is `[` and `10%]` or one word `[10%]`.
fn is_pytest_percent(word: &str) -> bool {
    word == "["
        || word
            .strip_suffix("%]")
            .map(|rest| {
                rest.trim_start_matches('[')
                    .chars()
                    .all(|c| c.is_ascii_digit())
            })
            .unwrap_or(false)
}

/// pytest: the session header, and progress lines holding only passes, skips and expected
/// failures (`tests/a.py ....  [ 40%]`). A line with an `F` or `E` mark is not noise, and neither
/// is a line that gives a test name with a non-passing verdict.
fn pytest_noise(line: &str) -> bool {
    let t = line.trim_start();
    const HEADER: &[&str] = &[
        "platform ",
        "rootdir:",
        "plugins:",
        "cachedir:",
        "configfile:",
        "collecting ",
        "hypothesis profile",
    ];
    if HEADER.iter().any(|p| t.starts_with(p)) {
        return true;
    }
    // `-v`: `tests/a.py::test_x PASSED  [ 5%]`.
    let trimmed = t.trim_end();
    let verdict = match trimmed.rfind('[') {
        Some(at) if trimmed.ends_with("%]") => trimmed[..at].trim_end(),
        _ => trimmed,
    };
    if t.contains("::") && verdict.ends_with(" PASSED") {
        return true;
    }
    let mut words = t.split_whitespace();
    let Some(first) = words.next() else {
        return false;
    };
    let mut marks = is_pytest_marks(first);
    if !marks && !(first.contains(".py") && !first.contains("::")) {
        return false;
    }
    for word in words {
        if is_pytest_marks(word) {
            marks = true;
        } else if !is_pytest_percent(word) {
            return false;
        }
    }
    marks
}

/// unittest: a line of nothing but dots (one per passing test).
fn unittest_noise(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty() && t.chars().all(|c| c == '.')
}

/// jest and vitest: a passing suite (`PASS file`) or passing test (a check mark, then the name).
/// `FAIL`, `●`, `✕` and `×` lines, the diff under them and the totals stay.
fn jest_noise(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("PASS ")
        || t.starts_with('\u{2713}')
        || t.starts_with('\u{2714}')
        || t.starts_with('\u{221a}')
}

/// npm and pnpm install: progress counters and fetch chatter. Added counts, audit lines and every
/// `WARN` or `ERR` line stay.
fn install_noise(line: &str) -> bool {
    let t = line.trim_start();
    if t.starts_with("Progress:")
        || t.starts_with("Packages: +")
        || t.starts_with("npm http fetch")
        || t.starts_with("npm http cache")
        || t.starts_with("npm timing")
        || t.starts_with("Downloading ")
    {
        return true;
    }
    // pnpm's `++++----` bar.
    t.len() >= 3 && t.chars().all(|c| c == '+' || c == '-')
}

/// git diff: the `index <old>..<new> <mode>` line of each file. File headers, hunks and changed
/// lines all stay.
fn git_diff_noise(line: &str) -> bool {
    line.starts_with("index ") && line.contains("..")
}

/// git push: object-transfer counters. The ref update lines, `rejected`, `error:` and `hint:` stay.
fn git_push_noise(line: &str) -> bool {
    let t = line.trim_start();
    const PROGRESS: &[&str] = &[
        "Enumerating objects:",
        "Counting objects:",
        "Compressing objects:",
        "Writing objects:",
        "Delta compression using",
        "Total ",
        "Resolving deltas:",
        "remote: Enumerating objects:",
        "remote: Counting objects:",
        "remote: Compressing objects:",
        "remote: Total ",
        "remote: Resolving deltas:",
    ];
    PROGRESS.iter().any(|p| t.starts_with(p))
}

/// pip: collection, download and build chatter and progress bars. `ERROR`, `WARNING`, resolver
/// conflicts and `Successfully installed` stay.
fn pip_noise(line: &str) -> bool {
    let t = line.trim_start();
    const PROGRESS: &[&str] = &[
        "Collecting ",
        "Downloading ",
        "Using cached ",
        "Obtaining ",
        "Preparing metadata",
        "Installing build dependencies",
        "Getting requirements to build",
        "Building wheel",
        "Created wheel",
        "Stored in directory",
        "Installing collected packages",
        "Requirement already satisfied",
    ];
    PROGRESS.iter().any(|p| t.starts_with(p)) || t.contains('\u{2501}') || t.contains('\u{2588}')
}

/// git log: shorten each 40-character commit id to 12 and drop the `Date:` line. Author, merge,
/// subject and body lines stay, and runs of blank lines fold to one.
fn git_log_reduce(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank_run = false;
    for line in s.lines() {
        if line.starts_with("Date:") {
            continue;
        }
        if line.trim().is_empty() {
            if !blank_run {
                out.push('\n');
            }
            blank_run = true;
            continue;
        }
        blank_run = false;
        match line.strip_prefix("commit ") {
            Some(rest) => {
                let id_len = rest
                    .find(|c: char| !c.is_ascii_hexdigit())
                    .unwrap_or(rest.len());
                if id_len >= 40 {
                    out.push_str("commit ");
                    out.push_str(&rest[..12]);
                    out.push_str(&rest[id_len..]);
                } else {
                    out.push_str(line);
                }
            }
            None => out.push_str(line),
        }
        out.push('\n');
    }
    out
}

/// Drop `git status` advice + branch-tracking boilerplate; keep the file lines.
fn git_status_reduce(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for line in s.lines() {
        let t = line.trim_start();
        if t.starts_with("(use \"git") || t.starts_with("(use 'git") {
            continue;
        }
        if line.starts_with("On branch ") || line.starts_with("Your branch is ") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

// ---------------------------------------------------------------------------
// Lane 7 — per-tool-result bounding: secret masking, explicit truncation
// markers, and exempt-tool classes.
//
// This module stays pure (no I/O, no session state) so every owning tool file
// can call it deterministically. Spill-to-disk + content-addressed retrieval
// already exists centrally (`engine::tool_result_store::ToolResultStore`,
// wired in `engine_tool_dispatch.rs`) — that is 7a's storage half, and it is
// outside this lane (engine crate, not tools crate). What belongs here is
// what runs BEFORE that generic externalization sees the text: masking
// secrets, and stating real numbers in truncation markers instead of a bare
// ellipsis.
//
// Rolling age-based decay of stale observations was removed rather than
// wired: its only correct enforcement point is the wire-projection pipeline
// in the engine crate, where turn age and obligation classification are
// known, and every result old enough to decay is already replaced wholesale
// by the compaction-time observation masker. A size/age predicate here had
// no production caller; dead policy reads as implemented policy.

/// Placeholder substituted for a detected secret span.
pub const SECRET_MASK: &str = "[REDACTED]";

/// Tool classes exempt from masking regardless of size or age.
///
/// Mirrors gemini-cli's skill-activation / plan-mode / ask-user exemptions:
/// these are short, structural, control-flow tool calls whose value is in
/// being fully visible, not in their byte count — spilling them to disk would
/// break the agent's ability to see what it just decided.
///
/// This is THE canonical list. `engine::compaction_tuning` consumes it via
/// [`is_exempt_tool`] so there is exactly one definition of the exempt class;
/// do not fork a second copy at a call site.
pub const EXEMPT_TOOL_CLASSES: &[&str] = &[
    "ask_user",
    "exit_plan_mode",
    // The skill tool registers as `invoke_skill` (audit C5); the old class
    // name stays so callers that still pass it keep matching.
    "invoke_skill",
    "skill_tool",
    "plugin_tool",
    "todo_write",
];

/// True if `tool_name` is exempt from masking regardless of age or size.
pub fn is_exempt_tool(tool_name: &str) -> bool {
    EXEMPT_TOOL_CLASSES.contains(&tool_name)
}

/// State the real numbers instead of a bare ellipsis (7b): callers append
/// this after their own truncation so the model knows exactly how much it is
/// not seeing and why.
pub fn truncation_marker(original_bytes: usize, cap_bytes: usize) -> String {
    format!("[{original_bytes} bytes total, capped at {cap_bytes} bytes]")
}

/// Mask secrets and cap size for output arriving from outside our own tools.
///
/// Native tools each apply masking and capping at their own call site, where
/// they can shape output knowingly. Output from a third party -- an MCP server,
/// most notably -- has no such call site, and skipping this step means an
/// upstream server's response reaches the model with secrets intact and no size
/// bound at all. Uniformity here is not tidiness: it is the difference between
/// a redacted key and a leaked one.
///
/// Applied unconditionally by origin, never by trust level. A server being
/// configured by the user says nothing about whether its *output* is safe --
/// it may be relaying a file, a log, or an HTTP response it did not author.
pub fn bound_foreign_output(content: &str) -> String {
    let masked = mask_secrets(content);
    if masked.len() <= MAX_OUTPUT_BYTES {
        return masked;
    }
    let original_bytes = masked.len();
    let mut end = MAX_OUTPUT_BYTES;
    while end > 0 && !masked.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = masked[..end].to_string();
    out.push('\n');
    out.push_str(&truncation_marker(original_bytes, MAX_OUTPUT_BYTES));
    out
}

/// Redact secret-shaped spans before the model sees output (7b). Pure,
/// line-oriented, conservative: false positives (over-masking) are cheap,
/// false negatives (a leaked key) are not.
///
/// Covers: common vendor token prefixes (`sk-`, the GitHub `gh*_` and fine-grained prefixes,
/// `AKIA`/`ASIA` AWS access key ids, `AIza` Google API keys, Slack `xox` prefixed
/// tokens), `Authorization: Bearer <token>` / `Basic <token>` headers, and
/// `key`/`token`/`secret`/`password`/`api_key`-style `name = value` /
/// `name: value` / `name=value` assignments whose value looks opaque (no
/// spaces, 8+ chars).
pub fn mask_secrets(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, line) in s.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&mask_secrets_in_line(line));
    }
    out
}

/// Whether `value` holds a credential of a known shape: a vendor token, an authorization header, a
/// private key or a URL with a password. A URL with a user name alone does not count.
#[doc(hidden)]
pub fn holds_known_credential(value: &str) -> bool {
    let url_password = value.split("://").skip(1).any(|rest| {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        authority
            .rsplit_once('@')
            .and_then(|(user, _)| user.split_once(':'))
            .is_some_and(|(_, password)| !password.is_empty())
    });
    url_password
        || (value.contains("-----BEGIN ") && value.contains("PRIVATE KEY"))
        || value
            .lines()
            .any(|line| mask_prefixed_tokens(line) != line || mask_auth_headers(line) != line)
}

fn mask_secrets_in_line(line: &str) -> String {
    let masked = mask_prefixed_tokens(line);
    let masked = mask_auth_headers(&masked);
    let masked = mask_url_userinfo(&masked);
    mask_kv_secrets(&masked)
}

/// `scheme://user:password@host` → `scheme://user:***@host`; a lone
/// `scheme://token@host` userinfo is masked whole.
fn mask_url_userinfo(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(pos) = rest.find("://") {
        let authority_start = pos + 3;
        out.push_str(&rest[..authority_start]);
        let after = &rest[authority_start..];
        let authority_end = after
            .find(|c: char| {
                c == '/' || c == '?' || c == '#' || c.is_whitespace() || c == '"' || c == '\''
            })
            .unwrap_or(after.len());
        let authority = &after[..authority_end];
        match authority.rfind('@') {
            Some(at) => {
                let userinfo = &authority[..at];
                match userinfo.find(':') {
                    Some(colon) => {
                        out.push_str(&userinfo[..=colon]);
                        out.push_str("***");
                    }
                    None => out.push_str("***"),
                }
                out.push_str(&authority[at..]);
            }
            None => out.push_str(authority),
        }
        rest = &after[authority_end..];
    }
    out.push_str(rest);
    out
}

/// Vendor tokens identifiable by a fixed prefix, followed by opaque chars.
fn mask_prefixed_tokens(line: &str) -> String {
    const PREFIXES: &[&str] = &[
        "sk-",
        concat!("gh", "p_"),
        concat!("gh", "o_"),
        concat!("gh", "s_"),
        concat!("github", "_pat_"),
        "AKIA",
        "ASIA",
        "AIza",
        concat!("xo", "xb-"),
        concat!("xo", "xa-"),
        concat!("xo", "xp-"),
        "xoxr-",
        "xoxs-",
    ];
    let mut out = String::with_capacity(line.len());
    let bytes = line.as_bytes();
    let mut i = 0;
    'outer: while i < bytes.len() {
        for prefix in PREFIXES {
            // Short lowercase prefixes ("sk-") occur inside ordinary words such as
            // "task-shell-out" or "risk-assessment"; a real key starts at a token boundary.
            let at_word_start =
                i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if line[i..].starts_with(prefix) && (*prefix != "sk-" || at_word_start) {
                let start = i;
                let mut end = i + prefix.len();
                while end < bytes.len() && is_token_byte(bytes[end]) {
                    end += 1;
                }
                // Require a token of meaningful length beyond the prefix so we
                // don't mask a bare mention of e.g. "sk-" in prose.
                if end - start >= prefix.len() + 8 {
                    out.push_str(SECRET_MASK);
                    i = end;
                    continue 'outer;
                }
            }
        }
        // Push one char (char-boundary safe).
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.' || b == b'/' || b == b'='
}

/// `Authorization: Bearer <token>` / `Authorization: Basic <token>` headers.
fn mask_auth_headers(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let Some(header_at) = lower.find("authorization:") else {
        return line.to_string();
    };
    let after_colon = header_at + "authorization:".len();
    let rest = &line[after_colon..];
    let trimmed = rest.trim_start();
    let leading_ws = rest.len() - trimmed.len();
    for scheme in ["Bearer ", "Basic ", "Token "] {
        if trimmed.len() >= scheme.len() && trimmed[..scheme.len()].eq_ignore_ascii_case(scheme) {
            let value_start = after_colon + leading_ws + scheme.len();
            return format!("{}{}", &line[..value_start], SECRET_MASK);
        }
    }
    line.to_string()
}

/// `key`/`token`/`secret`/`password`/`api_key`-style assignments with an
/// opaque-looking value (`name = value`, `name: value`, `name=value`). Every such
/// assignment on the line is masked, in one forward pass per name.
fn mask_kv_secrets(line: &str) -> String {
    const SENSITIVE_NAMES: &[&str] = &[
        "key",
        "api_key",
        "apikey",
        "token",
        "secret",
        "password",
        "passwd",
        "access_key",
        "private_key",
    ];
    const QUOTES: [char; 2] = ['"', '\''];
    let mut line = line.to_string();
    let mut lower = line.to_ascii_lowercase();
    for name in SENSITIVE_NAMES {
        // Only ever moves forward, and the mask holds no name, so this ends.
        let mut search_from = 0;
        while let Some(rel) = lower[search_from..].find(name) {
            let name_start = search_from + rel;
            let name_end = name_start + name.len();
            search_from = name_end;
            // The name must not sit inside a longer word. `_` before it is a prefix (`DB_PASSWORD`).
            let name_boundary_ok = line
                .as_bytes()
                .get(name_start.wrapping_sub(1))
                .is_none_or(|b| !b.is_ascii_alphanumeric())
                && line
                    .as_bytes()
                    .get(name_end)
                    .is_none_or(|b| !(b.is_ascii_alphanumeric() || *b == b'_'));
            if !name_boundary_ok {
                continue;
            }
            // A quoted bare `key` is an object key such as `"key": "PROJ-1234"`, not a secret's name.
            let quoted_name = matches!(
                line.as_bytes().get(name_start.wrapping_sub(1)),
                Some(b'"' | b'\'')
            ) && matches!(line.as_bytes().get(name_end), Some(b'"' | b'\''));
            if *name == "key" && quoted_name {
                continue;
            }
            // A quoted key (`"api_key": "..."`) closes its quote before the separator.
            let after = line[name_end..].trim_start_matches(QUOTES).trim_start();
            let Some(after_sep) = after.strip_prefix([':', '=']) else {
                continue;
            };
            let value_region = after_sep.trim_start();
            let raw = value_region
                .split(|c: char| c.is_ascii_whitespace())
                .next()
                .unwrap_or_default();
            // The closing quote, comma and brackets of a JSON pair are not part of the value.
            let punctuation = |c: char| matches!(c, '"' | '\'' | ',' | '}' | ']');
            // Skip only a whole mask: text left behind it is still the secret.
            let masked = raw.trim_start_matches(QUOTES).strip_prefix(SECRET_MASK);
            if masked.is_some_and(|rest| rest.trim_matches(punctuation).is_empty()) {
                continue;
            }
            if is_assigned_code(&line, name_start, name, value_region) {
                continue;
            }
            let value = raw.trim_matches(punctuation);
            // A closing bracket counts toward the length, so a 7-byte secret before `}` is masked.
            if !value.is_empty() && raw.trim_matches(['"', '\'', ',']).len() >= 8 {
                let start = line.len() - value_region.len()
                    + (raw.len() - raw.trim_start_matches(punctuation).len());
                let end = start + value.len();
                line.replace_range(start..end, SECRET_MASK);
                lower.replace_range(start..end, SECRET_MASK);
            }
        }
    }
    line
}

/// Whether the value after the name at `name_start` is source code: see
/// [`rightkit_agent_engine_protocol::secret_scan::is_code_expression`]. A bare `key` is mostly a
/// sort key or a map key, so a tuple or a snake_case name after it is code as well.
fn is_assigned_code(line: &str, name_start: usize, name: &str, value: &str) -> bool {
    use rightkit_agent_engine_protocol::secret_scan::is_code_expression;
    let part = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    let head = &line[..name_start];
    let prefix = &head[head.trim_end_matches(part).len()..];
    let full = &line[name_start - prefix.len()..name_start + name.len()];
    let after_name = &line[name_start + name.len()..];
    let separator = &after_name[..after_name.find(value).unwrap_or(0)];
    if is_code_expression(full, value)
        || (separator.contains(':')
            && full.bytes().any(|b| b.is_ascii_lowercase())
            && rightkit_agent_engine_protocol::secret_scan::is_type_annotation(value))
    {
        return true;
    }
    if full != "key" || value.contains(['"', '\'', '`']) {
        return false;
    }
    let word = value
        .trim_start_matches('(')
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.')))
        .next()
        .unwrap_or_default();
    let tuple = value.starts_with('(') && value.contains(',');
    let plain = !word.is_empty() && !word.bytes().any(|b| b.is_ascii_digit());
    plain && (tuple || word.contains(['_', '.']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_after_a_secret_sounding_name_is_not_masked() {
        for code in [
            "items = sorted(items, key=order_by_id)",
            "sorted(tags, key=self._endtags.get, reverse=True)",
            "        key = (original, ambiguous)",
            "        token = re.escape(token)",
            "    token: Option<String>,",
            "fn parse2(self, tokens: TokenStream) -> Result<Self::Output>;",
            "fn sign(message: &[u8], private_key: &PrivateKey) -> Signature {",
        ] {
            assert_eq!(mask_secrets(code), code);
        }
        for (text, secret) in [
            ("key=abcdefgh12345678", "abcdefgh"),
            ("key: correcthorsebattery", "correcthorse"),
            ("API_KEY=some_long_value", "some_long_value"),
            ("signing_key = some_long_value", "some_long_value"),
            ("password=Summer(2024)", "2024"),
            ("token = decrypt(\"fakevalue1234\")", "fakevalue1234"),
        ] {
            assert!(!mask_secrets(text).contains(secret), "{text}");
        }
    }

    #[test]
    fn a_masked_value_is_not_masked_again() {
        assert_eq!(
            mask_secrets(r#"{"password": "hunter2value"}"#),
            r#"{"password": "[REDACTED]"}"#
        );
        assert_eq!(
            mask_secrets("token=[REDACTED] password=REDACTED"),
            "token=[REDACTED] password=[REDACTED]"
        );
        assert_eq!(
            mask_secrets("secret=[REDACTED]:wJalrXUtnFEMI"),
            "secret=[REDACTED]"
        );
        assert_eq!(
            mask_secrets("{user=bob, password=hunter2}"),
            "{user=bob, password=[REDACTED]}"
        );
    }

    #[test]
    fn url_userinfo_is_masked() {
        assert_eq!(
            mask_secrets("https://user:hunter2value@example.invalid/x.git"),
            "https://user:***@example.invalid/x.git"
        );
        assert_eq!(mask_secrets("https://tok@h/x"), "https://***@h/x");
        assert_eq!(
            mask_secrets("see https://example.com/a@b"),
            "see https://example.com/a@b"
        );
    }

    #[test]
    fn failure_keeps_tail_where_error_lives() {
        // 5000 lines of progress noise, then the real error on the last line.
        let mut raw = String::new();
        for i in 0..5000 {
            raw.push_str(&format!("compiling unit {i}\n"));
        }
        raw.push_str("error[E0599]: no method named `boom` found\n");

        let reduced = reduce_output(&raw, false, "cargo build");
        assert!(
            reduced.contains("error[E0599]: no method named `boom`"),
            "the tail error must survive on failure; got:\n{reduced}"
        );
        assert!(reduced.contains("lines elided"), "middle should be elided");
    }

    #[test]
    fn success_small_output_is_verbatim() {
        let raw = "hello\nworld\n";
        // Under the line budget → returned unchanged.
        assert_eq!(reduce_output(raw, true, "echo hi"), raw);
    }

    #[test]
    fn byte_cap_is_utf8_safe_no_panic() {
        // One giant line of multibyte chars, larger than the byte ceiling.
        let raw = "✓".repeat(60 * 1024); // 3 bytes each → ~180 KB, single line
        let reduced = reduce_output(&raw, true, "cat big.txt");
        assert!(
            reduced.len() <= MAX_OUTPUT_BYTES + 32,
            "must respect the ceiling"
        );
        // If we sliced mid-char this line would have panicked already.
        assert!(reduced.starts_with('✓'));
    }

    #[test]
    fn strip_ansi_removes_color_codes() {
        let raw = "\u{1b}[31mred\u{1b}[0m and \u{1b}[1;32mgreen\u{1b}[0m";
        assert_eq!(strip_ansi(raw), "red and green");
    }

    #[test]
    fn git_status_drops_advice_and_branch_lines() {
        let raw = "On branch main\n\
                   Your branch is up to date with 'origin/main'.\n\
                   Changes not staged for commit:\n\
                   \t(use \"git add <file>...\" to update what will be committed)\n\
                   \tmodified:   src/lib.rs\n";
        let out = git_status_reduce(raw);
        assert!(!out.contains("On branch"), "branch line dropped");
        assert!(!out.contains("(use \"git add"), "advice line dropped");
        assert!(out.contains("modified:   src/lib.rs"), "file line kept");
    }

    #[test]
    fn argv0_basename_and_exe() {
        assert_eq!(argv0("git status"), "git");
        assert_eq!(
            argv0("\"C:\\Program Files\\Git\\bin\\git.exe\" status"),
            "git"
        );
        assert_eq!(argv0("C:\\tools\\git.exe status"), "git");
        assert_eq!(argv0("/usr/bin/cargo build"), "cargo");
        assert_eq!(argv0(""), "");
    }

    #[test]
    fn byte_cap_marker_states_original_size_and_cap() {
        let raw = "x".repeat(60 * 1024);
        let reduced = reduce_output(&raw, true, "cat big.txt");
        assert!(
            reduced.contains(&format!("full {}B", 60 * 1024)),
            "marker must state the original size; got:\n{}",
            &reduced[reduced.len().saturating_sub(80)..]
        );
        assert!(
            reduced.contains(&format!("shown {MAX_OUTPUT_BYTES}B")),
            "marker must state the cap explicitly, not a bare ellipsis"
        );
    }

    #[test]
    fn mask_secrets_redacts_prefixed_vendor_tokens() {
        let raw = concat!("token is sk", "-abcdefghijklmnopqrstuvwx and that's it");
        let masked = mask_secrets(raw);
        assert!(masked.contains(SECRET_MASK));
        assert!(!masked.contains(concat!("sk", "-abcdefghijklmnopqrstuvwx")));
    }

    #[test]
    fn mask_secrets_redacts_key_value_assignments() {
        let raw = concat!("API_KEY=sk", "_live_51Hxyzabc123456789 request sent");
        let masked = mask_secrets(raw);
        assert!(masked.contains(SECRET_MASK), "got: {masked}");
        assert!(!masked.contains(concat!("sk", "_live_51Hxyzabc123456789")));
    }

    #[test]
    fn mask_secrets_redacts_bearer_auth_header() {
        let raw = "Authorization: Bearer abcdefghijklmnop.qrstuvwxyz0123";
        let masked = mask_secrets(raw);
        assert!(masked.starts_with("Authorization: Bearer "));
        assert!(masked.ends_with(SECRET_MASK));
        assert!(!masked.contains("abcdefghijklmnop"));
    }

    #[test]
    fn quoted_json_keys_and_prefixed_names_are_masked() {
        let json = concat!("{\"api_key\": \"hunter2", "value\"}");
        let masked = mask_secrets(json);
        assert!(
            !masked.contains(concat!("hunter2", "value")),
            "got: {masked}"
        );
        assert!(masked.contains(SECRET_MASK), "got: {masked}");
        let env = concat!("DB_PASSWORD=hunter2", "value");
        let masked = mask_secrets(env);
        assert!(
            !masked.contains(concat!("hunter2", "value")),
            "got: {masked}"
        );
    }

    #[test]
    fn every_secret_on_a_line_is_masked() {
        let raw = concat!(
            "{\"password\": \"hunter2",
            "value\", \"token\": \"abcd1234",
            "efgh\"}"
        );
        let masked = mask_secrets(raw);
        assert!(
            !masked.contains(concat!("hunter2", "value")),
            "got: {masked}"
        );
        assert!(
            !masked.contains(concat!("abcd1234", "efgh")),
            "got: {masked}"
        );
    }

    #[test]
    fn a_quoted_object_key_with_an_issue_id_is_kept() {
        let raw = "{\"key\": \"PROJ-1234\", \"name\": \"ordinary\"}";
        assert_eq!(mask_secrets(raw), raw);
    }

    #[test]
    fn prose_with_key_and_password_words_is_not_masked() {
        let raw = "Hit the key to continue; the password policy changed";
        assert_eq!(mask_secrets(raw), raw);
    }

    #[test]
    fn mask_secrets_leaves_ordinary_text_untouched() {
        let raw = "line one\nkey milestone reached\nshort key: ab\n";
        assert_eq!(mask_secrets(raw), raw);
    }

    #[test]
    fn foreign_output_is_masked_for_secrets() {
        let leaked = concat!(
            "config loaded\nAUTH_TOKEN = sk",
            "-abcdefghijklmnopqrstuvwxyz123456\ndone"
        );
        let out = bound_foreign_output(leaked);
        assert!(
            !out.contains(concat!("sk", "-abcdefghijklmnopqrstuvwxyz123456")),
            "a secret survived an MCP-shaped response: {out}"
        );
        assert!(out.contains(SECRET_MASK));
    }

    #[test]
    fn foreign_output_is_capped_with_an_explicit_marker() {
        let huge = "a".repeat(MAX_OUTPUT_BYTES * 2);
        let out = bound_foreign_output(&huge);
        assert!(out.len() < huge.len());
        assert!(
            out.contains(&format!("{} bytes total", MAX_OUTPUT_BYTES * 2)),
            "cap marker should state the original size"
        );
    }

    /// Truncation must not split a multi-byte character, which would emit
    /// invalid UTF-8 into the transcript.
    #[test]
    fn capping_respects_character_boundaries() {
        let wide = "日".repeat(MAX_OUTPUT_BYTES);
        let out = bound_foreign_output(&wide);
        assert!(std::str::from_utf8(out.as_bytes()).is_ok());
    }

    /// CR-32: there must be exactly one secret-masking implementation.
    /// `bound_foreign_output` is not a second masker — below the byte cap it
    /// IS `mask_secrets`, byte for byte, so MCP output and built-in output
    /// are redacted by the same function. If this equality ever breaks, a
    /// second masking implementation has been forked.
    #[test]
    fn foreign_output_below_the_cap_is_exactly_mask_secrets() {
        let cases = [
            "plain text",
            concat!("token is gh", "p_abcdefghijklmnopqrstuvwxyz123456 end"),
            "Authorization: Basic dXNlcjpwYXNzd29yZDEyMzQ=\nsecond line",
            "password = hunter2hunter2",
        ];
        for case in cases {
            assert_eq!(bound_foreign_output(case), mask_secrets(case));
        }
    }

    /// P1-6: exempt class bypasses size decay only, never secret masking.
    /// An exempt tool's output must still be redacted before the model sees
    /// it — otherwise a control-flow tool relaying a log would leak a key.
    #[test]
    fn exempt_tool_bypasses_size_decay_but_not_secret_masking() {
        let secret = concat!(
            "ask_user payload sk",
            "-abcdefghijklmnopqrstuvwxyz123456 tail"
        );
        let masked = mask_secrets(secret);
        assert!(
            masked.contains(SECRET_MASK),
            "secret must be masked even for exempt class"
        );
        assert!(!masked.contains(concat!("sk", "-abcdefghijklmnopqrstuvwxyz123456")));
        // Exempt check itself: the canonical list contains ask_user etc.,
        // but not a normal tool — proves the bypass is scoped.
        assert!(is_exempt_tool("ask_user"));
        assert!(!is_exempt_tool("read_file"));
    }

    /// P1-6: MCP and built-ins must enter identical observation policy —
    /// `reduce_output` (built-in shell path) and `bound_foreign_output`
    /// (MCP path) both mask via the same `mask_secrets` central.
    #[test]
    fn builtin_and_mcp_paths_share_identical_secret_masking_observation() {
        let leaked = concat!("gh", "p_abcdefghijklmnopqrstuvwxyz123456");
        // Built-in path
        let builtin = reduce_output(leaked, true, "echo hi");
        assert!(!builtin.contains(leaked), "built-in path must mask");
        assert!(builtin.contains(SECRET_MASK));
        // MCP path
        let mcp = bound_foreign_output(leaked);
        assert!(!mcp.contains(leaked), "MCP path must mask identically");
        assert!(mcp.contains(SECRET_MASK));
        // Both contain same placeholder, proving single implementation
        assert_eq!(
            mask_secrets(leaked),
            bound_foreign_output(leaked),
            "both paths must be exactly mask_secrets below cap"
        );
    }
}
