//! Blueprint hook engine: the mode switch, the shell classifier and `grep` rewrite, the
//! permission-inheritance rule, the escape hatch, the decision log with its measures, the
//! coalesced bounded post-edit sync, and the managed-mode qualification gate.
//!
//! A hook is a one-shot process. Every durable fact therefore lives in small files under one
//! directory ([`HookDirs`]): the requested mode, the decision log, the sync claims and the
//! qualification record. Every entry point fails open: a missing graph, malformed input, a missed
//! deadline or a panic yields no output, and the caller exits 0.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Component, Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use xxhash_rust::xxh3::xxh3_128;

/// Deadline for a hook that runs before a tool call.
pub const PRE_TOOL_DEADLINE_MS: u64 = 250;
/// Deadline for the silent refresh after an edit.
pub const POST_EDIT_DEADLINE_MS: u64 = 3_000;
/// Edits to one file inside this window merge into one refresh.
pub const COALESCE_WINDOW_MS: u64 = 150;
/// The same command again inside this window runs raw and is logged as escaped.
pub const ESCAPE_WINDOW_MS: u64 = 120_000;
/// Hook p95 budget, process starts included, that managed mode must stay within.
pub const HOOK_P95_BUDGET_MS: u64 = 30;
/// Membrane's limit on `additionalContext`.
pub const ADDITIONAL_CONTEXT_CAP_CHARS: usize = 10_000;

const LOG_MAX_BYTES: u64 = 8 * 1024 * 1024;
const LOG_TAIL_BYTES: u64 = 256 * 1024;
const MAX_SYNC_PASSES: u32 = 2;
const GREP_MULTI_RULE: &str = "grep-multi";

/// How a hook behaves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Exits 0 with no output.
    #[default]
    Off,
    /// Logs the decision it would have made, emits nothing and refreshes the edited file.
    Shadow,
    /// Rewrites and annotates; reachable only through a passing qualification.
    Managed,
}

impl Mode {
    /// Parses `off`, `shadow` or `managed`.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim() {
            "off" => Some(Self::Off),
            "shadow" => Some(Self::Shadow),
            "managed" => Some(Self::Managed),
            _ => None,
        }
    }

    /// The wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Shadow => "shadow",
            Self::Managed => "managed",
        }
    }
}

/// The harness that called the hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Wire {
    /// Claude Code.
    Claude,
    /// Codex.
    Codex,
}

impl Wire {
    /// Parses `claude` or `codex`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }

    /// The wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }
}

/// The event a plugin entry names with `--event`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Startup, resume, clear or compact.
    SessionStart,
    /// A prompt was submitted.
    PromptSubmit,
    /// Before a Bash command.
    PreBash,
    /// Before a file read.
    PreRead,
    /// Before a file edit.
    PreEdit,
    /// After a file edit.
    PostEdit,
    /// After a Bash command.
    PostBash,
    /// The agent is stopping.
    Stop,
}

impl Event {
    /// Parses the kebab-case event name.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "session-start" => Some(Self::SessionStart),
            "prompt-submit" => Some(Self::PromptSubmit),
            "pre-bash" => Some(Self::PreBash),
            "pre-read" => Some(Self::PreRead),
            "pre-edit" => Some(Self::PreEdit),
            "post-edit" => Some(Self::PostEdit),
            "post-bash" => Some(Self::PostBash),
            "stop" => Some(Self::Stop),
            _ => None,
        }
    }

    /// The kebab-case event name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SessionStart => "session-start",
            Self::PromptSubmit => "prompt-submit",
            Self::PreBash => "pre-bash",
            Self::PreRead => "pre-read",
            Self::PreEdit => "pre-edit",
            Self::PostEdit => "post-edit",
            Self::PostBash => "post-bash",
            Self::Stop => "stop",
        }
    }
}

/// What a hook decided, as the decision log records it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Nothing to do, or the original was left to the harness.
    Pass,
    /// Shadow mode: the rewrite that managed mode would have made.
    WouldRewrite,
    /// Managed mode rewrote the command.
    Rewrote,
    /// The same command came again inside the escape window and ran raw.
    Escaped,
    /// The agent called Blueprint itself.
    Voluntary,
    /// The edited file was refreshed.
    Refreshed,
    /// The refresh missed its deadline or failed; the file is labelled stale.
    Stale,
    /// The edit merged into a refresh already running.
    Merged,
    /// The hook failed and passed the call through.
    Fault,
}

impl Decision {
    /// The log name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::WouldRewrite => "would_rewrite",
            Self::Rewrote => "rewrote",
            Self::Escaped => "escaped",
            Self::Voluntary => "voluntary",
            Self::Refreshed => "refreshed",
            Self::Stale => "stale",
            Self::Merged => "merged",
            Self::Fault => "fault",
        }
    }
}

/// The fields of a harness payload that the hooks read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HookInput {
    /// The session or thread id, empty when absent.
    pub session: String,
    /// The working directory the harness reports.
    pub cwd: Option<PathBuf>,
    /// The tool name.
    pub tool: String,
    /// The Bash command, when the tool carries one.
    pub command: Option<String>,
    /// The file the tool reads or edits, when it carries one.
    pub file: Option<String>,
}

impl HookInput {
    /// Reads a Claude Code or Codex hook payload.
    pub fn from_value(payload: &Value) -> Self {
        let text = |value: &Value, names: &[&str]| {
            names.iter().find_map(|name| {
                value
                    .get(*name)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned)
            })
        };
        let empty = Value::Null;
        let tool_input = payload.get("tool_input").unwrap_or(&empty);
        Self {
            session: text(payload, &["session_id", "sessionId", "thread_id"]).unwrap_or_default(),
            cwd: text(payload, &["cwd"]).map(PathBuf::from),
            tool: text(payload, &["tool_name", "toolName"]).unwrap_or_default(),
            command: tool_input
                .get("command")
                .and_then(Value::as_str)
                .map(str::to_owned),
            file: text(tool_input, &["file_path", "path"]),
        }
    }
}

/// The search programs the classifier rewrites.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchTool {
    /// `grep`.
    Grep,
    /// `rg`.
    Rg,
    /// `git grep`.
    GitGrep,
}

impl SearchTool {
    /// The dialect the agent's flags are written in, which [`rewrite_command`] translates to the
    /// verb's own (ripgrep) dialect.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Grep => "grep",
            Self::Rg => "rg",
            Self::GitGrep => "git-grep",
        }
    }
}

/// A search over more than one file with flags the rewrite supports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchCommand {
    /// The program the agent chose.
    pub tool: SearchTool,
    /// The arguments after the program name, unchanged.
    pub args: Vec<String>,
    /// The paths searched; empty means the working directory.
    pub paths: Vec<String>,
}

/// What the classifier makes of one Bash command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellClass {
    /// A multi-file `grep`, `rg` or `git grep`.
    MultiFileSearch(SearchCommand),
    /// `cat`, `head` or a one-file search; left alone because the harness counts it as a read.
    SingleFileView,
    /// The agent is calling Blueprint itself.
    Voluntary,
    /// Anything else, including every compound or expanded command.
    Other,
}

/// Splits a simple command into words. A pipe, list, redirect, substitution, glob, newline or an
/// unterminated quote makes the command not simple and yields `None`.
pub fn split_words(command: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    for ch in command.chars() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some(_) => match ch {
                '"' => quote = None,
                '$' | '`' | '\n' | '\r' => return None,
                _ => current.push(ch),
            },
            None => match ch {
                '\'' | '"' => {
                    quote = Some(ch);
                    started = true;
                }
                ' ' | '\t' => {
                    if started {
                        words.push(std::mem::take(&mut current));
                        started = false;
                    }
                }
                '|' | '&' | ';' | '<' | '>' | '(' | ')' | '$' | '`' | '\n' | '\r' | '*' | '?'
                | '[' | ']' | '{' | '}' | '~' | '!' | '#' => return None,
                _ => {
                    current.push(ch);
                    started = true;
                }
            },
        }
    }
    if quote.is_some() {
        return None;
    }
    if started {
        words.push(current);
    }
    Some(words)
}

fn program_name(word: &str) -> String {
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    base.strip_suffix(".exe").unwrap_or(base).to_owned()
}

fn supported_short_flags(tool: SearchTool) -> &'static str {
    match tool {
        SearchTool::Grep => "nirRFwlLHhsvcEI",
        SearchTool::Rg => "niFwlHsvc",
        SearchTool::GitGrep => "niFwlHvcEI",
    }
}

fn supported_long_flag(flag: &str) -> bool {
    matches!(
        flag,
        "--recursive"
            | "--ignore-case"
            | "--line-number"
            | "--fixed-strings"
            | "--word-regexp"
            | "--files-with-matches"
            | "--with-filename"
            | "--no-messages"
            | "--invert-match"
            | "--count"
    )
}

fn looks_like_file(path: &str) -> bool {
    if path.ends_with('/') || path.ends_with('\\') {
        return false;
    }
    let last = path.rsplit(['/', '\\']).next().unwrap_or(path);
    last.trim_start_matches('.').contains('.')
}

fn classify_search(tool: SearchTool, args: &[String]) -> ShellClass {
    let mut recursive = !matches!(tool, SearchTool::Grep);
    let mut positional: Vec<&String> = Vec::new();
    let mut options_done = false;
    for arg in args {
        if options_done || !arg.starts_with('-') || arg == "-" {
            positional.push(arg);
            continue;
        }
        if arg == "--" {
            options_done = true;
            continue;
        }
        if let Some(long) = arg.strip_prefix("--") {
            if !supported_long_flag(arg) {
                return ShellClass::Other;
            }
            if long == "recursive" {
                recursive = true;
            }
            continue;
        }
        let letters = &arg[1..];
        let allowed = supported_short_flags(tool);
        if letters.is_empty() || !letters.chars().all(|letter| allowed.contains(letter)) {
            return ShellClass::Other;
        }
        if letters.contains(['r', 'R']) {
            recursive = true;
        }
    }
    if positional.is_empty() {
        return ShellClass::Other;
    }
    let paths: Vec<String> = positional[1..].iter().map(|path| (*path).clone()).collect();
    if paths.is_empty() && !recursive {
        return ShellClass::Other;
    }
    let single_file = paths.len() == 1 && looks_like_file(&paths[0]);
    if single_file {
        return ShellClass::SingleFileView;
    }
    if paths.len() >= 2 || recursive {
        return ShellClass::MultiFileSearch(SearchCommand {
            tool,
            args: args.to_vec(),
            paths,
        });
    }
    ShellClass::Other
}

/// Classifies one Bash command.
pub fn classify_shell(command: &str) -> ShellClass {
    let Some(words) = split_words(command) else {
        return ShellClass::Other;
    };
    let Some(first) = words.first() else {
        return ShellClass::Other;
    };
    let name = program_name(first);
    match name.as_str() {
        "membrane" | "pulse" if words.get(1).map(String::as_str) == Some("blueprint") => {
            ShellClass::Voluntary
        }
        "cat" | "head" if words.len() > 1 => ShellClass::SingleFileView,
        "grep" => classify_search(SearchTool::Grep, &words[1..]),
        "rg" => classify_search(SearchTool::Rg, &words[1..]),
        "git" if words.get(1).map(String::as_str) == Some("grep") => {
            classify_search(SearchTool::GitGrep, &words[2..])
        }
        _ => ShellClass::Other,
    }
}

fn quote_word(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "-_./:=@%+,".contains(ch));
    if plain {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// One flag letter of `tool`'s dialect as the `pulse blueprint grep` verb (ripgrep) spells it.
/// `None` drops a flag ripgrep has no use for: it always recurses, takes extended regular
/// expressions and skips binary files.
fn verb_flag(tool: SearchTool, letter: char) -> Option<&'static str> {
    match (tool, letter) {
        (_, 'r' | 'R' | 'E' | 'I') => None,
        (_, 'h') => Some("--no-filename"),
        (_, 'L') => Some("--files-without-match"),
        (SearchTool::Grep, 's') => Some("--no-messages"),
        (_, 'n') => Some("-n"),
        (_, 'i') => Some("-i"),
        (_, 'F') => Some("-F"),
        (_, 'w') => Some("-w"),
        (_, 'l') => Some("-l"),
        (_, 'H') => Some("-H"),
        (_, 's') => Some("-s"),
        (_, 'v') => Some("-v"),
        (_, 'c') => Some("-c"),
        _ => None,
    }
}

/// The command a managed rewrite runs in place of the agent's search: the Pulse CLI's `blueprint
/// grep` verb (`text_verbs::grep`), whose arguments are `<flags> <pattern> [paths]`. The verb picks
/// its own search tool, so the agent's flags are translated to its dialect, one flag per word.
pub fn rewrite_command(search: &SearchCommand) -> String {
    let mut command = String::from("pulse blueprint grep");
    let mut options_done = false;
    let mut push = |word: &str| {
        command.push(' ');
        command.push_str(&quote_word(word));
    };
    for arg in &search.args {
        if options_done || !arg.starts_with('-') || arg == "-" {
            push(arg);
        } else if arg == "--" {
            options_done = true;
            push(arg);
        } else if let Some(long) = arg.strip_prefix("--") {
            if long != "recursive" {
                push(arg);
            }
        } else {
            for letter in arg[1..].chars() {
                if let Some(flag) = verb_flag(search.tool, letter) {
                    push(flag);
                }
            }
        }
    }
    command
}

/// Whether every path of a search stays inside the repository root.
pub fn paths_inside_repo(root: &Path, cwd: &Path, paths: &[String]) -> bool {
    fn lexical(path: &Path) -> Option<PathBuf> {
        let mut out = PathBuf::new();
        for component in path.components() {
            match component {
                Component::ParentDir => {
                    if !out.pop() {
                        return None;
                    }
                }
                Component::CurDir => {}
                other => out.push(other.as_os_str()),
            }
        }
        Some(out)
    }
    let Some(root) = lexical(root) else {
        return false;
    };
    let inside = |candidate: &Path| {
        lexical(candidate).is_some_and(|resolved| {
            resolved.starts_with(&root)
                || resolved.to_string_lossy().to_lowercase()
                    == root.to_string_lossy().to_lowercase()
                || resolved
                    .to_string_lossy()
                    .to_lowercase()
                    .starts_with(&format!("{}{}", root.to_string_lossy().to_lowercase(), "/"))
        })
    };
    if paths.is_empty() {
        return inside(cwd);
    }
    paths.iter().all(|path| {
        let candidate = Path::new(path);
        if candidate.is_absolute() {
            inside(candidate)
        } else {
            inside(&cwd.join(candidate))
        }
    })
}

/// What the harness's own permission rules say about the original command.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PermissionFacts {
    /// An allow rule matches the original command.
    pub allowed_by_rule: bool,
    /// An ask or deny rule matches it.
    pub ask_or_deny_matches: bool,
}

fn rule_matches(rule: &str, command: &str) -> bool {
    let Some(spec) = rule.strip_prefix("Bash") else {
        return false;
    };
    if spec.is_empty() {
        return true;
    }
    let Some(spec) = spec
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
    else {
        return false;
    };
    if let Some(prefix) = spec.strip_suffix(":*") {
        return command == prefix || command.starts_with(&format!("{prefix} "));
    }
    if let Some(prefix) = spec.strip_suffix('*') {
        return command.starts_with(prefix);
    }
    command == spec
}

/// Reads the allow, ask and deny rules of the given settings documents against one command.
pub fn permission_facts(settings: &[Value], command: &str) -> PermissionFacts {
    let mut facts = PermissionFacts::default();
    for document in settings {
        let Some(rules) = document.get("permissions") else {
            continue;
        };
        let any = |key: &str| {
            rules
                .get(key)
                .and_then(Value::as_array)
                .is_some_and(|list| {
                    list.iter()
                        .filter_map(Value::as_str)
                        .any(|rule| rule_matches(rule, command))
                })
        };
        facts.allowed_by_rule |= any("allow");
        facts.ask_or_deny_matches |= any("ask") || any("deny");
    }
    facts
}

/// A rewrite inherits the original's permission: it happens only where the original was already
/// allowed by a rule, no ask or deny rule matches, and every path is inside the repository.
pub fn rewrite_inherits_permission(facts: &PermissionFacts, paths_inside_repo: bool) -> bool {
    facts.allowed_by_rule && !facts.ask_or_deny_matches && paths_inside_repo
}

/// Runs `work` on its own thread and gives up after `deadline`; the thread is left to finish.
pub fn run_with_deadline<T, F>(deadline: Duration, work: F) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(work());
    });
    receiver.recv_timeout(deadline).ok()
}

/// The result of one coalesced post-edit sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncOutcome {
    /// The file was refreshed.
    Refreshed,
    /// The deadline passed or the refresh failed; the file is labelled stale.
    Stale,
    /// A refresh for this file was already running and will pick the edit up.
    Merged,
}

/// Who runs the refresh for a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Claim {
    /// This process refreshes.
    Lead,
    /// Another process is refreshing and has been told to go again.
    Merged,
}

/// One edit's inputs for [`HookDirs::dispatch`].
pub struct HookRequest {
    /// The harness.
    pub wire: Wire,
    /// The event.
    pub event: Event,
    /// The harness payload.
    pub payload: Value,
    /// The repository root the graph is enrolled under.
    pub repo_root: PathBuf,
    /// The settings documents whose permission rules apply.
    pub settings: Vec<Value>,
    /// Now, in milliseconds since the Unix epoch.
    pub now_ms: u64,
    /// Refreshes the edited file in the graph and reports whether it succeeded.
    pub refresh: Arc<dyn Fn(&str) -> bool + Send + Sync>,
}

/// The outcome of one hook call.
#[derive(Clone, Debug, PartialEq)]
pub struct HookResult {
    /// What to print on stdout; `None` prints nothing.
    pub output: Option<Value>,
    /// The decision that was logged.
    pub decision: Decision,
}

/// One scripted-session run of the managed-mode qualification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualificationRun {
    /// `mac` or `dell`.
    pub host: String,
    /// The harness.
    pub wire: Wire,
    /// Scripted sessions run.
    pub sessions: u32,
    /// Edits that failed because of a hook.
    pub edit_failures_from_hook: u32,
    /// Rewrites exercised.
    pub rewrites: u32,
    /// Rewrites whose match lines differ from the native tool's.
    pub rewrites_not_matching_native: u32,
    /// Rewrites that gained a permission the original lacked.
    pub rewrites_gaining_permission: u32,
    /// Hook p95 in milliseconds, process starts included.
    pub hook_p95_ms: u64,
}

/// The evidence the managed-mode qualification is judged on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualificationReport {
    /// Gates 01 and 02 have passed.
    pub gates_01_02_passed: bool,
    /// One run per host and harness.
    pub runs: Vec<QualificationRun>,
}

/// Judges a qualification report; every failed condition is named.
pub fn evaluate_qualification(report: &QualificationReport) -> Result<(), Vec<String>> {
    let mut failures = Vec::new();
    if !report.gates_01_02_passed {
        failures.push("gates 01 and 02 have not passed".to_owned());
    }
    for host in ["mac", "dell"] {
        for wire in [Wire::Claude, Wire::Codex] {
            let label = format!("{} on {host}", wire.as_str());
            let Some(run) = report
                .runs
                .iter()
                .find(|run| run.host == host && run.wire == wire)
            else {
                failures.push(format!("no scripted {label} run"));
                continue;
            };
            if run.sessions == 0 {
                failures.push(format!("{label}: no sessions ran"));
            }
            if run.rewrites == 0 {
                failures.push(format!("{label}: no rewrite was exercised"));
            }
            if run.edit_failures_from_hook > 0 {
                failures.push(format!("{label}: an Edit failed because of a hook"));
            }
            if run.rewrites_not_matching_native > 0 {
                failures.push(format!(
                    "{label}: a rewrite's match lines differ from the native tool's"
                ));
            }
            if run.rewrites_gaining_permission > 0 {
                failures.push(format!("{label}: a rewrite gained a permission"));
            }
            if run.hook_p95_ms > HOOK_P95_BUDGET_MS {
                failures.push(format!(
                    "{label}: hook p95 {} ms exceeds {HOOK_P95_BUDGET_MS} ms",
                    run.hook_p95_ms
                ));
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures)
    }
}

/// The directory that holds the hook's files.
#[derive(Clone, Debug)]
pub struct HookDirs {
    root: PathBuf,
}

type Triage = (
    Decision,
    Option<&'static str>,
    Option<String>,
    Option<Value>,
);

fn path_key(path: &str) -> String {
    format!("{:032x}", xxh3_128(path.as_bytes()))
}

fn percentile_95(values: &mut [u64]) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    let index = (values.len() * 95).div_ceil(100).saturating_sub(1);
    values[index.min(values.len() - 1)]
}

fn ratio(numerator: u64, denominator: u64) -> Value {
    if denominator == 0 {
        Value::Null
    } else {
        json!(numerator as f64 / denominator as f64)
    }
}

impl HookDirs {
    /// The hook directory under Membrane's state root.
    pub fn new(state_root: &Path) -> Self {
        Self {
            root: state_root.join("blueprint-hook"),
        }
    }

    fn mode_path(&self) -> PathBuf {
        self.root.join("mode")
    }

    fn log_path(&self) -> PathBuf {
        self.root.join("decisions.jsonl")
    }

    fn qualification_path(&self) -> PathBuf {
        self.root.join("qualification.json")
    }

    fn sync_dir(&self) -> PathBuf {
        self.root.join("sync")
    }

    fn stale_dir(&self) -> PathBuf {
        self.root.join("stale")
    }

    /// The mode last set, or off when none is set or the file is unreadable.
    pub fn requested_mode(&self) -> Mode {
        fs::read_to_string(self.mode_path())
            .ok()
            .and_then(|text| Mode::parse(&text))
            .unwrap_or_default()
    }

    /// Sets the requested mode.
    pub fn set_mode(&self, mode: Mode) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        fs::write(self.mode_path(), mode.as_str())
    }

    /// Whether a stored qualification record still evaluates as passing.
    pub fn qualified(&self) -> bool {
        fs::read(self.qualification_path())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<QualificationReport>(&bytes).ok())
            .is_some_and(|report| evaluate_qualification(&report).is_ok())
    }

    /// Stores a qualification report if it passes; otherwise names every failed condition.
    pub fn record_qualification(&self, report: &QualificationReport) -> Result<(), Vec<String>> {
        evaluate_qualification(report)?;
        let stored = serde_json::to_vec_pretty(report).map_err(|error| vec![error.to_string()])?;
        fs::create_dir_all(&self.root).map_err(|error| vec![error.to_string()])?;
        fs::write(self.qualification_path(), stored).map_err(|error| vec![error.to_string()])
    }

    /// The mode a hook runs in: managed degrades to shadow until a qualification passes.
    pub fn effective_mode(&self) -> Mode {
        match self.requested_mode() {
            Mode::Managed if !self.qualified() => Mode::Shadow,
            mode => mode,
        }
    }

    /// Appends one record to the decision log, trimming the oldest half past the size cap.
    pub fn append_decision(&self, record: &Value) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        let path = self.log_path();
        if fs::metadata(&path).is_ok_and(|meta| meta.len() > LOG_MAX_BYTES) {
            self.trim_log(&path)?;
        }
        let mut line = serde_json::to_string(record).map_err(io::Error::other)?;
        line.push('\n');
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?
            .write_all(line.as_bytes())
    }

    fn trim_log(&self, path: &Path) -> io::Result<()> {
        let bytes = fs::read(path)?;
        let half = bytes.len() / 2;
        let start = bytes[half..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |offset| half + offset + 1);
        fs::write(path, &bytes[start..])
    }

    fn read_records(&self, tail_only: bool) -> Vec<Value> {
        let Ok(mut file) = fs::File::open(self.log_path()) else {
            return Vec::new();
        };
        let length = file.metadata().map_or(0, |meta| meta.len());
        let skip_partial = tail_only && length > LOG_TAIL_BYTES;
        if skip_partial && file.seek(SeekFrom::Start(length - LOG_TAIL_BYTES)).is_err() {
            return Vec::new();
        }
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() {
            return Vec::new();
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut lines = text.lines();
        if skip_partial {
            lines.next();
        }
        lines
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .collect()
    }

    /// Whether this session already ran the same command inside the escape window.
    pub fn escaped_recently(&self, session: &str, command_hash: &str, now_ms: u64) -> bool {
        self.read_records(true).iter().rev().any(|record| {
            record.get("session").and_then(Value::as_str) == Some(session)
                && record.get("command_hash").and_then(Value::as_str) == Some(command_hash)
                && matches!(
                    record.get("decision").and_then(Value::as_str),
                    Some("would_rewrite" | "rewrote")
                )
                && record
                    .get("ts_ms")
                    .and_then(Value::as_u64)
                    .is_some_and(|ts| now_ms.saturating_sub(ts) <= ESCAPE_WINDOW_MS)
        })
    }

    /// Mediation coverage, voluntary use, escape rate per rule and fault pass-throughs, all from
    /// the decision log.
    pub fn measures(&self) -> Value {
        let records = self.read_records(false);
        let mut per_rule: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        let (mut served, mut eligible, mut voluntary, mut faults) = (0u64, 0u64, 0u64, 0u64);
        let mut elapsed: Vec<u64> = Vec::new();
        let mut sync_elapsed: Vec<u64> = Vec::new();
        for record in &records {
            let decision = record.get("decision").and_then(Value::as_str).unwrap_or("");
            let rule = record.get("rule").and_then(Value::as_str);
            if let Some(ms) = record.get("elapsed_ms").and_then(Value::as_u64) {
                if rule == Some("post-edit-sync") {
                    sync_elapsed.push(ms);
                } else {
                    elapsed.push(ms);
                }
            }
            match decision {
                "fault" => faults += 1,
                "voluntary" => voluntary += 1,
                _ => {}
            }
            let Some(rule) = rule else {
                continue;
            };
            if rule != GREP_MULTI_RULE {
                continue;
            }
            eligible += 1;
            let entry = per_rule.entry(rule.to_owned()).or_default();
            match decision {
                "would_rewrite" | "rewrote" => {
                    served += 1;
                    entry.0 += 1;
                }
                "escaped" => entry.1 += 1,
                _ => {}
            }
        }
        let total = records.len() as u64;
        let escape_rates: Map<String, Value> = per_rule
            .into_iter()
            .map(|(rule, (rewrites, escapes))| (rule, ratio(escapes, rewrites + escapes)))
            .collect();
        json!({
            "mode": self.requested_mode().as_str(),
            "effective_mode": self.effective_mode().as_str(),
            "managed_qualified": self.qualified(),
            "decisions": total,
            "eligible_calls": eligible,
            "served_calls": served,
            "mediation_coverage": ratio(served, eligible),
            "voluntary_calls": voluntary,
            "voluntary_use_rate": ratio(voluntary, voluntary + eligible),
            "escape_rate_by_rule": escape_rates,
            "fault_pass_throughs": faults,
            "fault_pass_throughs_per_1000_calls": if total == 0 {
                Value::Null
            } else {
                json!(faults as f64 * 1000.0 / total as f64)
            },
            "hook_p95_samples": elapsed.len(),
            "hook_p95_ms": percentile_95(&mut elapsed),
            "post_edit_sync_samples": sync_elapsed.len(),
            "post_edit_sync_p95_ms": if sync_elapsed.is_empty() {
                Value::Null
            } else {
                json!(percentile_95(&mut sync_elapsed))
            },
            "stale_paths": self.stale_paths().len(),
        })
    }

    /// Decides who refreshes `path`. The first edit leads; an edit that arrives while a lead is
    /// running leaves a marker so the lead goes once more, and the two merge into one refresh.
    pub fn claim_sync(&self, path: &str, now_ms: u64) -> io::Result<Claim> {
        let dir = self.sync_dir();
        fs::create_dir_all(&dir)?;
        let key = path_key(path);
        let lead = dir.join(format!("{key}.lead"));
        for _ in 0..2 {
            match OpenOptions::new().write(true).create_new(true).open(&lead) {
                Ok(mut file) => {
                    file.write_all(now_ms.to_string().as_bytes())?;
                    return Ok(Claim::Lead);
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    let started = fs::read_to_string(&lead)
                        .ok()
                        .and_then(|text| text.trim().parse::<u64>().ok())
                        .unwrap_or(0);
                    if now_ms.saturating_sub(started) > POST_EDIT_DEADLINE_MS {
                        let _ = fs::remove_file(&lead);
                        continue;
                    }
                    fs::write(dir.join(format!("{key}.again")), now_ms.to_string())?;
                    return Ok(Claim::Merged);
                }
                Err(error) => return Err(error),
            }
        }
        Ok(Claim::Merged)
    }

    fn take_again(&self, path: &str) -> bool {
        fs::remove_file(self.sync_dir().join(format!("{}.again", path_key(path)))).is_ok()
    }

    fn release_sync(&self, path: &str) {
        let dir = self.sync_dir();
        let key = path_key(path);
        let _ = fs::remove_file(dir.join(format!("{key}.again")));
        let _ = fs::remove_file(dir.join(format!("{key}.lead")));
    }

    /// Labels a file stale.
    pub fn mark_stale(&self, path: &str) {
        let dir = self.stale_dir();
        if fs::create_dir_all(&dir).is_ok() {
            let _ = fs::write(dir.join(path_key(path)), path);
        }
    }

    /// Clears a file's stale label.
    pub fn clear_stale(&self, path: &str) {
        let _ = fs::remove_file(self.stale_dir().join(path_key(path)));
    }

    /// The files currently labelled stale.
    pub fn stale_paths(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.stale_dir()) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .filter_map(|entry| fs::read_to_string(entry.path()).ok())
            .collect()
    }

    /// The silent, coalesced, bounded refresh after an edit. It says nothing to the agent: a
    /// refresh that misses its deadline leaves the file labelled stale.
    pub fn sync_after_edit(
        &self,
        path: &str,
        now_ms: u64,
        refresh: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    ) -> SyncOutcome {
        match self.claim_sync(path, now_ms) {
            Ok(Claim::Lead) => {}
            Ok(Claim::Merged) => return SyncOutcome::Merged,
            Err(_) => {
                self.mark_stale(path);
                return SyncOutcome::Stale;
            }
        }
        let started = Instant::now();
        let budget = Duration::from_millis(POST_EDIT_DEADLINE_MS);
        let mut passes = 0;
        let outcome = loop {
            let Some(remaining) = budget.checked_sub(started.elapsed()) else {
                self.mark_stale(path);
                break SyncOutcome::Stale;
            };
            let work = Arc::clone(&refresh);
            let target = path.to_owned();
            match run_with_deadline(remaining, move || work(&target)) {
                Some(true) => {
                    passes += 1;
                    self.clear_stale(path);
                    if self.take_again(path) && passes < MAX_SYNC_PASSES {
                        continue;
                    }
                    break SyncOutcome::Refreshed;
                }
                Some(false) | None => {
                    self.mark_stale(path);
                    break SyncOutcome::Stale;
                }
            }
        };
        self.release_sync(path);
        outcome
    }

    fn pre_bash(&self, mode: Mode, request: &HookRequest, input: &HookInput) -> Triage {
        let Some(command) = input.command.as_deref() else {
            return (Decision::Pass, None, None, None);
        };
        let hash = format!("{:032x}", xxh3_128(command.as_bytes()));
        match classify_shell(command) {
            ShellClass::Voluntary => (Decision::Voluntary, None, Some(hash), None),
            ShellClass::MultiFileSearch(search) => {
                if self.escaped_recently(&input.session, &hash, request.now_ms) {
                    return (Decision::Escaped, Some(GREP_MULTI_RULE), Some(hash), None);
                }
                let cwd = input
                    .cwd
                    .clone()
                    .unwrap_or_else(|| request.repo_root.clone());
                let inside = paths_inside_repo(&request.repo_root, &cwd, &search.paths);
                let facts = permission_facts(&request.settings, command);
                if !rewrite_inherits_permission(&facts, inside) {
                    return (Decision::Pass, Some(GREP_MULTI_RULE), Some(hash), None);
                }
                if mode != Mode::Managed {
                    return (
                        Decision::WouldRewrite,
                        Some(GREP_MULTI_RULE),
                        Some(hash),
                        None,
                    );
                }
                let mut tool_input = request
                    .payload
                    .get("tool_input")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                if let Some(object) = tool_input.as_object_mut() {
                    object.insert(
                        "command".to_owned(),
                        Value::String(rewrite_command(&search)),
                    );
                }
                let output = json!({
                    "hookSpecificOutput": {
                        "hookEventName": "PreToolUse",
                        "permissionDecision": "allow",
                        "permissionDecisionReason": "Blueprint grep keeps the native match lines",
                        "updatedInput": tool_input,
                    }
                });
                (
                    Decision::Rewrote,
                    Some(GREP_MULTI_RULE),
                    Some(hash),
                    Some(output),
                )
            }
            ShellClass::SingleFileView | ShellClass::Other => {
                (Decision::Pass, None, Some(hash), None)
            }
        }
    }

    /// Handles one hook call. Off returns at once and logs nothing; shadow logs and emits
    /// nothing; managed rewrites only through [`rewrite_inherits_permission`].
    pub fn dispatch(&self, request: &HookRequest) -> HookResult {
        let started = Instant::now();
        let mode = self.effective_mode();
        if mode == Mode::Off {
            return HookResult {
                output: None,
                decision: Decision::Pass,
            };
        }
        let input = HookInput::from_value(&request.payload);
        let (decision, rule, hash, output) = match request.event {
            Event::PreBash => self.pre_bash(mode, request, &input),
            Event::PostEdit => match input.file.as_deref() {
                Some(file) => {
                    let outcome =
                        self.sync_after_edit(file, request.now_ms, Arc::clone(&request.refresh));
                    let decision = match outcome {
                        SyncOutcome::Refreshed => Decision::Refreshed,
                        SyncOutcome::Stale => Decision::Stale,
                        SyncOutcome::Merged => Decision::Merged,
                    };
                    (decision, Some("post-edit-sync"), None, None)
                }
                None => (Decision::Pass, None, None, None),
            },
            _ => (Decision::Pass, None, None, None),
        };
        let mut record = json!({
            "ts_ms": request.now_ms,
            "wire": request.wire.as_str(),
            "event": request.event.as_str(),
            "session": input.session,
            "mode": mode.as_str(),
            "decision": decision.as_str(),
            "elapsed_ms": started.elapsed().as_millis() as u64,
        });
        if let Some(object) = record.as_object_mut() {
            if let Some(rule) = rule {
                object.insert("rule".to_owned(), json!(rule));
            }
            if let Some(hash) = hash {
                object.insert("command_hash".to_owned(), json!(hash));
            }
        }
        let _ = self.append_decision(&record);
        HookResult { output, decision }
    }

    /// [`HookDirs::dispatch`] that turns a panic into a logged fault and no output.
    pub fn dispatch_guarded(&self, request: &HookRequest) -> HookResult {
        match catch_unwind(AssertUnwindSafe(|| self.dispatch(request))) {
            Ok(result) => result,
            Err(_) => {
                let _ = self.append_decision(&json!({
                    "ts_ms": request.now_ms,
                    "wire": request.wire.as_str(),
                    "event": request.event.as_str(),
                    "session": "",
                    "mode": self.effective_mode().as_str(),
                    "decision": Decision::Fault.as_str(),
                }));
                HookResult {
                    output: None,
                    decision: Decision::Fault,
                }
            }
        }
    }
}
